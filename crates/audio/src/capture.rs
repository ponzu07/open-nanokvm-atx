//! ALSAでの取り込み。構造体と番号はLinuxのinclude/uapi/sound/asound.hに従う。

#![allow(unsafe_code)]

use std::{
    fs::File,
    io::{self, Read},
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    ioctl::{self, NoArg, Updater, opcode},
};

const DEVICE: &str = "/dev/snd/pcmC0D0c";

/// 一度に受け取るフレーム(左右1組のサンプル)の数。ドライバーが扱える最小の大きさ。
pub const PERIOD: usize = 1024;
const PERIODS: u32 = 8;

const RW_INTERLEAVED: u32 = 1 << 3; // SNDRV_PCM_ACCESS_RW_INTERLEAVED
const S16_LE: u32 = 1 << 2; // SNDRV_PCM_FORMAT_S16_LE

/// 0から2番目のmasksと、0から11番目のintervalsだけが使われる。
#[repr(C, align(8))]
struct Params {
    flags: u32,
    masks: [[u32; 8]; 8],
    intervals: [[u32; 3]; 21],
    requested: u32,
    rest: [u32; 23],
}

const _: () = assert!(size_of::<Params>() == 608);

const SET_PARAMS: ioctl::Opcode = opcode::read_write::<Params>(b'A', 0x11);
const PREPARE: ioctl::Opcode = opcode::none(b'A', 0x40);
const START: ioctl::Opcode = opcode::none(b'A', 0x42);

pub struct Capture(File);

impl Capture {
    pub fn open() -> io::Result<Self> {
        let device = File::open(DEVICE)?;
        let only = |value| [value, value, 0b100]; // 整数で、この値だけ
        let mut params = Params {
            flags: 0,
            masks: [[0; 8]; 8],
            intervals: [[0; 3]; 21],
            requested: u32::MAX,
            rest: [0; 23],
        };
        params.masks[0][0] = RW_INTERLEAVED;
        params.masks[1][0] = S16_LE;
        params.masks[2] = [u32::MAX; 8];
        params.intervals[..12].fill([0, u32::MAX, 0]);
        params.intervals[2] = only(2); // チャンネル
        params.intervals[3] = only(48_000); // 受け手側なので、ほかの周波数でも届いた速さで受け取る
        params.intervals[5] = only(PERIOD as u32);
        params.intervals[7] = only(PERIODS);
        // SAFETY: 番号はParamsの大きさから作っていて、カーネルはその範囲だけを読み書きする
        unsafe { ioctl::ioctl(&device, Updater::<SET_PARAMS, Params>::new(&mut params)) }?;
        let capture = Self(device);
        capture.prepare()?;
        Ok(capture)
    }

    /// PERIODフレームを読む。時間内に届かなければfalseを返す。
    pub fn read(&mut self, data: &mut [u8], limit: Duration) -> io::Result<bool> {
        let limit = Timespec {
            tv_sec: limit.as_secs() as i64,
            tv_nsec: limit.subsec_nanos().into(),
        };
        if poll(&mut [PollFd::new(&self.0, PollFlags::IN)], Some(&limit))? == 0 {
            return Ok(false);
        }
        match self.0.read_exact(data) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                self.prepare()?; // 読むのが遅れて、バッファーがあふれた
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// 取り込みを始める。
    fn prepare(&self) -> io::Result<()> {
        // SAFETY: どちらも引数を取らない
        unsafe {
            ioctl::ioctl(&self.0, NoArg::<PREPARE>::new())?;
            ioctl::ioctl(&self.0, NoArg::<START>::new())?;
        }
        Ok(())
    }
}
