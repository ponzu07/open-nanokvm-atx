//! ブラウザーが持つディスクイメージを、PCのドライブにする。
//!
//! イメージは本体に置かない。PCが読むたびに、その部分だけをブラウザーに頼む。

use std::{collections::VecDeque, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use axum::{
    body::Bytes,
    extract::ws::{Message, WebSocket},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{Mutex, OwnedMutexGuard, mpsc},
    time::{interval, timeout},
};

/// カーネルが一度に頼む量は、これよりずっと小さい。
pub const MAX_READ: usize = 4 << 20;

pub struct Media {
    path: PathBuf,
    turn: Arc<Mutex<()>>,
}

/// カーネルからの、イメージの一部を読む依頼。
struct Read {
    cookie: [u8; 8],
    /// 位置(u64)と長さ(u32)。ビッグエンディアン。
    place: [u8; 12],
    length: usize,
}

impl Media {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            turn: Arc::default(),
        }
    }

    /// ドライブは1つだけなので、ほかの人が使っていればNoneを返す。
    pub fn reserve(&self) -> Option<OwnedMutexGuard<()>> {
        self.turn.clone().try_lock_owned().ok()
    }

    /// どちらかが切断するまで、読む依頼をブラウザーに渡し、返ってきた中身をカーネルに渡す。
    pub async fn serve(&self, mut browser: WebSocket, valid: impl Fn() -> bool) -> Result<()> {
        // ブラウザーは最初に、種類(1ならCD-ROM、0ならディスク)と大きさ(u64)を送る
        let image = match timeout(Duration::from_secs(5), browser.recv()).await? {
            Some(Ok(Message::Binary(image))) if image.len() == 9 => image,
            _ => bail!("イメージの大きさが届かない"),
        };
        let mut kernel = UnixStream::connect(&self.path).await?;
        kernel.write_all(&image).await?;
        let (mut requests, mut replies) = kernel.split();

        let (sender, mut reads) = mpsc::channel(1);
        let receive = async {
            loop {
                sender.send(Read::receive(&mut requests).await?).await?;
            }
        };
        let relay = async {
            let mut waiting = VecDeque::new();
            let mut tick = interval(Duration::from_secs(10));
            let mut silence = 0;
            loop {
                tokio::select! {
                    Some(read) = reads.recv() => {
                        browser.send(Message::Binary(Bytes::copy_from_slice(&read.place))).await?;
                        waiting.push_back(read);
                    }
                    message = browser.recv() => {
                        silence = 0;
                        let Some(message) = message.transpose()? else {
                            return Ok(());
                        };
                        if let Message::Binary(data) = message {
                            // ブラウザーは頼まれた順に返す
                            let read = waiting.pop_front().context("頼んでいない中身が届いた")?;
                            ensure!(data.len() == read.length, "中身の長さが違う");
                            replies.write_all(&read.reply()).await?;
                            replies.write_all(&data).await?;
                        }
                    }
                    _ = tick.tick() => {
                        ensure!(valid() && silence < 3, "ブラウザーとの接続が切れた");
                        silence += 1;
                        browser.send(Message::Ping(Bytes::new())).await?;
                    }
                }
            }
        };
        tokio::select! {
            result = receive => result,
            result = relay => result,
        }
    }
}

/// Linuxのinclude/uapi/linux/nbd.hにある、NBDの転送の形式。どれもビッグエンディアン。
impl Read {
    async fn receive(kernel: &mut (impl AsyncRead + Unpin)) -> Result<Self> {
        ensure!(kernel.read_u32().await? == 0x2560_9513, "依頼の形が違う");
        ensure!(
            kernel.read_u32().await? == 0,
            "読み取りではない依頼が届いた"
        );
        let mut read = Self {
            cookie: [0; 8],
            place: [0; 12],
            length: 0,
        };
        kernel.read_exact(&mut read.cookie).await?;
        kernel.read_exact(&mut read.place).await?;
        let [.., a, b, c, d] = read.place;
        read.length = u32::from_be_bytes([a, b, c, d]) as usize;
        ensure!(read.length <= MAX_READ, "一度に読む量が多すぎる");
        Ok(read)
    }

    /// 中身の前に付ける部分。
    fn reply(&self) -> [u8; 16] {
        let mut reply = [0; 16];
        reply[..4].copy_from_slice(&0x6744_6698_u32.to_be_bytes());
        reply[8..].copy_from_slice(&self.cookie);
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn speaks_the_kernel_format() {
        let mut request = vec![0x25, 0x60, 0x95, 0x13, 0, 0, 0, 0];
        request.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        request.extend([0, 0, 0, 1, 0, 0, 2, 0, 0, 2, 0, 0]);
        let read = Read::receive(&mut &request[..]).await.unwrap();
        assert_eq!(read.place, request[16..]);
        assert_eq!(read.length, 128 << 10);
        let reply = [0x67, 0x44, 0x66, 0x98, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(read.reply(), reply);

        request[7] = 1; // 書き込み
        assert!(Read::receive(&mut &request[..]).await.is_err());
        request[7] = 0;
        request[24] = 1; // 長すぎる
        assert!(Read::receive(&mut &request[..]).await.is_err());
    }
}
