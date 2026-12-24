//! 映像プログラムから受け取ったものを、見ている全員に配る。

use std::{
    io,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::body::Bytes;
use common::{command, packet};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{
        Notify,
        broadcast::{self, Receiver, Sender},
    },
    time::{Instant, interval, sleep, sleep_until, timeout},
};

/// 全員が受け取ってから次を配るので、溜まるのは失敗を伝えるときだけ。
const QUEUE: usize = 4;
/// これより長く受け取らない人がいたら、残りの人だけで続ける。
const PATIENCE: Duration = Duration::from_secs(2);
/// 置いていかれた人が戻るまでの間。置いていかれるたびに2倍にする。
const MIN_ABSENCE: Duration = Duration::from_secs(5);
const MAX_ABSENCE: Duration = Duration::from_secs(60);
const MAX_PACKET: u32 = 8 << 20;

/// ビットレート(kbit/s)。送信が詰まれば下げ、使い切っていれば少しずつ上げる。
const MIN_RATE: u32 = 500;
const START_RATE: u32 = 8_000;
const MAX_RATE: u32 = 20_000;
/// ビットレートを見直す間隔(ミリ秒)。
const TICK: u32 = 250;

pub struct Video {
    /// 今見ている人の全員。誰かを置いていくときは、新しいものに替える。
    viewers: Mutex<Sender<Bytes>>,
    key: Notify,
    /// 誰かが1件を送り終えて、次を受け取った。
    taken: Notify,
    /// この時刻まで、次を頼まない。
    rest: Mutex<Instant>,
    /// 目標のビットレート(kbit/s)。
    rate: AtomicU32,
}

impl Video {
    pub fn new() -> Self {
        Self {
            viewers: Mutex::new(broadcast::channel(QUEUE).0),
            key: Notify::new(),
            taken: Notify::new(),
            rest: Mutex::new(Instant::now()),
            rate: AtomicU32::new(START_RATE),
        }
    }

    pub fn watch(&self) -> Viewer<'_> {
        Viewer {
            video: self,
            packets: self.join(),
            decodable: false,
            back: None,
            absence: MIN_ABSENCE,
        }
    }

    fn join(&self) -> Receiver<Bytes> {
        let packets = self.viewers().subscribe();
        self.request_key();
        packets
    }

    pub fn request_key(&self) {
        self.key.notify_one();
    }

    /// 見る人の復号が追いつくように、次のフレームを頼むのを待つ。
    pub fn pause(&self, time: Duration) {
        *self.rest.lock().unwrap() = Instant::now() + time;
    }

    fn viewers(&self) -> Sender<Bytes> {
        self.viewers.lock().unwrap().clone()
    }

    /// 見る人がいる間だけ映像プログラムにつなぐ。つなぐと取り込みが始まる。
    pub async fn run(&self, path: &Path) -> ! {
        loop {
            let viewers = self.viewers();
            if viewers.receiver_count() == 0 {
                self.rate.store(START_RATE, Relaxed);
                sleep(Duration::from_millis(100)).await;
            } else if let Err(error) = self.relay(path, &viewers).await {
                println!("server: 映像: {error}");
                let _ = viewers.send(status("video program is not responding"));
                sleep(Duration::from_secs(1)).await;
            }
        }
    }

    async fn relay(&self, path: &Path, viewers: &Sender<Bytes>) -> io::Result<()> {
        let (mut input, mut output) = UnixStream::connect(path).await?.into_split();
        let next = Notify::new();
        // 前に見直してから届いたバイト数と、全員が受け取るのを待ったミリ秒数
        let (received, waited) = (AtomicU32::new(0), AtomicU32::new(0));
        let receive = async {
            while viewers.receiver_count() > 0 {
                let packet = forward(&mut input, viewers);
                let packet = timeout(Duration::from_secs(5), packet).await??;
                received.fetch_add(packet.len() as u32, Relaxed);

                // 全員が受け取ってから次を頼むので、回線が遅くても古い映像が溜まらない
                let start = Instant::now();
                while !viewers.is_empty() {
                    if start.elapsed() > PATIENCE && viewers.receiver_count() > 1 {
                        *self.viewers.lock().unwrap() = broadcast::channel(QUEUE).0;
                        return Ok::<_, io::Error>(());
                    }
                    // 見るのをやめた人がいても知らせは来ないので、ときどき確かめ直す
                    let _ = timeout(Duration::from_millis(50), self.taken.notified()).await;
                }
                waited.fetch_add(start.elapsed().as_millis() as u32, Relaxed);
                if packet[0] != packet::STATUS {
                    // 待っている間に、短くなることも延びることもある
                    while Instant::now() < *self.rest.lock().unwrap() {
                        sleep(Duration::from_millis(10)).await;
                    }
                    next.notify_one();
                }
            }
            Ok(())
        };
        let control = async {
            output.write_u32_le(self.rate.load(Relaxed)).await?;
            let mut tick = interval(Duration::from_millis(TICK.into()));
            tick.tick().await;
            loop {
                let command = tokio::select! {
                    () = self.key.notified() => {
                        output.write_u32_le(self.rate.load(Relaxed)).await?;
                        command::KEY
                    }
                    () = next.notified() => command::NEXT,
                    _ = tick.tick() => {
                        let rate = self.rate.load(Relaxed);
                        let rate = next_rate(rate, received.swap(0, Relaxed), waited.swap(0, Relaxed));
                        self.rate.store(rate, Relaxed);
                        rate
                    }
                };
                output.write_u32_le(command).await?;
            }
        };
        tokio::select! {
            result = receive => result,
            result = control => result,
        }
    }
}

fn status(text: &str) -> Bytes {
    [&[packet::STATUS], text.as_bytes()].concat().into()
}

/// 見る人1人分の受け取り口。
pub struct Viewer<'a> {
    video: &'a Video,
    packets: Receiver<Bytes>,
    /// キーフレームを受け取り、続きを復号できる。
    decodable: bool,
    /// 遅れて置いていかれた。残った人がいる間は、この時刻まで戻らない。
    back: Option<Instant>,
    /// 次に置いていかれたとき、戻るまでに空ける間。
    absence: Duration,
}

impl Viewer<'_> {
    /// 次に送る1件を待つ。
    pub async fn next(&mut self) -> Bytes {
        loop {
            if self.packets.is_closed() && !self.packets.is_empty() {
                self.packets = broadcast::channel(1).1;
                self.back = Some(Instant::now() + self.absence);
                self.absence = (2 * self.absence).min(MAX_ABSENCE);
                return status("connection is too slow");
            }
            let Ok(packet) = self.packets.recv().await else {
                // 誰かが遅れたので、見始めるところからやり直す
                if let Some(time) = self.back {
                    if self.video.viewers().receiver_count() > 0 {
                        sleep_until(time).await;
                    }
                    // 小さいキーフレームなら、間に合うかもしれない
                    self.video.rate.store(MIN_RATE, Relaxed);
                    self.back = None;
                }
                self.packets = self.video.join();
                self.decodable = false;
                continue;
            };
            self.video.taken.notify_one();
            self.decodable |= packet[0] == packet::KEY;
            if self.decodable || packet[0] != packet::DELTA {
                return packet;
            }
        }
    }
}

/// 直前の`TICK`の間に送ったバイト数と、受け取られるのを待ったミリ秒数から、次のビットレートを決める。
fn next_rate(rate: u32, bytes: u32, waited: u32) -> u32 {
    let next = if waited > TICK / 4 {
        rate - rate / 4
    } else if 8 * bytes / TICK > rate / 2 {
        rate + rate / 8
    } else {
        rate // 画面が止まっている間は、回線の余裕が分からない
    };
    next.clamp(MIN_RATE, MAX_RATE)
}

/// 1件を受け取って全員に配り、それを返す。先頭のu32(リトルエンディアン)が続きの長さを表す。
pub async fn forward(
    input: &mut (impl AsyncRead + Unpin),
    packets: &Sender<Bytes>,
) -> io::Result<Bytes> {
    let length = input.read_u32_le().await?;
    if !(1..=MAX_PACKET).contains(&length) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut packet = vec![0; length as usize];
    input.read_exact(&mut packet).await?;
    let packet = Bytes::from(packet);
    let _ = packets.send(packet.clone());
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tokio::net::UnixListener;

    use super::*;

    /// KEYかNEXTが届くまで読み、直前のビットレートと一緒に返す。
    async fn request(socket: &mut UnixStream) -> (u32, u32) {
        let mut rate = 0;
        loop {
            match socket.read_u32_le().await.unwrap() {
                command @ (command::KEY | command::NEXT) => return (command, rate),
                value => rate = value,
            }
        }
    }

    fn listen(name: &str) -> (PathBuf, UnixListener) {
        let path = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        (path, listener)
    }

    #[tokio::test]
    async fn leaves_a_slow_viewer_behind() {
        let (path, listener) = listen("slow");
        let frame = [2, 0, 0, 0, packet::KEY, 9];
        let video = Video::new();
        let mut slow = video.watch();
        let mut viewer = video.watch();
        let program = async {
            let (mut first, _) = listener.accept().await.unwrap();
            first.write_all(&frame).await.unwrap();
            assert_eq!(viewer.next().await, frame[4..]);
            // 残った人は、すぐに見始め直す
            let again = async {
                let (mut second, _) = listener.accept().await.unwrap();
                assert_eq!(request(&mut second).await.0, command::KEY);
                second.write_all(&frame).await.unwrap();
                second
            };
            let (packet, mut second) = tokio::join!(viewer.next(), again);
            assert_eq!(packet, frame[4..]);
            assert_eq!(request(&mut second).await.0, command::NEXT);

            // 遅い人は、残った人がいる間は戻らない
            assert_eq!(slow.next().await[0], packet::STATUS);
            let early = timeout(Duration::from_millis(300), slow.next()).await;
            assert!(early.is_err(), "came back too early");
            drop(viewer);
            let back = async {
                assert_eq!(request(&mut second).await, (command::KEY, MIN_RATE));
                second.write_all(&frame).await.unwrap();
            };
            let (packet, ()) = tokio::join!(slow.next(), back);
            assert_eq!(packet, frame[4..]);
        };
        tokio::select! {
            () = program => {}
            _ = video.run(&path) => {}
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn asks_for_the_next_frame_after_sending_one() {
        let (path, listener) = listen("pace");
        let video = Video::new();
        let mut viewer = video.watch();
        let program = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            assert_eq!(request(&mut socket).await, (command::KEY, START_RATE));

            let status = [2, 0, 0, 0, packet::STATUS, 9];
            socket.write_all(&status).await.unwrap();
            assert_eq!(viewer.next().await, status[4..]);
            let frame = [2, 0, 0, 0, packet::KEY, 9];
            socket.write_all(&frame).await.unwrap();
            let early = timeout(Duration::from_millis(300), request(&mut socket)).await;
            assert!(early.is_err(), "asked before the frame was taken");
            video.pause(Duration::from_secs(9));
            assert_eq!(viewer.next().await, frame[4..]);
            let early = timeout(Duration::from_millis(300), request(&mut socket)).await;
            assert!(early.is_err(), "asked during a pause");
            video.pause(Duration::ZERO);
            assert_eq!(request(&mut socket).await.0, command::NEXT);

            drop(viewer);
            socket.write_all(&frame).await.unwrap();
            while socket.read_u32_le().await.is_ok() {}
        };
        tokio::select! {
            () = program => {}
            _ = video.run(&path) => {}
        }
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn skips_to_a_key_frame_when_too_late() {
        let video = Video::new();
        let mut viewer = video.watch();
        video.key.notified().await;
        let viewers = video.viewers();
        let send = |kind, number| viewers.send(vec![kind, number].into()).unwrap();
        send(packet::DELTA, 1);
        send(packet::KEY, 2);
        send(packet::DELTA, 3);
        assert_eq!(viewer.next().await, [packet::KEY, 2][..]);
        assert_eq!(viewer.next().await, [packet::DELTA, 3][..]);

        for _ in 0..=QUEUE {
            send(packet::DELTA, 4);
        }
        let program = async {
            video.key.notified().await;
            send(packet::DELTA, 5);
            send(packet::KEY, 6);
        };
        let (packet, ()) = tokio::join!(viewer.next(), program);
        assert_eq!(packet, [packet::KEY, 6][..]);
    }

    #[test]
    fn adjusts_the_rate_to_the_line() {
        let bytes = |kbits: u32| kbits * TICK / 8;
        assert_eq!(next_rate(8000, bytes(1000), 0), 8000);
        assert_eq!(next_rate(8000, bytes(7000), 0), 9000);
        assert_eq!(next_rate(8000, bytes(7000), TICK), 6000);
        assert_eq!(next_rate(MAX_RATE, bytes(MAX_RATE), 0), MAX_RATE);
        assert_eq!(next_rate(MIN_RATE, 0, TICK), MIN_RATE);
    }
}
