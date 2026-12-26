//! crates/vc8000eの代わり。回路と同じだけ時間をかけ、何をどう圧縮するよう頼まれたかを、JSONの1行で返す。
//! video-coreとjpeg-coreというファイルにfailかhangと書くと、その回路が失敗するか、応答しなくなる。

use std::{
    fs::{self, File},
    io::{self, Write},
    os::{fd::BorrowedFd, unix::fs::FileExt},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

const CLOCK: f64 = 533.33e6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    H264,
    H265,
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub fps: u32,
    pub bitrate: u32,
}

pub struct Input(File);

impl Input {
    /// バッファーに入っているフレームの番号と、届いた時刻。
    fn frame(&self) -> (u64, u64) {
        let mut words = [[0; 8]; 2];
        self.0
            .read_exact_at(words.as_flattened_mut(), 0)
            .expect("memfd");
        let [number, time] = words.map(u64::from_le_bytes);
        assert_ne!(number, 0, "the buffer was given back");
        (number, time)
    }
}

struct Core {
    name: &'static str,
    open: &'static AtomicBool,
    time: Duration,
    started: Option<(Input, u64, Instant)>,
}

impl Core {
    fn open(name: &'static str, open: &'static AtomicBool, cycles: f64) -> Self {
        assert!(!open.swap(true, Relaxed), "{name} is open twice");
        println!("{name}: open");
        Self {
            name,
            open,
            time: Duration::from_secs_f64(cycles / CLOCK),
            started: None,
        }
    }

    fn start(&mut self, input: &Input) -> io::Result<()> {
        assert!(self.started.is_none(), "{} is busy", self.name);
        let copy = Input(input.0.try_clone()?);
        self.started = Some((copy, input.frame().0, Instant::now()));
        Ok(())
    }

    /// 終わるまで待ち、頼まれたことに番号と時刻と大きさを足して`out`に書く。
    fn finish(&mut self, request: &str, size: u32, out: &mut Vec<u8>) -> io::Result<()> {
        let (input, number, started) = self.started.take().expect("nothing was started");
        match fs::read_to_string(self.name).unwrap_or_default().trim() {
            "fail" => return Err(io::Error::other("the core failed")),
            "hang" => {
                thread::sleep(Duration::from_secs(1));
                return Err(io::ErrorKind::TimedOut.into());
            }
            _ => thread::sleep(self.time.saturating_sub(started.elapsed())),
        }
        let (now, time) = input.frame();
        assert_eq!(now, number, "the frame changed while it was encoded");
        let (start, size) = (out.len(), size.max(300));
        write!(
            out,
            r#"{{{request},"number":{number},"time":{time},"size":{size}}}"#
        )?;
        out.resize(start + size as usize, b' ');
        Ok(())
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.open.store(false, Relaxed);
        println!("{}: close", self.name);
    }
}

fn import(dmabuf: BorrowedFd<'_>) -> io::Result<Input> {
    Ok(Input(File::from(dmabuf.try_clone_to_owned()?)))
}

pub struct Encoder {
    core: Core,
    settings: Settings,
    gop: u32,
    vbr: bool,
    key: bool,
}

impl Encoder {
    pub fn open(settings: Settings) -> io::Result<Self> {
        static OPEN: AtomicBool = AtomicBool::new(false);
        assert!(settings.stride >= 2 * settings.width);
        let pixels = f64::from(settings.width * settings.height);
        Ok(Self {
            core: Core::open("video-core", &OPEN, 0.98 * pixels),
            settings,
            gop: 0,
            vbr: false,
            key: true,
        })
    }

    pub fn import(&self, dmabuf: BorrowedFd<'_>) -> io::Result<Input> {
        import(dmabuf)
    }

    pub fn start(&mut self, input: &Input) -> io::Result<()> {
        self.core.start(input)
    }

    pub fn finish(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        let Settings {
            codec,
            width,
            height,
            fps,
            bitrate,
            ..
        } = self.settings;
        let (key, gop, vbr) = (self.key, self.gop, self.vbr);
        let request = format!(
            r#""codec":"{codec:?}","width":{width},"height":{height},"fps":{fps},"bitrate":{bitrate},"key":{key},"gop":{gop},"vbr":{vbr}"#
        );
        // サーバーがRTPに分けられるように、1つのNALの形にする
        out.extend([0, 0, 0, 1]);
        out.extend(match (codec, key) {
            (Codec::H264, true) => &[0x65][..],
            (Codec::H264, false) => &[0x41],
            (Codec::H265, true) => &[0x26, 1],
            (Codec::H265, false) => &[0x02, 1],
        });
        self.core.finish(&request, bitrate / 8 / fps, out)?;
        self.key = false;
        Ok(key)
    }

    pub fn request_keyframe(&mut self) {
        self.key = true;
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.settings.fps = fps;
    }

    pub fn set_gop(&mut self, gop: u32) {
        self.gop = gop;
    }

    pub fn set_vbr(&mut self, vbr: bool) {
        self.vbr = vbr;
    }

    pub fn set_bitrate(&mut self, bitrate: u32) {
        self.settings.bitrate = bitrate;
    }
}

pub mod jpeg {
    use super::*;

    pub struct Encoder {
        core: Core,
        width: u32,
        height: u32,
        quality: u32,
    }

    impl Encoder {
        pub fn open(width: u32, height: u32, stride: u32) -> io::Result<Self> {
            static OPEN: AtomicBool = AtomicBool::new(false);
            assert!(stride >= 2 * width);
            Ok(Self {
                core: Core::open("jpeg-core", &OPEN, 1.55 * f64::from(width * height)),
                width,
                height,
                quality: 0,
            })
        }

        pub fn import(&self, dmabuf: BorrowedFd<'_>) -> io::Result<Input> {
            import(dmabuf)
        }

        pub fn start(&mut self, input: &Input, quality: u32) -> io::Result<()> {
            self.quality = quality;
            self.core.start(input)
        }

        pub fn finish(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
            let Self {
                width,
                height,
                quality,
                ..
            } = *self;
            let request =
                format!(r#""codec":"JPEG","width":{width},"height":{height},"quality":{quality}"#);
            self.core.finish(&request, width * height / 5, out)
        }
    }
}
