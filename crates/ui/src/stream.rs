//! 映像の送り具合。PiKVMのときはuStreamerに、ほかのときは映像プログラムに聞く。

use std::{
    io::{
        self,
        ErrorKind::{ConnectionRefused, NotFound},
        Read, Write,
    },
    os::unix::net::UnixStream,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use common::video::{self, codec, command, packet};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
use serde_json::Value;

use crate::deadline::Deadline;

const USTREAMER: &str = "/run/kvmd/ustreamer.sock";
/// 相手が固まっていても、画面とボタンを待たせない長さ。
const LIMIT: Duration = Duration::from_millis(300);

#[derive(Debug, PartialEq)]
pub struct Stream {
    /// 誰かが映像を見ている。
    pub watched: bool,
    pub kind: &'static str,
    pub fps: u64,
    pub quality: &'static str,
}

/// 相手が動いていなければNone。
pub fn read() -> Option<Stream> {
    match open(USTREAMER) {
        Ok(socket) => ustreamer(socket),
        // PiKVMではない。uStreamerが動いているときは、映像プログラムにつながったままなので、
        // 映像プログラムに聞いても、人が見ているかは分からない
        Err(error) if matches!(error.kind(), NotFound | ConnectionRefused) => {
            open(video::VIDEO).map_err(Into::into).and_then(program)
        }
        Err(error) => Err(error.into()),
    }
    .ok()
}

/// 待ち行列があふれていても、待たずに失敗する。
fn open(path: &str) -> io::Result<UnixStream> {
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let socket = socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    connect(&socket, &SocketAddrUnix::new(path)?)?;
    let socket = UnixStream::from(socket);
    socket.set_nonblocking(false)?;
    socket.set_write_timeout(Some(LIMIT))?;
    Ok(socket)
}

fn program(mut socket: UnixStream) -> Result<Stream> {
    socket.write_all(&command::encode(command::STATUS, 0))?;
    let mut answer = Deadline::new(socket, LIMIT);
    let mut header = [0; packet::HEADER];
    answer.read_exact(&mut header)?;
    let (kind, _) = header[4..].split_first_chunk().context("種類がない")?;
    ensure!(
        u32::from_le_bytes(*kind) == packet::STATUS,
        "STATUSの答えではない"
    );
    let mut status = [0; 8];
    answer.read_exact(&mut status)?;
    let status = video::Status::decode(status);
    let (kind, quality) = match status.codec.into() {
        codec::H264 => ("H264", bitrate(status.bitrate.into())),
        codec::H265 => ("H265", bitrate(status.bitrate.into())),
        // まだ誰も見ていない。純正と同じく、公式のサーバーの初めの設定(8000kbit/s)を出す
        _ if status.quality == 0 => ("H264", bitrate(8000)),
        _ => ("MJPEG", jpeg(status.quality.into())),
    };
    Ok(Stream {
        watched: status.viewers > 0,
        kind,
        fps: status.fps.into(),
        quality,
    })
}

fn ustreamer(mut socket: UnixStream) -> Result<Stream> {
    socket.write_all(b"GET /state HTTP/1.0\r\n\r\n")?;
    let mut answer = String::new();
    Deadline::new(socket, LIMIT)
        .take(65536)
        .read_to_string(&mut answer)?;
    let (_, body) = answer.split_once("\r\n\r\n").context("本文がない")?;
    let state = &serde_json::from_str::<Value>(body)?["result"];
    let number = |value: &Value| value.as_u64().unwrap_or(0);
    let read = |sink: &str| state["sinks"][sink]["has_clients"] == true;
    let (h264, mjpeg) = (read("h264"), number(&state["stream"]["clients"]) > 0);
    let (kind, fps, quality) = if mjpeg && !h264 {
        let quality = jpeg(number(&state["encoder"]["quality"]));
        ("MJPEG", &state["stream"]["queued_fps"], quality)
    } else {
        let quality = bitrate(number(&state["h264"]["bitrate"]));
        ("H264", &state["h264"]["fps"], quality)
    };
    let watched = h264 || mjpeg || read("jpeg");
    Ok(Stream {
        watched,
        kind,
        // 見る人がいなくても、符号化は続いている
        fps: if watched { number(fps) } else { 0 },
        quality,
    })
}

/// 区切りは、純正の画面のプログラムに値を渡して測ったものと同じ。
fn bitrate(kilobits: u64) -> &'static str {
    match kilobits {
        0..3500 => "LOW",
        3500..4500 => "MIDDLE",
        4500..7500 => "HIGH",
        _ => "EXTRA",
    }
}

fn jpeg(quality: u64) -> &'static str {
    match quality {
        0..60 => "LOW",
        60..75 => "MIDDLE",
        75..90 => "HIGH",
        _ => "EXTRA",
    }
}

#[cfg(test)]
mod tests {
    use std::{
        env, fs, net::Shutdown, os::unix::net::UnixListener, process, thread, time::Instant,
    };

    use serde_json::json;

    use super::*;

    /// 映像プログラムが`status`を答えたときの表示。
    fn from_program(status: video::Status) -> Stream {
        let (ours, mut program) = UnixStream::pair().unwrap();
        let header = [[8, 0, 0, 0], [4, 0, 0, 0], [0; 4]].concat();
        program.write_all(&header).unwrap();
        program.write_all(&status.encode()).unwrap();
        let stream = super::program(ours).unwrap();
        let mut asked = Vec::new();
        program.read_to_end(&mut asked).unwrap();
        assert_eq!(asked, [command::STATUS, 0, 0, 0]);
        stream
    }

    #[test]
    fn video_program_with_viewers() {
        let status = video::Status {
            viewers: 1,
            codec: 2,
            quality: 0,
            fps: 60,
            bitrate: 3000,
        };
        let expected = Stream {
            watched: true,
            kind: "H265",
            fps: 60,
            quality: "LOW",
        };
        assert_eq!(from_program(status), expected);
    }

    #[test]
    fn video_program_nobody_has_used_yet() {
        let expected = Stream {
            watched: false,
            kind: "H264",
            fps: 0,
            quality: "EXTRA",
        };
        assert_eq!(from_program(video::Status::default()), expected);
        let mjpeg = video::Status {
            quality: 80,
            ..Default::default()
        };
        assert_eq!(from_program(mjpeg).kind, "MJPEG");
    }

    #[test]
    fn quality_has_the_borders_of_the_stock_program() {
        for (kilobits, name) in [
            (0, "LOW"),
            (3499, "LOW"),
            (3500, "MIDDLE"),
            (4499, "MIDDLE"),
            (4500, "HIGH"),
            (7499, "HIGH"),
            (7500, "EXTRA"),
        ] {
            assert_eq!(bitrate(kilobits), name, "{kilobits}");
        }
    }

    /// uStreamerが`state`を答えたときの表示。
    fn from_ustreamer(state: &Value) -> Stream {
        let (ours, mut ustreamer) = UnixStream::pair().unwrap();
        write!(
            ustreamer,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{state}"
        )
        .unwrap();
        ustreamer.shutdown(Shutdown::Write).unwrap();
        super::ustreamer(ours).unwrap()
    }

    #[test]
    fn ustreamer_with_and_without_viewers() {
        let state = |h264: bool, clients: u32| {
            json!({"ok": true, "result": {
                "encoder": {"type": "CPU", "quality": 80},
                "h264": {"bitrate": 5000, "gop": 30, "online": h264, "fps": 58},
                "sinks": {"jpeg": {"has_clients": false}, "h264": {"has_clients": h264}},
                "stream": {"queued_fps": 25, "clients": clients, "clients_stat": {}},
            }})
        };
        let stream = |watched, kind, fps, quality| Stream {
            watched,
            kind,
            fps,
            quality,
        };
        assert_eq!(
            from_ustreamer(&state(true, 0)),
            stream(true, "H264", 58, "HIGH")
        );
        assert_eq!(
            from_ustreamer(&state(true, 1)),
            stream(true, "H264", 58, "HIGH")
        );
        assert_eq!(
            from_ustreamer(&state(false, 1)),
            stream(true, "MJPEG", 25, "HIGH")
        );
        assert_eq!(
            from_ustreamer(&state(false, 0)),
            stream(false, "H264", 0, "HIGH")
        );
    }

    #[test]
    fn broken_answers_are_errors() {
        for answer in [
            &b""[..],
            b"\x08\0\0\0\x03\0\0\0\0\0\0\0reason..",
            b"HTTP/1.1 200 OK\r\n\r\n{",
        ] {
            for read in [super::program, super::ustreamer] {
                let (ours, mut theirs) = UnixStream::pair().unwrap();
                theirs.write_all(answer).unwrap();
                theirs.shutdown(Shutdown::Write).unwrap();
                read(ours).unwrap_err();
            }
        }
    }

    #[test]
    fn a_hanging_program_holds_nobody_up() {
        let path = env::temp_dir().join(format!("nanokvm-ui-hanging-{}", process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        rustix::net::listen(&listener, 0).unwrap();
        let start = Instant::now();
        let waiting = open(path.to_str().unwrap()).unwrap();
        let queue_full = open(path.to_str().unwrap()).unwrap_err();
        fs::remove_file(path).unwrap();
        assert_eq!(queue_full.kind(), io::ErrorKind::WouldBlock);
        super::program(waiting).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_dripping_program_holds_nobody_up() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        thread::spawn(move || {
            for _ in 0..200 {
                theirs.write_all(b"x")?;
                thread::sleep(LIMIT / 6);
            }
            io::Result::Ok(())
        });
        let start = Instant::now();
        super::ustreamer(ours).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
