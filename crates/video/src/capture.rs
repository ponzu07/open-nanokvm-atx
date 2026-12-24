//! V4L2での取り込み。構造体と番号はLinuxのinclude/uapi/linux/videodev2.hに従う。

#![allow(unsafe_code)]

use std::{
    io,
    os::fd::{FromRawFd, OwnedFd, RawFd},
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{Mode, OFlags, open},
    ioctl::{self, Setter, Updater, opcode},
};

const DEVICE: &str = "/dev/video0";
const BUFFERS: u32 = 4;

const CAPTURE: u32 = 1; // V4L2_BUF_TYPE_VIDEO_CAPTURE
const MMAP: u32 = 1; // V4L2_MEMORY_MMAP
const YUYV: u32 = u32::from_le_bytes(*b"YUYV");
const PROGRESSIVE: u32 = 1; // V4L2_FIELD_NONE
const ERROR: u32 = 0x40; // V4L2_BUF_FLAG_ERROR

#[repr(C, align(8))]
struct Format {
    kind: u32,
    padding: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    field: u32,
    bytes_per_line: u32,
    rest: [u32; 45],
}

#[repr(C)]
#[derive(Default)]
struct Request {
    count: u32,
    kind: u32,
    memory: u32,
    reserved: [u32; 2],
}

#[repr(C, align(8))]
#[derive(Default)]
struct Buffer {
    index: u32,
    kind: u32,
    bytes_used: u32,
    flags: u32,
    field: u32,
    time: [u32; 10],
    memory: u32,
    rest: [u32; 6],
}

#[repr(C)]
#[derive(Default)]
struct Export {
    kind: u32,
    index: u32,
    plane: u32,
    flags: u32,
    fd: RawFd,
    reserved: [u32; 11],
}

const _: () = {
    assert!(size_of::<Format>() == 208);
    assert!(size_of::<Request>() == 20);
    assert!(size_of::<Buffer>() == 88);
    assert!(size_of::<Export>() == 64);
};

const SET_FORMAT: ioctl::Opcode = opcode::read_write::<Format>(b'V', 5);
const REQUEST_BUFFERS: ioctl::Opcode = opcode::read_write::<Request>(b'V', 8);
const QUEUE: ioctl::Opcode = opcode::read_write::<Buffer>(b'V', 15);
const EXPORT: ioctl::Opcode = opcode::read_write::<Export>(b'V', 16);
const DEQUEUE: ioctl::Opcode = opcode::read_write::<Buffer>(b'V', 17);
const START: ioctl::Opcode = opcode::write::<u32>(b'V', 18);

pub struct Capture {
    buffers: Vec<OwnedFd>,
    device: OwnedFd,
    /// 1行のバイト数。
    pub stride: u32,
}

impl Capture {
    pub fn open(width: u32, height: u32) -> io::Result<Self> {
        let device = open(DEVICE, OFlags::RDWR | OFlags::NONBLOCK, Mode::empty())?;
        let mut format = Format {
            kind: CAPTURE,
            padding: 0,
            width,
            height,
            pixel_format: YUYV,
            field: PROGRESSIVE,
            bytes_per_line: 0,
            rest: [0; 45],
        };
        update::<SET_FORMAT, _>(&device, &mut format)?;
        if (format.width, format.height, format.pixel_format) != (width, height, YUYV) {
            return Err(io::Error::other("unsupported resolution"));
        }

        let mut request = Request {
            count: BUFFERS,
            kind: CAPTURE,
            memory: MMAP,
            ..Default::default()
        };
        update::<REQUEST_BUFFERS, _>(&device, &mut request)?;
        let buffers = (0..request.count)
            .map(|index| {
                let mut export = Export {
                    kind: CAPTURE,
                    index,
                    ..Default::default()
                };
                update::<EXPORT, _>(&device, &mut export)?;
                // SAFETY: カーネルが今作ったファイル記述子で、ほかに持ち主はいない
                Ok(unsafe { OwnedFd::from_raw_fd(export.fd) })
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            buffers,
            device,
            stride: format.bytes_per_line,
        })
    }

    /// 取り込み先のバッファー(DMA-BUF)。
    pub fn buffers(&self) -> &[OwnedFd] {
        &self.buffers
    }

    pub fn start(&self) -> io::Result<()> {
        for index in 0..self.buffers.len() {
            self.give_back(index)?;
        }
        // SAFETY: VIDIOC_STREAMONはintを1つ読むだけ
        unsafe { ioctl::ioctl(&self.device, Setter::<START, u32>::new(CAPTURE)) }?;
        Ok(())
    }

    /// 最新のフレームが入ったバッファーの番号。時間内に届かなければNoneを返す。
    pub fn newest(&self, limit: Duration) -> io::Result<Option<usize>> {
        let limit = Timespec {
            tv_sec: limit.as_secs() as i64,
            tv_nsec: limit.subsec_nanos().into(),
        };
        let mut newest = None;
        while newest.is_none() {
            if poll(
                &mut [PollFd::new(&self.device, PollFlags::IN)],
                Some(&limit),
            )? == 0
            {
                return Ok(None);
            }
            while let Some((index, broken)) = self.take()? {
                let old = if broken {
                    Some(index)
                } else {
                    newest.replace(index)
                };
                if let Some(old) = old {
                    self.give_back(old)?;
                }
            }
        }
        Ok(newest)
    }

    pub fn give_back(&self, index: usize) -> io::Result<()> {
        update::<QUEUE, _>(&self.device, &mut buffer(index as u32))
    }

    fn take(&self) -> io::Result<Option<(usize, bool)>> {
        let mut buffer = buffer(0);
        match update::<DEQUEUE, _>(&self.device, &mut buffer) {
            Ok(()) => Ok(Some((buffer.index as usize, buffer.flags & ERROR != 0))),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn buffer(index: u32) -> Buffer {
    Buffer {
        index,
        kind: CAPTURE,
        memory: MMAP,
        ..Default::default()
    }
}

fn update<const OPCODE: ioctl::Opcode, T>(device: &OwnedFd, value: &mut T) -> io::Result<()> {
    // SAFETY: 番号はTの大きさから作っていて、カーネルはその範囲だけを読み書きする
    unsafe { ioctl::ioctl(device, Updater::<OPCODE, T>::new(value)) }?;
    Ok(())
}
