//! つないできた相手。映像を続けて受け取るものと、画面を1枚だけ撮るものがある。

use std::{
    fmt,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use common::video::{Status, codec, command, packet};
use rustix::event::PollFlags;
use vc8000e::Codec;

use crate::{signal::Mode, snapshot};

/// 映像を渡せないことを答えるまでの時間。すぐに答えると、相手もすぐに頼み直してくる。
const PATIENCE: Duration = Duration::from_millis(100);
const SECOND: Duration = Duration::from_secs(1);

pub struct Client {
    /// 接続ごとに違う番号。
    pub id: u64,
    socket: UnixStream,
    kind: Kind,
    /// 待たせ始めた時刻。
    pub since: Instant,
    /// 送っている答えと、そのうち送り終えた長さ。
    answer: Vec<u8>,
    sent: usize,
}

enum Kind {
    Stream(Stream),
    Snapshot(Snapshot),
}

/// 続けて受け取る相手の設定と、渡した様子。
pub struct Stream {
    codec: Option<u16>,
    quality: u16,
    /// 1秒あたりの枚数の上限。0なら入力のまま。
    pub fps: u16,
    /// kbit/s
    pub bitrate: u16,
    pub gop: u16,
    pub vbr: bool,
    /// キーフレームを頼まれた。
    pub key: bool,
    /// まだ答えていないNEXTの数。
    asked: usize,
    /// この1秒に渡したフレームが、届いた時刻。
    frames: Vec<Instant>,
    /// 上限の枚数を守るために、次のフレームを待つ時刻。
    due: Option<Instant>,
}

enum Snapshot {
    /// 届いている途中の要求。
    Reading(Vec<u8>),
    Waiting(snapshot::Request),
    Answered,
}

/// 相手がほしがる形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Video(Codec),
    /// 値は画質
    Jpeg(u32),
}

/// 映像を渡せない理由。
pub enum Trouble {
    NoSignal,
    /// 省電力で切っていた取り込みチップが、まだ映像を見つけていない。
    Waking,
    /// H.264かH.265を、ほかの相手が受け取っている。
    Busy,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Trouble {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NoSignal => write!(f, "no signal"),
            Self::Waking => write!(f, "waking up"),
            Self::Busy => write!(f, "the video encoder is in use"),
            Self::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

impl Client {
    pub fn stream(socket: UnixStream) -> io::Result<Self> {
        let stream = Stream {
            codec: None,
            quality: 80,
            fps: 0,
            bitrate: 8000,
            gop: 0,
            vbr: false,
            key: false,
            asked: 0,
            frames: Vec::new(),
            due: None,
        };
        Self::new(socket, Kind::Stream(stream))
    }

    pub fn snapshot(socket: UnixStream) -> io::Result<Self> {
        Self::new(socket, Kind::Snapshot(Snapshot::Reading(Vec::new())))
    }

    fn new(socket: UnixStream, kind: Kind) -> io::Result<Self> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        socket.set_nonblocking(true)?;
        Ok(Self {
            id: COUNT.fetch_add(1, Ordering::Relaxed),
            socket,
            kind,
            since: Instant::now(),
            answer: Vec::new(),
            sent: 0,
        })
    }

    /// 何が起きたら`update`を呼ぶか。
    pub fn events(&self) -> PollFlags {
        if self.answer.is_empty() {
            PollFlags::IN
        } else {
            PollFlags::OUT
        }
    }

    /// 答えの残りを送り、届いている指示を読む。
    /// 用が済んだか、切断されたか、間違った指示が届いたら、エラーを返す。
    pub fn update(&mut self, status: Status) -> io::Result<()> {
        self.flush()?;
        if !self.answer.is_empty() {
            // 答えを受け取らない相手の指示まで読むと、答えが溜まり続ける
            return Ok(());
        }
        let mut data = [0; 4096];
        let data = match self.socket.read(&mut data) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(size) => &data[..size],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => return Err(error),
        };
        if !self.is_waiting() {
            self.since = Instant::now();
        }
        match &mut self.kind {
            Kind::Stream(stream) => {
                // 指示は4バイトずつ書かれるので、途中で切れて届くことはない
                let (commands, []) = data.as_chunks() else {
                    return Err(invalid("途中で切れている"));
                };
                for &[name, _, low, high] in commands {
                    if name == command::STATUS {
                        let status = status.encode();
                        self.answer.extend(header(packet::STATUS, (0, 0), &status));
                        self.answer.extend(status);
                    } else {
                        stream.set(name, u16::from_le_bytes([low, high]))?;
                    }
                }
                self.flush()
            }
            Kind::Snapshot(snapshot) => {
                let Snapshot::Reading(line) = snapshot else {
                    return Err(invalid("1つの接続で撮れるのは1枚"));
                };
                line.extend_from_slice(data);
                match snapshot::Request::parse(line) {
                    Ok(Some(request)) => *snapshot = Snapshot::Waiting(request),
                    Ok(None) => {}
                    Err((code, message)) => self.reply(&snapshot::failure(code, message), &[]),
                }
                Ok(())
            }
        }
    }

    /// ほしい形。まだ決まっていなければNoneを返す。
    pub fn format(&self) -> Option<Format> {
        match &self.kind {
            Kind::Stream(stream) => Some(match stream.codec? {
                codec::JPEG => Format::Jpeg(stream.quality.into()),
                codec::H264 => Format::Video(Codec::H264),
                _ => Format::Video(Codec::H265),
            }),
            Kind::Snapshot(Snapshot::Waiting(request)) => Some(Format::Jpeg(request.quality)),
            Kind::Snapshot(_) => None,
        }
    }

    /// H.264かH.265を受け取る相手なら、その設定。
    pub fn as_video(&mut self) -> Option<(Codec, &mut Stream)> {
        match (self.format()?, &mut self.kind) {
            (Format::Video(codec), Kind::Stream(stream)) => Some((codec, stream)),
            _ => None,
        }
    }

    /// 見ている相手なら、その様子。
    pub fn status(&self) -> Option<Status> {
        let Kind::Stream(stream) = &self.kind else {
            return None;
        };
        let recent = |frame: &&Instant| frame.elapsed() < SECOND;
        let fps = stream.frames.iter().filter(recent).count();
        let status = Status {
            viewers: 1,
            codec: stream.codec? as u8,
            quality: stream.quality as u8,
            fps: fps as u16,
            bitrate: stream.bitrate,
        };
        (fps > 0 || self.is_waiting()).then_some(status)
    }

    /// 1件を頼まれている。
    pub fn is_waiting(&self) -> bool {
        match &self.kind {
            Kind::Stream(stream) => stream.asked > 0 && self.answer.is_empty(),
            Kind::Snapshot(snapshot) => matches!(snapshot, Snapshot::Waiting(_)),
        }
    }

    /// `frame`に届いたフレームを渡すか。`fps`は入力の、1秒あたりの枚数。
    pub fn wants(&self, frame: Instant, fps: u32) -> bool {
        let good = match &self.kind {
            Kind::Stream(stream) => stream.wants(frame, fps),
            // 頼まれるより前に写った画面では困る
            Kind::Snapshot(_) => frame >= self.since + SECOND / fps,
        };
        good && self.is_waiting()
    }

    /// `frame`に届いたフレームを渡す。
    pub fn send(&mut self, frame: Instant, mode: Mode, key: bool, data: &[u8]) {
        match &mut self.kind {
            Kind::Stream(stream) => {
                stream.take(frame);
                let kind = if key { packet::KEY } else { packet::DELTA };
                self.reply(&header(kind, (mode.width, mode.height), data), data);
            }
            Kind::Snapshot(_) => self.reply(&snapshot::success(mode, data.len()), data),
        }
    }

    /// 待たせすぎた相手に、渡せない理由を答える。続けて受け取る相手には、`trouble`がなければ答えない。
    pub fn refuse(&mut self, trouble: Option<&Trouble>) {
        if !self.is_waiting() {
            return;
        }
        let waited = self.since.elapsed();
        match (&self.kind, trouble) {
            // 起きるまでの時間は、頼んだ相手には分からないので、待つ長さに数えない
            (Kind::Snapshot(_), Some(Trouble::Waking)) => self.since = Instant::now(),
            (Kind::Stream(_), Some(trouble)) if waited >= PATIENCE => {
                let (kind, reason) = match trouble {
                    Trouble::NoSignal | Trouble::Waking => (packet::NO_SIGNAL, String::new()),
                    _ => (packet::FAILED, trouble.to_string()),
                };
                let reason = reason.as_bytes();
                self.reply(&header(kind, (0, 0), reason), reason);
            }
            (Kind::Snapshot(Snapshot::Waiting(request)), _) if waited >= request.timeout => {
                let reason = trouble.map_or("snapshot timeout".into(), Trouble::to_string);
                self.reply(&snapshot::failure(snapshot::TIMEOUT, &reason), &[]);
            }
            _ => {}
        }
    }

    fn reply(&mut self, header: &[u8], data: &[u8]) {
        match &mut self.kind {
            Kind::Stream(stream) => stream.asked -= 1,
            Kind::Snapshot(snapshot) => *snapshot = Snapshot::Answered,
        }
        self.since = Instant::now();
        self.answer.extend_from_slice(header);
        self.answer.extend_from_slice(data);
        // 送れない相手は、次の`update`で分かる
        let _ = self.flush();
    }

    /// 答えの残りを、送れるだけ送る。受け取らない相手を待つと、ほかの相手の映像まで止まる。
    fn flush(&mut self) -> io::Result<()> {
        while self.sent < self.answer.len() {
            match self.socket.write(&self.answer[self.sent..]) {
                Ok(size) => self.sent += size,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        self.answer.clear();
        self.sent = 0;
        if matches!(self.kind, Kind::Snapshot(Snapshot::Answered)) {
            self.socket.shutdown(Shutdown::Both)?;
        }
        Ok(())
    }
}

impl AsFd for Client {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

impl Stream {
    fn set(&mut self, name: u8, value: u16) -> io::Result<()> {
        match (name, value) {
            (command::CODEC, codec::JPEG | codec::H264 | codec::H265) if self.codec.is_none() => {
                self.codec = Some(value);
            }
            (command::NEXT, _) if self.codec.is_some() => self.asked += 1,
            (command::KEY, _) => self.key = true,
            (command::BITRATE, 1..) => self.bitrate = value,
            (command::QUALITY, 1..=100) => self.quality = value,
            (command::FPS, _) => self.fps = value,
            (command::GOP, _) => self.gop = value,
            (command::RATE_CONTROL, 0 | 1) => self.vbr = value == 1,
            _ => return Err(invalid(&format!("{name} {value}"))),
        }
        Ok(())
    }

    fn wants(&self, frame: Instant, fps: u32) -> bool {
        // 届く時刻は少し揺れるので、間隔の半分までは早くてもよい
        let early = SECOND / fps / 2;
        self.frames.last() != Some(&frame)
            && (self.fps == 0 || self.due.is_none_or(|due| frame + early >= due))
    }

    fn take(&mut self, frame: Instant) {
        self.frames.retain(|frame| frame.elapsed() < SECOND);
        self.frames.push(frame);
        if self.fps > 0 {
            let due = self.due.unwrap_or(frame) + SECOND / self.fps.into();
            self.due = Some(due.max(frame));
        }
    }
}

fn header(kind: u32, (width, height): (u32, u32), data: &[u8]) -> [u8; packet::HEADER] {
    let mut header = [0; packet::HEADER];
    header[..4].copy_from_slice(&(data.len() as u32).to_le_bytes());
    header[4..8].copy_from_slice(&kind.to_le_bytes());
    header[8..10].copy_from_slice(&(width as u16).to_le_bytes());
    header[10..].copy_from_slice(&(height as u16).to_le_bytes());
    header
}

fn invalid(reason: &str) -> io::Error {
    println!("間違った指示: {reason}");
    io::ErrorKind::InvalidData.into()
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const MODE: Mode = Mode {
        width: 1920,
        height: 1080,
        fps: 60,
    };

    /// 本体側と、相手側。
    fn connect(client: fn(UnixStream) -> io::Result<Client>) -> (Client, UnixStream) {
        let (near, far) = UnixStream::pair().unwrap();
        (client(near).unwrap(), far)
    }

    fn update(client: &mut Client) -> io::Result<()> {
        client.update(Status::default())
    }

    fn request(far: &mut UnixStream, commands: &[(u8, u16)]) {
        let encode = |&(name, value): &(u8, u16)| command::encode(name, value);
        let data: Vec<u8> = commands.iter().flat_map(encode).collect();
        far.write_all(&data).unwrap();
    }

    fn receive(far: &mut UnixStream) -> (u32, (u16, u16), Vec<u8>) {
        let mut header = [0; packet::HEADER];
        far.read_exact(&mut header).unwrap();
        let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
        let mut data = vec![0; word(0) as usize];
        far.read_exact(&mut data).unwrap();
        (word(4), (word(8) as u16, (word(8) >> 16) as u16), data)
    }

    #[test]
    fn keeps_the_limit_of_frames() {
        for (fps, limit, expected) in [
            (60, 0, 600),
            (60, 30, 300),
            (60, 50, 500),
            (60, 1, 10),
            (60, 60, 600),
            (60, 120, 600),
            (59, 30, 300),
            (144, 60, 600),
        ] {
            let (mut client, mut far) = connect(Client::stream);
            request(
                &mut far,
                &[(command::CODEC, codec::H264), (command::FPS, limit)],
            );
            update(&mut client).unwrap();
            let (_, stream) = client.as_video().unwrap();
            let start = Instant::now();
            let mut used = 0;
            for number in 0..10 * fps {
                // 1msずつ揺れる10秒分のフレーム
                let shift = Duration::from_millis([0, 1, 2][number as usize % 3]);
                let frame = start + SECOND * number / fps + shift;
                if stream.wants(frame, fps) {
                    stream.take(frame);
                    assert!(!stream.wants(frame, fps));
                    used += 1;
                }
            }
            assert!(expected - used <= 2, "{fps} {limit}: {used}");
        }
    }

    #[test]
    fn answers_each_request_once() {
        let (mut client, mut far) = connect(Client::stream);
        let settings = [(command::CODEC, codec::H265), (command::BITRATE, 5000)];
        request(&mut far, &settings);
        update(&mut client).unwrap();
        assert_eq!(client.format(), Some(Format::Video(Codec::H265)));
        let frame = Instant::now();
        assert!(!client.wants(frame, 60));

        request(&mut far, &[(command::NEXT, 0), (command::NEXT, 0)]);
        update(&mut client).unwrap();
        assert!(client.wants(frame, 60));
        client.send(frame, MODE, true, b"frame");
        assert_eq!(
            receive(&mut far),
            (packet::KEY, (1920, 1080), b"frame".into())
        );
        assert!(!client.wants(frame, 60));
        let frame = frame + Duration::from_millis(17);
        assert!(client.wants(frame, 60));
        client.send(frame, MODE, false, b"");
        assert_eq!(receive(&mut far).0, packet::DELTA);
        assert!(!client.wants(frame + Duration::from_millis(17), 60));

        // 頼み直してくるのを遅らせるために、すぐには断らない
        request(&mut far, &[(command::NEXT, 0)]);
        update(&mut client).unwrap();
        client.refuse(Some(&Trouble::NoSignal));
        assert!(client.is_waiting());
        thread::sleep(PATIENCE);
        client.refuse(None);
        assert!(client.is_waiting());
        client.refuse(Some(&Trouble::NoSignal));
        assert_eq!(receive(&mut far), (packet::NO_SIGNAL, (0, 0), vec![]));
        assert!(!client.is_waiting());
    }

    #[test]
    fn tells_the_status_without_a_codec() {
        let (mut client, mut far) = connect(Client::stream);
        request(&mut far, &[(command::STATUS, 0)]);
        let status = Status {
            viewers: 1,
            ..Status::default()
        };
        client.update(status).unwrap();
        assert_eq!(receive(&mut far).2, status.encode());
        assert_eq!(client.status(), None);
        assert!(!client.is_waiting());
    }

    #[test]
    fn drops_clients_that_talk_nonsense() {
        for commands in [
            &[(command::NEXT, 0)][..],
            &[(command::CODEC, 3)],
            &[(command::CODEC, 0), (command::CODEC, 1)],
            &[(command::BITRATE, 0)],
            &[(command::QUALITY, 101)],
            &[(command::RATE_CONTROL, 2)],
            &[(9, 0)],
        ] {
            let (mut client, mut far) = connect(Client::stream);
            request(&mut far, commands);
            assert!(update(&mut client).is_err(), "{commands:?}");
        }
        let (mut client, mut far) = connect(Client::stream);
        far.write_all(&[command::KEY, 0, 0]).unwrap();
        assert!(update(&mut client).is_err());
        let (mut client, far) = connect(Client::stream);
        drop(far);
        assert!(update(&mut client).is_err());
    }

    #[test]
    fn does_not_wait_for_a_client_that_does_not_read() {
        let (mut client, mut far) = connect(Client::stream);
        request(
            &mut far,
            &[(command::CODEC, codec::JPEG), (command::NEXT, 0)],
        );
        update(&mut client).unwrap();
        // ソケットに入りきらない大きさ
        let picture: Vec<u8> = (0..4_000_000_u32).map(|n| (n % 251) as u8).collect();
        client.send(Instant::now(), MODE, true, &picture);
        assert_eq!(client.events(), PollFlags::OUT);
        // 受け取り終える前に次を頼まれても、まだ始めない
        request(&mut far, &[(command::NEXT, 0)]);
        update(&mut client).unwrap();
        assert!(!client.is_waiting());

        let reader = thread::spawn(move || (receive(&mut far), far));
        while !client.is_waiting() {
            update(&mut client).unwrap();
        }
        assert!(reader.join().unwrap().0.2 == picture);
    }

    #[test]
    fn takes_one_snapshot_of_what_comes_after_the_request() {
        let (mut client, mut far) = connect(Client::snapshot);
        far.write_all(br#"{"version":1,"cmd":"capture_"#).unwrap();
        update(&mut client).unwrap();
        assert_eq!(client.format(), None);
        far.write_all(b"fresh\",\"quality\":70}\n").unwrap();
        update(&mut client).unwrap();
        assert_eq!(client.format(), Some(Format::Jpeg(70)));
        assert!(!client.wants(client.since + Duration::from_millis(10), 60));
        let frame = client.since + Duration::from_millis(17);
        assert!(client.wants(frame, 60));
        client.send(frame, MODE, true, b"jpeg");
        let mut answer = String::new();
        far.read_to_string(&mut answer).unwrap();
        let (header, data) = answer.split_once('\n').unwrap();
        assert!(
            header.contains(r#""ok":true"#) && data == "jpeg",
            "{answer}"
        );
        assert!(update(&mut client).is_err());
    }

    #[test]
    fn tells_why_there_is_no_snapshot() {
        let (mut client, mut far) = connect(Client::snapshot);
        far.write_all(b"{\"version\":1,\"cmd\":\"capture_fresh\",\"timeout_ms\":50}\n")
            .unwrap();
        update(&mut client).unwrap();
        // 起きるのを待った時間は数えない
        for trouble in [Trouble::NoSignal, Trouble::Waking, Trouble::NoSignal] {
            client.refuse(Some(&trouble));
            assert!(client.is_waiting());
            thread::sleep(Duration::from_millis(30));
        }
        thread::sleep(Duration::from_millis(20));
        client.refuse(Some(&Trouble::NoSignal));
        let mut answer = String::new();
        far.read_to_string(&mut answer).unwrap();
        assert!(
            answer.contains("no signal") && answer.contains("-13"),
            "{answer}"
        );
    }
}
