//! 映像プログラムから受け取ったものを、見ている全員に配る。

use std::{
    io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use axum::body::Bytes;
use common::{REQUEST_KEY, packet};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{Notify, broadcast},
    time::{interval, sleep, timeout},
};

/// これ以上遅れた相手には、途中を飛ばして次のキーフレームから送る。
const MAX_DELAY: usize = 32;
const MAX_PACKET: usize = 8 << 20;

/// ビットレート(kbit/s)。遅れる相手がいれば下げ、いなければ少しずつ上げる。
const MIN_RATE: u32 = 500;
const START_RATE: u32 = 8_000;
const MAX_RATE: u32 = 20_000;

pub struct Video {
    packets: broadcast::Sender<Bytes>,
    key: Notify,
    delayed: AtomicBool,
}

impl Video {
    pub fn new() -> Self {
        Self {
            packets: broadcast::channel(MAX_DELAY).0,
            key: Notify::new(),
            delayed: AtomicBool::new(false),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Bytes> {
        self.key.notify_one();
        self.packets.subscribe()
    }

    /// 見る側が遅れて、途中を飛ばした。
    pub fn fell_behind(&self) {
        self.delayed.store(true, Ordering::Relaxed);
        self.key.notify_one();
    }

    /// 見る人がいる間だけ映像プログラムにつなぐ。つなぐと取り込みが始まる。
    pub async fn run(&self, path: &Path) -> ! {
        loop {
            if self.packets.receiver_count() == 0 {
                sleep(Duration::from_millis(100)).await;
                continue;
            }
            if let Err(error) = self.relay(path).await {
                println!("server: 映像: {error}");
                let mut status = vec![packet::STATUS];
                status.extend(b"video program is not responding");
                let _ = self.packets.send(status.into());
                sleep(Duration::from_secs(1)).await;
            }
        }
    }

    async fn relay(&self, path: &Path) -> io::Result<()> {
        let (mut input, mut output) = UnixStream::connect(path).await?.into_split();
        let receive = async {
            while self.packets.receiver_count() > 0 {
                timeout(Duration::from_secs(5), forward(&mut input, &self.packets)).await??;
            }
            Ok(())
        };
        let control = async {
            let mut rate = START_RATE;
            output.write_u32_le(rate).await?;
            let mut tick = interval(Duration::from_secs(1));
            tick.tick().await;
            loop {
                tokio::select! {
                    () = self.key.notified() => {
                        if self.delayed.swap(false, Ordering::Relaxed) {
                            rate = (rate / 2).max(MIN_RATE);
                            output.write_u32_le(rate).await?;
                        }
                        output.write_u32_le(REQUEST_KEY).await?;
                    }
                    _ = tick.tick() => {
                        rate = (rate + rate / 32).min(MAX_RATE);
                        output.write_u32_le(rate).await?;
                    }
                }
            }
        };
        tokio::select! {
            result = receive => result,
            result = control => result,
        }
    }
}

/// 1件を受け取って、全員に配る。先頭のu32(リトルエンディアン)が続きの長さを表す。
pub async fn forward(
    input: &mut (impl AsyncRead + Unpin),
    packets: &broadcast::Sender<Bytes>,
) -> io::Result<()> {
    let length = input.read_u32_le().await? as usize;
    if !(1..=MAX_PACKET).contains(&length) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut packet = vec![0; length];
    input.read_exact(&mut packet).await?;
    let _ = packets.send(packet.into());
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::net::UnixListener;

    use super::*;

    #[tokio::test]
    async fn relays_while_someone_watches() {
        let path = std::env::temp_dir().join(format!("video-test-{}", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let video = Video::new();
        let mut viewer = video.subscribe();
        let program = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            assert_eq!(socket.read_u32_le().await.unwrap(), START_RATE);
            assert_eq!(socket.read_u32_le().await.unwrap(), REQUEST_KEY);
            socket
                .write_all(&[2, 0, 0, 0, packet::KEY, 9])
                .await
                .unwrap();
            assert_eq!(viewer.recv().await.unwrap(), [packet::KEY, 9][..]);

            video.fell_behind();
            assert_eq!(socket.read_u32_le().await.unwrap(), START_RATE / 2);
            assert_eq!(socket.read_u32_le().await.unwrap(), REQUEST_KEY);

            drop(viewer);
            socket
                .write_all(&[2, 0, 0, 0, packet::DELTA, 9])
                .await
                .unwrap();
            assert!(socket.read_u32_le().await.is_err());
        };
        tokio::select! {
            () = program => {}
            _ = video.run(&path) => {}
        }
        std::fs::remove_file(path).unwrap();
    }
}
