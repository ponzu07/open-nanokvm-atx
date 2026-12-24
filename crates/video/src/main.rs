//! HDMIの映像を取り込み、H.264にしてサーバーへ送る。
//!
//! 取り込みとエンコーダーの装置は、渡した番地のメモリーをそのまま読み書きする。
//! ネットワークに触れるサーバーにはその権限を渡さず、このプログラムだけが使う。

mod capture;

use std::{
    fmt, fs,
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::net::{UnixListener, UnixStream},
    },
    process,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use capture::Capture;
use common::{command, packet};
use rustix::net::{RecvFlags, recv};
use vc8000e::{Encoder, Settings};

/// 1件の先頭に付ける、長さと種類。
const HEADER: usize = 5;

/// 今届いている映像の幅、高さ、リフレッシュレート。映像がなければすべて0。
const MODE: &str = "/sys/bus/i2c/devices/0-002b/mode";

fn main() -> Result<()> {
    // 待ち受けのソケットはinitが作り、標準入力で渡す
    let listener = UnixListener::from(io::stdin().as_fd().try_clone_to_owned()?);
    for stream in listener.incoming() {
        serve(stream?)?;
    }
    Ok(())
}

/// サーバーが切断するまで送り続ける。
fn serve(mut stream: UnixStream) -> Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut rate = [0; 4];
    if stream.read_exact(&mut rate).is_err() {
        return Ok(());
    }
    stream.set_read_timeout(Some(Duration::from_millis(5)))?;
    let mut server = Server {
        stream,
        connected: true,
        rate: u32::from_le_bytes(rate),
        key: false,
        ready: true,
    };
    let mut shown = String::new();
    while server.connected {
        let status = match Mode::read() {
            None => "no signal".to_owned(),
            Some(mode) => match encode(mode, &mut server) {
                Err(error) if server.connected => format!("{mode}: {error:#}"),
                _ => continue,
            },
        };
        let _ = server.send_status(&status);
        if status != shown {
            println!("video: {status}");
            shown = status;
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// 解像度が変わるまで送り続ける。
fn encode(mode: Mode, server: &mut Server) -> Result<()> {
    let (progress, watched) = mpsc::channel();
    thread::spawn(move || watch(&watched));

    let mut rate = server.rate;
    let capture = Capture::open(mode.width, mode.height)?;
    let mut encoder = Encoder::open(Settings {
        width: mode.width,
        height: mode.height,
        stride: capture.stride / 2, // 1画素は2バイト
        fps: mode.fps,
        bitrate: rate * 1000,
    })?;
    let inputs = capture
        .buffers()
        .iter()
        .map(|buffer| encoder.import(buffer.as_fd()))
        .collect::<io::Result<Vec<_>>>()?;
    capture.start()?;

    let started = Instant::now();
    let mut checked = None::<Instant>;
    let mut packet = Vec::new();
    loop {
        let _ = progress.send(());
        let Some(index) = capture.newest(Duration::from_millis(200))? else {
            // 途切れると、始め直すまで届かないことがある
            if checked.is_some() || mode.has_changed() {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(2) {
                bail!("no frames");
            }
            continue;
        };
        server.read_commands();
        if !server.connected {
            return Ok(());
        }
        if server.rate != rate {
            rate = server.rate;
            encoder.set_bitrate(rate * 1000);
        }
        if server.key {
            server.key = false;
            encoder.request_keyframe();
        }
        if server.ready {
            packet.clear();
            packet.resize(HEADER, 0);
            let key = encoder.encode(&inputs[index], &mut packet)?;
            server.ready = false;
            packet[4] = if key { packet::KEY } else { packet::DELTA };
            server.send(&mut packet)?;
        }
        capture.give_back(index)?;

        if checked.is_none_or(|time| time.elapsed() > Duration::from_secs(1)) {
            checked = Some(Instant::now());
            if mode.has_changed() {
                return Ok(());
            }
            server.send_status(&mode.to_string())?;
        }
    }
}

/// 装置が応答しないと、待っている呼び出しは戻らない。
/// 10秒進まなければ終わり、initに起動し直させる。
fn watch(progress: &Receiver<()>) {
    loop {
        match progress.recv_timeout(Duration::from_secs(10)) {
            Ok(()) => {}
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                println!("video: 装置が応答しない");
                process::exit(1);
            }
        }
    }
}

struct Server {
    stream: UnixStream,
    connected: bool,
    /// ビットレート(kbit/s)。
    rate: u32,
    /// キーフレームを頼まれた。
    key: bool,
    /// 次のフレームを頼まれた。
    ready: bool,
}

impl Server {
    /// 先頭のHEADERバイトのうち、長さを埋めて送る。
    fn send(&mut self, packet: &mut [u8]) -> io::Result<()> {
        let length = (packet.len() - HEADER + 1) as u32;
        packet[..4].copy_from_slice(&length.to_le_bytes());
        let result = self.stream.write_all(packet);
        self.connected = result.is_ok();
        result
    }

    fn send_status(&mut self, text: &str) -> io::Result<()> {
        let mut packet = vec![0, 0, 0, 0, packet::STATUS];
        packet.extend(text.bytes());
        self.send(&mut packet)
    }

    /// 届いている指示を読む。次のフレームをまだ頼まれていなければ、少しだけ待つ。
    fn read_commands(&mut self) {
        let mut command = [0; 4];
        loop {
            let flags = if self.ready {
                RecvFlags::DONTWAIT
            } else {
                RecvFlags::empty()
            };
            // 送る側は4バイトずつ書くので、途中で切れて届くことはない
            match recv(&self.stream, &mut command, flags) {
                Ok((4, _)) => {}
                Ok(_) => {
                    self.connected = false;
                    return;
                }
                Err(_) => return,
            }
            match u32::from_le_bytes(command) {
                command::KEY => self.key = true,
                command::NEXT => self.ready = true,
                rate => self.rate = rate,
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Mode {
    width: u32,
    height: u32,
    fps: u32,
}

impl Mode {
    /// 今届いている映像。なければNoneを返す。
    fn read() -> Option<Self> {
        Self::parse(&fs::read_to_string(MODE).ok()?)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut values = text
            .split_whitespace()
            .map_while(|value| value.parse().ok());
        let mut next = || values.next();
        let (width, height, fps) = (next()?, next()?, next()?);
        (width > 0 && height > 0).then_some(Self {
            width,
            height,
            // 測れなかったときも、目安があれば符号化できる
            fps: if (1..=240).contains(&fps) { fps } else { 60 },
        })
    }

    /// 届いている映像が変わったか。測ったリフレッシュレートは、同じ映像でも1だけ揺れる。
    fn has_changed(self) -> bool {
        Self::read().is_none_or(|now| {
            (now.width, now.height) != (self.width, self.height) || now.fps.abs_diff(self.fps) > 1
        })
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}x{} {}Hz", self.width, self.height, self.fps)
    }
}

#[cfg(test)]
mod tests {
    use super::Mode;

    #[test]
    fn reads_the_mode() {
        let read = |text| Mode::parse(text).map(|mode| mode.to_string());
        assert_eq!(read("2560 1440 59\n").as_deref(), Some("2560x1440 59Hz"));
        assert_eq!(read("2560 1440 0\n").as_deref(), Some("2560x1440 60Hz"));
        assert_eq!(read("0 0 0\n"), None);
        assert_eq!(read(""), None);
    }
}
