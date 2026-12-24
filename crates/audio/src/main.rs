//! HDMIの音声を取り込み、圧縮せずにサーバーへ送る。
//!
//! 1件は、続きの長さ(u32)、サンプリング周波数(u32)、左右の16bitのサンプルの順に並ぶ。
//! どれもリトルエンディアン。サーバーは長さより後ろをそのままブラウザーへ渡す。

mod capture;

use std::{
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::net::{UnixListener, UnixStream},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use capture::{Capture, PERIOD};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// 1件の先頭に付ける、長さとサンプリング周波数。
const HEADER: usize = 8;

fn main() -> Result<()> {
    // 待ち受けのソケットはinitが作り、標準入力で渡す
    let listener = UnixListener::from(io::stdin().as_fd().try_clone_to_owned()?);
    for stream in listener.incoming() {
        serve(stream?)?;
    }
    Ok(())
}

/// サーバーが切断するまで送り続ける。無音の間は何も送らない。
fn serve(mut server: UnixStream) -> Result<()> {
    let mut capture = Capture::open()?;
    let mut clock = Clock::default();
    let mut packet = vec![0; HEADER + PERIOD * 4];
    let length = (packet.len() - 4) as u32;
    packet[..4].copy_from_slice(&length.to_le_bytes());
    while is_connected(&server)? {
        // 送り手が音声を止めている間は、クロックも来ない
        if !capture.read(&mut packet[HEADER..], Duration::from_secs(1))? {
            clock.stop();
            continue;
        }
        let rate = clock.tick(Instant::now());
        if packet[HEADER..].iter().any(|&byte| byte != 0) {
            packet[4..HEADER].copy_from_slice(&rate.to_le_bytes());
            if server.write_all(&packet).is_err() {
                break;
            }
        }
    }
    Ok(())
}

fn is_connected(server: &UnixStream) -> io::Result<bool> {
    let mut server = [PollFd::new(server, PollFlags::empty())];
    poll(&mut server, Some(&Timespec::default()))?;
    Ok(server[0].revents().is_empty())
}

/// 音声は送り手のクロックで届く。その速さから、サンプリング周波数を求める。
struct Clock {
    rate: u32,
    start: Option<Instant>,
    periods: u32,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            rate: 48_000,
            start: None,
            periods: 0,
        }
    }
}

impl Clock {
    /// PERIODフレーム届くたびに呼ぶ。測り終えるまでは、前の値を返す。
    fn tick(&mut self, now: Instant) -> u32 {
        let start = *self.start.get_or_insert(now);
        if self.periods == 8 {
            let measured = f64::from(8 * PERIOD as u32) / (now - start).as_secs_f64();
            if let Some(rate) = [32_000, 44_100, 48_000]
                .into_iter()
                .find(|&rate| (measured / f64::from(rate) - 1.0).abs() < 0.03)
            {
                self.rate = rate;
            }
            self.start = Some(now);
            self.periods = 0;
        }
        self.periods += 1;
        self.rate
    }

    fn stop(&mut self) {
        self.start = None;
        self.periods = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_the_rate() {
        let mut clock = Clock::default();
        let mut now = Instant::now();
        for rate in [44_100, 32_000, 48_000] {
            for _ in 0..20 {
                clock.tick(now);
                now += Duration::from_secs_f64(PERIOD as f64 / f64::from(rate) * 1.001);
            }
            assert_eq!(clock.tick(now), rate);
            clock.stop();
            assert_eq!(clock.tick(now), rate);
            clock.stop();
        }
    }
}
