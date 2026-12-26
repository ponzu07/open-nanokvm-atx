//! 映像プログラムから、頼んだ形のフレームを1枚ずつ受け取る。

#![deny(unsafe_code)]

use std::{
    ffi::c_int,
    io::{self, ErrorKind, Read, Write},
    mem,
    os::unix::net::UnixStream,
    thread,
    time::Duration,
};

use common::video::{codec, command, packet};

use crate::Trouble;

/// 毎秒1枚に絞ったときも、次の1枚が届くまで待てる長さ。
/// 待つ間は、設定の変更も方式の切り替えも待たされるので、これより長くしない。
const LIMIT: Duration = Duration::from_millis(1500);
/// 映像プログラムにつながらないときと、1度待ちきれなかった後に待つ長さ。
/// 待たずに返すと、サーバーは8msごとに呼んでくる。
const PAUSE: Duration = Duration::from_millis(100);

/// 映像がない。ページは「信号なし」と表示する。
const NO_IMAGE: c_int = -1;
/// 符号化に失敗した。
const ENCODER_ERROR: c_int = -2;

pub struct Video {
    /// 映像プログラムの待ち受け。
    path: &'static str,
    stream: Option<UnixStream>,
    /// 受け取っている方式。
    codec: u16,
    /// 最後に指定された値。つなぎ直すたびに送る。
    settings: [(u8, u16); 5],
    /// 1件を頼んで、まだ受け取り終えていない。
    waiting: bool,
    /// 受け取っている途中の1件。
    incoming: Vec<u8>,
    /// 最後に渡した1件。次を渡すまで、サーバーが読む。
    given: Vec<u8>,
    trouble: Trouble,
}

impl Video {
    pub const fn new(path: &'static str) -> Self {
        Self {
            path,
            stream: None,
            codec: codec::JPEG,
            // サーバーは、最初に全部を指定してくる
            settings: [
                (command::RATE_CONTROL, 1),
                (command::BITRATE, 8000),
                (command::QUALITY, 80),
                (command::FPS, 0),
                (command::GOP, 0),
            ],
            waiting: false,
            incoming: Vec::new(),
            given: Vec::new(),
            trouble: Trouble::NONE,
        }
    }

    /// 切断する。符号化も止まる。
    pub fn close(&mut self) {
        self.stream = None;
        self.waiting = false;
    }

    /// 次のフレームを待ち、単独で復号できるかどうかと、中身を返す。
    pub fn read(&mut self, codec: u16) -> Result<(bool, &[u8]), c_int> {
        if self.codec != codec {
            // H.264とH.265は同時に使えないので、先に切断する
            self.close();
            self.codec = codec;
        }
        let kind = match self.receive() {
            Ok(kind) => kind,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                // 間に合わなかった答えは、次に呼ばれたときに受け取る
                self.trouble.report("映像プログラムが答えない".into());
                return Err(NO_IMAGE);
            }
            Err(error) => {
                self.close();
                self.trouble.report(format!("映像プログラム: {error}"));
                return Err(NO_IMAGE);
            }
        };
        match kind {
            packet::KEY | packet::DELTA => {
                mem::swap(&mut self.given, &mut self.incoming);
                self.trouble = Trouble::NONE;
                Ok((kind == packet::KEY, &self.given[packet::HEADER..]))
            }
            packet::NO_SIGNAL => Err(NO_IMAGE),
            _ => {
                let reason = String::from_utf8_lossy(&self.incoming[packet::HEADER..]);
                self.trouble.report(reason.into_owned());
                Err(ENCODER_ERROR)
            }
        }
    }

    /// 1件を受け取り、種類を返す。
    fn receive(&mut self) -> io::Result<u32> {
        let mut stream: &UnixStream = match &mut self.stream {
            Some(stream) => stream,
            closed => closed.insert(connect(self.path, self.codec, &self.settings)?),
        };
        if self.waiting {
            stream.set_read_timeout(Some(PAUSE))?;
        } else {
            stream.set_read_timeout(Some(LIMIT))?;
            stream.write_all(&command::encode(command::NEXT, 0))?;
            self.waiting = true;
            self.incoming.clear();
        }
        loop {
            let length = self.incoming.first_chunk().copied();
            let length = length.map_or(0, u32::from_le_bytes) as usize;
            let missing = packet::HEADER + length - self.incoming.len();
            if missing == 0 {
                break;
            }
            let mut rest = stream.take(missing as u64);
            if rest.read_to_end(&mut self.incoming)? == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
        }
        self.waiting = false;
        let kind = [4, 5, 6, 7].map(|at| self.incoming[at]);
        Ok(u32::from_le_bytes(kind))
    }

    /// 値を覚える。つながっていれば、映像を止めずに伝える。
    pub fn set(&mut self, name: u8, value: u16) {
        if self.setting(name) != value {
            self.settings
                .iter_mut()
                .filter(|setting| setting.0 == name)
                .for_each(|setting| setting.1 = value);
            self.send(name, value);
        }
    }

    pub fn setting(&self, name: u8) -> u16 {
        let found = self.settings.iter().find(|setting| setting.0 == name);
        found.map_or(0, |setting| setting.1)
    }

    /// 次のフレームをキーフレームにする。つながっていなくても、最初の1枚は必ずキーフレームになる。
    pub fn request_key(&mut self) {
        self.send(command::KEY, 0);
    }

    fn send(&mut self, name: u8, value: u16) {
        if let Some(stream) = &mut self.stream
            && stream.write_all(&command::encode(name, value)).is_err()
        {
            self.close();
        }
    }
}

fn connect(path: &str, codec: u16, settings: &[(u8, u16)]) -> io::Result<UnixStream> {
    let mut stream = UnixStream::connect(path).inspect_err(|_| thread::sleep(PAUSE))?;
    stream.set_write_timeout(Some(LIMIT))?;
    let mut hello = Vec::from(command::encode(command::CODEC, codec));
    for &(name, value) in settings {
        hello.extend(command::encode(name, value));
    }
    stream.write_all(&hello)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// つながっている`Video`と、映像プログラムの代わり。
    fn connected() -> (Video, UnixStream) {
        let (stream, program) = UnixStream::pair().unwrap();
        program
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let mut video = Video::new("");
        video.stream = Some(stream);
        (video, program)
    }

    /// 映像プログラムに届いている指示。
    fn received(program: &mut UnixStream) -> Vec<[u8; 4]> {
        let mut data = Vec::new();
        let _ = program.read_to_end(&mut data);
        data.as_chunks().0.to_vec()
    }

    fn answer(kind: u32, data: &[u8]) -> Vec<u8> {
        let length = data.len() as u32;
        let header = [length, kind, 0].map(u32::to_le_bytes);
        [header.as_flattened(), data].concat()
    }

    #[test]
    fn goes_on_with_an_answer_that_came_too_late() {
        let (mut video, mut program) = connected();
        assert_eq!(video.read(codec::JPEG), Err(NO_IMAGE));
        let start = Instant::now();
        for part in answer(packet::KEY, b"frame").chunks(3) {
            assert_eq!(video.read(codec::JPEG), Err(NO_IMAGE));
            program.write_all(part).unwrap();
        }
        assert!(start.elapsed() < LIMIT);
        assert_eq!(video.read(codec::JPEG), Ok((true, &b"frame"[..])));
        let next = command::encode(command::NEXT, 0);
        assert_eq!(received(&mut program), [next]);
        assert_eq!(video.read(codec::JPEG), Err(NO_IMAGE));
        assert_eq!(received(&mut program), [next]);
    }

    #[test]
    fn tells_no_signal_from_an_error() {
        let (mut video, mut program) = connected();
        for (kind, result) in [
            (packet::DELTA, Ok((false, &b"text"[..]))),
            (packet::NO_SIGNAL, Err(NO_IMAGE)),
            (packet::FAILED, Err(ENCODER_ERROR)),
        ] {
            program.write_all(&answer(kind, b"text")).unwrap();
            assert_eq!(video.read(codec::JPEG), result);
        }
        drop(program);
        assert_eq!(video.read(codec::JPEG), Err(NO_IMAGE));
        assert!(video.stream.is_none());
    }

    #[test]
    fn sends_only_what_changed() {
        let (mut video, mut program) = connected();
        video.set(command::GOP, 50);
        video.set(command::GOP, 50);
        video.request_key();
        assert_eq!(video.setting(command::GOP), 50);
        let expected = [(command::GOP, 50), (command::KEY, 0)];
        assert_eq!(
            received(&mut program),
            expected.map(|(name, value)| command::encode(name, value))
        );
    }
}
