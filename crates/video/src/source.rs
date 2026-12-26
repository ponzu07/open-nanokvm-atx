//! 1つの解像度で取り込み、2つの回路で圧縮する。

use std::{
    io::{self, ErrorKind},
    mem,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use vc8000e::{Encoder, Input, Settings, jpeg};

use crate::{
    LINGER,
    capture::Capture,
    client::{Client, Format, Trouble},
    signal::Mode,
};

/// 始めてから、1枚も届かないことを失敗とみなすまでの時間。
const FIRST: Duration = Duration::from_millis(700);
/// これより長く途切れたら、始め直す。始め直すまで届かないことがある。
const GAP: Duration = Duration::from_millis(200);
/// 圧縮の回路が失敗してから、開き直すまでの時間。
const PAUSE: Duration = Duration::from_millis(250);
/// JPEGの回路では長くする。応答しない回路を待つ1秒の間は、H.264も止まってしまう。
const JPEG_PAUSE: Duration = Duration::from_secs(5);

pub struct Source {
    pub mode: Mode,
    // 圧縮の回路は、取り込みのバッファーを借りているので、先に閉じる
    video: Core<Video>,
    jpeg: Core<Jpeg>,
    capture: Capture,
    opened: Instant,
    /// 最後に届いたフレームのバッファーと、届いた時刻。
    newest: Option<(usize, Instant)>,
    /// 最後にJPEGにしたフレームの、届いた時刻。
    pictured: Option<Instant>,
    data: Vec<u8>,
}

/// 片方が失敗しても、もう片方は続ける。
struct Core<T> {
    open: Option<T>,
    /// 失敗した理由と、開き直す時刻。うまくいくまで残す。
    broken: Option<(Trouble, Instant)>,
}

impl<T> Core<T> {
    const CLOSED: Self = Self {
        open: None,
        broken: None,
    };

    /// まだ開き直さないなら、その理由。
    fn trouble(&self) -> Option<&Trouble> {
        let (trouble, until) = self.broken.as_ref()?;
        (Instant::now() < *until).then_some(trouble)
    }

    fn fail(&mut self, name: &'static str, error: io::Error, pause: Duration) {
        let trouble = anyhow::Error::from(error).context(name).into();
        self.open = None;
        self.broken = Some((trouble, Instant::now() + pause));
    }
}

struct Video {
    /// 使っている相手。
    owner: u64,
    used: Instant,
    encoder: Encoder,
    inputs: Vec<Input>,
}

struct Jpeg {
    encoder: jpeg::Encoder,
    inputs: Vec<Input>,
}

impl Source {
    pub fn open(mode: Mode) -> Result<Self> {
        let capture = Capture::open(mode.width, mode.height).context("capture")?;
        capture.start().context("capture")?;
        Ok(Self {
            mode,
            video: Core::CLOSED,
            jpeg: Core::CLOSED,
            capture,
            opened: Instant::now(),
            newest: None,
            pictured: None,
            data: Vec::new(),
        })
    }

    /// 記録に残す様子。最初のフレームが届くまではNoneを返す。
    pub fn state(&self) -> Option<String> {
        match (&self.video.broken, &self.jpeg.broken) {
            (Some((trouble, _)), _) | (_, Some((trouble, _))) => Some(trouble.to_string()),
            _ => self.newest.map(|_| self.mode.to_string()),
        }
    }

    /// フレームが届き続けているか。
    pub fn is_alive(&mut self) -> Result<bool> {
        // 回路を待っている間に届いたフレームを、まだ受け取っていないことがある
        self.receive().context("capture")?;
        match self.newest {
            Some((_, arrived)) => Ok(arrived.elapsed() < GAP),
            None if self.opened.elapsed() > FIRST => bail!("no frames"),
            None => Ok(true),
        }
    }

    /// 最新のフレームを、ほしがっている相手に、それぞれの形で渡す。
    /// エラーを返すのは、取り込みが失敗したときと、H.264の回路が応答しないとき。
    pub fn serve(&mut self, clients: &mut [Client]) -> Result<()> {
        self.receive().context("capture")?;

        // 前のフレームを覚えている回路なので、使っている相手がやめるまで、ほかの相手には渡さない
        self.video.open.take_if(|video| {
            video.used.elapsed() > LINGER || clients.iter().all(|client| client.id != video.owner)
        });
        let owner = self.video.open.as_ref().map(|video| video.owner);
        let (video_trouble, jpeg_trouble) = (self.video.trouble(), self.jpeg.trouble());
        for client in &mut *clients {
            client.refuse(match client.format() {
                Some(Format::Video(_)) if owner.is_some_and(|owner| owner != client.id) => {
                    Some(&Trouble::Busy)
                }
                Some(Format::Video(_)) => video_trouble,
                Some(Format::Jpeg(_)) => jpeg_trouble,
                None => None,
            });
        }
        let (video_works, jpeg_works) = (video_trouble.is_none(), jpeg_trouble.is_none());

        let Some((index, frame)) = self.newest else {
            return Ok(());
        };
        let fps = self.mode.fps;
        let viewer = clients.iter().position(|client| {
            video_works
                && matches!(client.format(), Some(Format::Video(_)))
                && owner.is_none_or(|owner| owner == client.id)
                && client.wants(frame, fps)
        });
        // JPEGは、1枚のフレームから1つの画質だけを作る。画質の違う相手が増えても、H.264を遅らせない
        let is_new = self.pictured != Some(frame);
        let quality = clients
            .iter()
            .filter(|client| jpeg_works && is_new && client.wants(frame, fps))
            .filter_map(|client| match client.format()? {
                Format::Jpeg(quality) => Some((client.since, quality)),
                Format::Video(_) => None,
            })
            .min()
            .map(|(_, quality)| quality);
        if quality.is_some() {
            self.pictured = Some(frame);
        }

        // 2つの回路を同時に動かす
        let video = viewer.map(|at| (at, self.start_video(index, &mut clients[at])));
        let picture = quality.map(|quality| (quality, self.start_jpeg(index, quality)));
        if let Some((at, started)) = video {
            match started.and_then(|()| self.finish_video()) {
                Ok(key) => {
                    self.video.broken = None;
                    clients[at].send(frame, self.mode, key, &self.data);
                }
                Err(error) if error.kind() == ErrorKind::TimedOut => {
                    return Err(error).context("video encoder");
                }
                Err(error) => self.video.fail("video encoder", error, PAUSE),
            }
        }
        if let Some((quality, started)) = picture {
            match started.and_then(|()| self.finish_jpeg()) {
                Ok(()) => {
                    self.jpeg.broken = None;
                    clients
                        .iter_mut()
                        .filter(|client| client.format() == Some(Format::Jpeg(quality)))
                        .filter(|client| client.wants(frame, fps))
                        .for_each(|client| client.send(frame, self.mode, true, &self.data));
                }
                Err(error) => self.jpeg.fail("JPEG encoder", error, JPEG_PAUSE),
            }
        }
        Ok(())
    }

    /// 届いているうちで最新のフレームを受け取り、前のフレームのバッファーを返す。
    fn receive(&mut self) -> io::Result<()> {
        if let Some(index) = self.capture.newest()?
            && let Some((old, _)) = self.newest.replace((index, Instant::now()))
        {
            self.capture.give_back(old)?;
        }
        Ok(())
    }

    fn start_video(&mut self, index: usize, client: &mut Client) -> io::Result<()> {
        let owner = client.id;
        let Some((codec, stream)) = client.as_video() else {
            return Ok(());
        };
        let fps = match stream.fps {
            0 => self.mode.fps,
            limit => self.mode.fps.min(limit.into()),
        };
        let bitrate = 1000 * u32::from(stream.bitrate);
        let video = match &mut self.video.open {
            Some(video) => video,
            closed => {
                let encoder = Encoder::open(Settings {
                    codec,
                    width: self.mode.width,
                    height: self.mode.height,
                    stride: self.capture.stride,
                    fps: self.mode.fps,
                    bitrate,
                })?;
                let inputs = import(self.capture.buffers(), |buffer| encoder.import(buffer))?;
                closed.insert(Video {
                    owner,
                    used: Instant::now(),
                    encoder,
                    inputs,
                })
            }
        };
        video.used = Instant::now();
        video.encoder.set_fps(fps);
        video.encoder.set_bitrate(bitrate);
        video.encoder.set_gop(stream.gop.into());
        video.encoder.set_vbr(stream.vbr);
        if mem::take(&mut stream.key) {
            video.encoder.request_keyframe();
        }
        video.encoder.start(&video.inputs[index])
    }

    fn finish_video(&mut self) -> io::Result<bool> {
        self.data.clear();
        match &mut self.video.open {
            Some(video) => video.encoder.finish(&mut self.data),
            None => Ok(false),
        }
    }

    fn start_jpeg(&mut self, index: usize, quality: u32) -> io::Result<()> {
        let jpeg = match &mut self.jpeg.open {
            Some(jpeg) => jpeg,
            closed => {
                let (width, height) = (self.mode.width, self.mode.height);
                let encoder = jpeg::Encoder::open(width, height, self.capture.stride)?;
                let inputs = import(self.capture.buffers(), |buffer| encoder.import(buffer))?;
                closed.insert(Jpeg { encoder, inputs })
            }
        };
        jpeg.encoder.start(&jpeg.inputs[index], quality)
    }

    fn finish_jpeg(&mut self) -> io::Result<()> {
        self.data.clear();
        match &mut self.jpeg.open {
            Some(jpeg) => jpeg.encoder.finish(&mut self.data),
            None => Ok(()),
        }
    }
}

fn import(
    buffers: &[OwnedFd],
    import: impl Fn(BorrowedFd<'_>) -> io::Result<Input>,
) -> io::Result<Vec<Input>> {
    buffers
        .iter()
        .map(|buffer| import(buffer.as_fd()))
        .collect()
}

/// フレームが届くと読めるようになる。
impl AsFd for Source {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.capture.as_fd()
    }
}
