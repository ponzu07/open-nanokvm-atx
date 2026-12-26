//! HDMIの音声を取り込み、20msずつOpusに圧縮する。

#![deny(unsafe_code)]

use std::{
    io,
    time::{Duration, Instant},
};

use crate::{Trouble, capture::Capture, opus::Encoder};

/// 送れる、ただ1つのサンプリング周波数。公式と同じく、ほかの周波数からは変換しない。
const RATE: f64 = 48_000.0;
/// サンプリング周波数を1回測る長さ。
const WINDOW: Duration = Duration::from_millis(200);
/// 1つのパケットに入れる、20ms分のフレーム(左右1組のサンプル)の数。
const PACKET: usize = 960;
/// これより長く音声が届かなければ、無音を送る。
const PAUSE: Duration = Duration::from_millis(30);
/// これより多く溜まったら、新しい方だけを残す。
/// サーバーは20msごとに1つしか受け取らないので、呼ばれるのが遅れて溜まった分は、自然には減らない。
const MOST: usize = 5 * PACKET;
const KEPT: usize = 2 * PACKET;

pub struct Sound {
    capture: Option<Capture>,
    encoder: Option<Encoder>,
    queue: Queue,
    packet: Vec<u8>,
    trouble: Trouble,
}

impl Sound {
    pub const fn new() -> Self {
        Self {
            capture: None,
            encoder: None,
            queue: Queue::new(),
            packet: Vec::new(),
            trouble: Trouble::NONE,
        }
    }

    /// 次のパケット。20ms分がまだなければ空、取り込めなければNoneを返す。
    pub fn read(&mut self) -> Option<&[u8]> {
        self.packet.clear();
        if let Err(error) = self.next() {
            self.capture = None;
            self.trouble.report(format!("HDMIの音声: {error}"));
            return None;
        }
        Some(&self.packet)
    }

    fn next(&mut self) -> io::Result<()> {
        let capture = match &mut self.capture {
            Some(capture) => capture,
            closed => closed.insert(Capture::open()?),
        };
        let now = Instant::now();
        match capture.read()? {
            Some(frames) => self.queue.add(&frames, now),
            None => self.queue.restart(),
        }
        if let Some(frames) = self.queue.take(now) {
            let encoder = match &mut self.encoder {
                Some(encoder) => encoder,
                missing => missing.insert(Encoder::new()?),
            };
            encoder.encode(&frames, &mut self.packet)?;
        }
        match self.queue.rate {
            Some(rate) if !is_same(rate, RATE) => {
                let rate = rate / 1000.0;
                self.trouble
                    .report(format!("HDMIの音声は{rate:.0}kHz。送れるのは48kHzだけ"));
            }
            _ => self.trouble = Trouble::NONE,
        }
        Ok(())
    }
}

/// 取り込んで、まだ送っていない音声。
struct Queue {
    frames: Vec<[i16; 2]>,
    /// サンプリング周波数。分かるまでは送らない。
    rate: Option<f64>,
    /// 測り始めた時刻と、それから届いたフレームの数。
    window: Option<(Instant, usize)>,
    /// 前に測った周波数。
    measured: Option<f64>,
    /// 送れる音声が最後に届いた時刻。
    heard: Option<Instant>,
}

impl Queue {
    const fn new() -> Self {
        Self {
            frames: Vec::new(),
            rate: None,
            window: None,
            measured: None,
            heard: None,
        }
    }

    /// 取り込みが途切れた。
    fn restart(&mut self) {
        self.frames.clear();
        self.window = None;
    }

    /// 前に呼んでから`now`までに届いた分を足す。音声は送り手のクロックで届くので、周波数はその速さで分かる。
    fn add(&mut self, frames: &[[i16; 2]], now: Instant) {
        self.window = match self.window {
            // 送り手が音声を止めている間は、クロックも来ない。また鳴り出したら、前と同じ周波数とみなす
            _ if frames.is_empty() => None,
            None => Some((now, 0)),
            Some((start, count)) => Some((start, count + frames.len())),
        };
        if let Some((start, count)) = self.window
            && now - start >= WINDOW
        {
            let rate = count as f64 / (now - start).as_secs_f64();
            let agrees = |other: Option<f64>| other.is_some_and(|other| is_same(rate, other));
            // 本体が忙しいと、時刻を見てから読むまでに間が空き、測り損なう。2回続けて同じなら信じる
            if agrees(self.measured) && !agrees(self.rate) {
                self.rate = Some(rate);
            }
            self.measured = Some(rate);
            self.window = Some((now, 0));
        }
        if !self.rate.is_some_and(|rate| is_same(rate, RATE)) {
            self.frames.clear();
        } else if !frames.is_empty() {
            self.frames.extend(frames);
            self.heard = Some(now);
        }
    }

    /// 1つのパケットの分を取り出す。
    fn take(&mut self, now: Instant) -> Option<Vec<[i16; 2]>> {
        if self.frames.len() > MOST {
            self.frames.drain(..self.frames.len() - KEPT);
        }
        // 一度鳴ったら、パケットを途切れさせない。途切れた後のパケットを、ブラウザーは遅れて届いたとみなし、
        // その分だけ(1秒の途切れなら1秒)、しばらく音を遅らせる
        let silent = self.heard.is_some_and(|heard| now - heard > PAUSE);
        if silent && self.frames.len() < PACKET {
            self.frames.resize(PACKET, [0, 0]);
        }
        (self.frames.len() >= PACKET).then(|| self.frames.drain(..PACKET).collect())
    }
}

/// 44.1kHzと48kHzは8%違うので、その半分までのずれなら同じとみなす。
fn is_same(a: f64, b: f64) -> bool {
    (a / b - 1.0).abs() < 0.04
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 送り手と、20msごとに呼ぶサーバーの代わり。
    struct Board {
        queue: Queue,
        now: Instant,
        /// 届いたフレームの数。端数は、次に届く分に回る。
        sent: f64,
        read: i64,
        /// 最後に取り出したフレームの番号。
        last: Option<i64>,
        /// 番号が飛んだ回数。
        breaks: usize,
    }

    impl Board {
        fn new() -> Self {
            Self {
                queue: Queue::new(),
                now: Instant::now(),
                sent: 0.0,
                read: 0,
                last: None,
                breaks: 0,
            }
        }

        /// `milliseconds`ごとに`calls`回呼び、取り出せたパケットのうち、音声と無音の数を返す。
        /// 番号は、左右の16ビットずつに分けて入れる。
        fn run(
            &mut self,
            calls: usize,
            milliseconds: impl Fn(usize) -> f64,
            rate: f64,
        ) -> [usize; 2] {
            let mut packets = [0; 2];
            for call in 0..calls {
                let time = milliseconds(call) / 1000.0;
                self.now += Duration::from_secs_f64(time);
                self.sent += time * rate;
                // ドライバーは、8フレームずつ受け取る
                let end = self.sent as i64 / 8 * 8;
                let frames: Vec<_> = (self.read..end)
                    .map(|number| [(number >> 16) as i16, number as i16])
                    .collect();
                self.read = end;
                self.queue.add(&frames, self.now);
                let Some(mut frames) = self.queue.take(self.now) else {
                    continue;
                };
                assert_eq!(frames.len(), PACKET);
                frames.retain(|frame| *frame != [0, 0]);
                packets[usize::from(frames.is_empty())] += 1;
                for [high, low] in frames {
                    let number = i64::from(high) << 16 | i64::from(low as u16);
                    self.breaks += usize::from(self.last.is_some_and(|last| last + 1 != number));
                    self.last = Some(number);
                }
            }
            packets
        }
    }

    #[test]
    fn sends_every_frame_once() {
        // PCのクロックは少し違い、呼ばれる間隔も揺れる
        for rate in [47_990.0, 48_000.0, 48_010.0] {
            for shake in [0.0, 5.0, 15.0] {
                let mut board = Board::new();
                let pace = |call: usize| 20.0 + shake * [0.0, 1.0, -1.0][call % 3];
                let [packets, silent] = board.run(3000, pace, rate);
                // 最初の0.4秒は、周波数を測っている
                assert!(
                    (2975..=2981).contains(&packets) && silent == 0,
                    "{rate} {shake}: {packets} {silent}"
                );
                assert_eq!(board.breaks, 0, "{rate} {shake}");
            }
        }
    }

    #[test]
    fn skips_what_came_too_late() {
        let mut board = Board::new();
        board.run(50, |_| 20.0, RATE);
        // 100ms遅れるのを3回繰り返す
        for _ in 0..3 {
            board.run(1, |_| 120.0, RATE);
            board.run(50, |_| 20.0, RATE);
            assert!(
                board.queue.frames.len() <= MOST,
                "{}",
                board.queue.frames.len()
            );
        }
        assert_eq!(board.breaks, 3);
        // サーバーのクロックが1%遅くても、遅れは溜まらない
        board.breaks = 0;
        let packets = board.run(1000, |_| 20.2, RATE);
        assert_eq!(packets, [1000, 0]);
        assert!(board.breaks <= 4, "{}", board.breaks);
    }

    #[test]
    fn sends_only_48_khz() {
        for rate in [32_000.0, 44_100.0, 88_200.0, 96_000.0, 192_000.0] {
            let mut board = Board::new();
            assert_eq!(board.run(100, |_| 20.0, rate), [0, 0], "{rate}");
            // 変わったことは、0.6秒までに分かる
            board.run(32, |_| 20.0, RATE);
            assert_eq!(board.run(100, |_| 20.0, RATE), [100, 0], "{rate}");
            board.run(32, |_| 20.0, rate);
            assert_eq!(board.run(100, |_| 20.0, rate), [0, 100], "{rate}");
        }
    }

    #[test]
    fn goes_on_when_the_rate_is_measured_wrong() {
        let mut board = Board::new();
        board.run(50, |_| 20.0, RATE);
        for calls in 0..30 {
            // 40ms分が早く届き、その分だけ後が減ったように見える
            let mut packets = board.run(1, |_| 20.0, 3.0 * RATE);
            for (rate, calls) in [(RATE / 2.0, 4), (RATE, calls)] {
                let more = board.run(calls, |_| 20.0, rate);
                packets = [packets[0] + more[0], packets[1] + more[1]];
            }
            assert_eq!(packets, [5 + calls, 0], "{calls}");
        }
        assert_eq!(board.breaks, 0);
    }

    #[test]
    fn fills_pauses_with_silence() {
        let mut board = Board::new();
        board.run(50, |_| 20.0, RATE);
        for milliseconds in [40.0, 200.0, 5000.0] {
            // 音声の終わりの半端は、無音を足して送る
            let [end, silent] = board.run((milliseconds / 20.0) as usize, |_| 20.0, 0.0);
            assert!(end <= 1, "{end}");
            assert!(
                end + silent + 1 >= (milliseconds / 20.0) as usize,
                "{silent}"
            );
            // 鳴り出したら、周波数を測り直さずに、すぐに送る
            let [packets, silent] = board.run(5, |_| 20.0, RATE);
            assert!(packets >= 4 && silent == 0, "{packets} {silent}");
        }
        assert_eq!(board.breaks, 0);
        board.queue.restart();
        let [packets, silent] = board.run(5, |_| 20.0, RATE);
        assert!(packets >= 4 && silent == 0, "{packets} {silent}");
    }
}
