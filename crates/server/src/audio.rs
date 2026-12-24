//! 音声プログラムから受け取ったものを、聞いている全員に配る。

use std::{io, path::Path, time::Duration};

use axum::body::Bytes;
use tokio::{
    net::UnixStream,
    sync::broadcast::{self, Receiver, Sender},
    time::sleep,
};

use crate::video::forward;

/// 1件は21ミリ秒。これ以上遅れた相手には、途中を飛ばす。
const MAX_DELAY: usize = 16;

pub struct Audio(Sender<Bytes>);

impl Audio {
    pub fn new() -> Self {
        Self(broadcast::channel(MAX_DELAY).0)
    }

    pub fn subscribe(&self) -> Receiver<Bytes> {
        self.0.subscribe()
    }

    /// 聞く人がいる間だけ音声プログラムにつなぐ。つなぐと取り込みが始まる。
    pub async fn run(&self, path: &Path) -> ! {
        loop {
            sleep(Duration::from_millis(100)).await;
            if self.0.receiver_count() > 0
                && let Err(error) = self.relay(path).await
            {
                println!("server: 音声: {error}");
                sleep(Duration::from_secs(1)).await;
            }
        }
    }

    async fn relay(&self, path: &Path) -> io::Result<()> {
        let mut input = UnixStream::connect(path).await?;
        let receive = async {
            loop {
                forward(&mut input, &self.0).await?;
            }
        };
        // 無音の間は何も届かないので、聞く人がいなくなったかは別に調べる
        let unused = async {
            while self.0.receiver_count() > 0 {
                sleep(Duration::from_secs(1)).await;
            }
            Ok(())
        };
        tokio::select! {
            result = receive => result,
            result = unused => result,
        }
    }
}
