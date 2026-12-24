//! Pingの往復から、答えを待たずに送ってよい件数を決める。時刻はすべてミリ秒。
//!
//! TCPは、回線の途中や中継サーバーに溜まるだけ送ってしまう。溜まった分だけ映像が遅れるので、
//! 往復が遅くなったら件数を減らす。

use std::collections::VecDeque;

/// いちばん速いときよりこれ以上遅れたら、件数を減らす。
const MAX_DELAY: u32 = 200;
/// いちばん速い往復を測り直す間隔。
const PERIOD: u32 = 5_000;
const MIN_WINDOW: usize = 4;

pub struct Line {
    /// 答えがまだないPingを送った時刻。
    waiting: VecDeque<u32>,
    /// 答えを待たずに送ってよい件数。
    window: usize,
    /// 件数を減らした時刻。
    reduced: u32,
    /// いちばん速い往復。
    fastest: u32,
    /// 前に測り直してから、いちばん速い往復。
    recent: u32,
    /// 次に測り直す時刻。
    end: u32,
    /// すべて届くまで、次を送らない。
    emptying: bool,
}

impl Line {
    pub fn new() -> Self {
        Self {
            waiting: VecDeque::new(),
            window: 2 * MIN_WINDOW,
            reduced: 0,
            fastest: u32::MAX,
            recent: u32::MAX,
            end: PERIOD,
            emptying: false,
        }
    }

    pub fn is_ready(&self) -> bool {
        !self.emptying && self.waiting.len() < self.window
    }

    /// Pingを送った。
    pub fn sent(&mut self, now: u32) {
        self.waiting.push_back(now);
    }

    /// `sent`に送ったPingの答えが届いた。
    pub fn arrived(&mut self, sent: u32, now: u32) {
        let full = self.waiting.len() >= self.window;
        while self.waiting.front().is_some_and(|&time| time <= sent) {
            self.waiting.pop_front();
        }
        let trip = now.saturating_sub(sent);
        self.fastest = self.fastest.min(trip);
        self.recent = self.recent.min(trip);

        let delay = trip - self.fastest;
        if delay > MAX_DELAY && sent >= self.reduced {
            self.window = (self.window * 3 / 4).max(MIN_WINDOW);
            self.reduced = now;
        } else if full && delay < MAX_DELAY / 2 {
            self.window += self.window / 4 + 1;
        }

        if now >= self.end {
            // 遅いままなら、道のりが変わったのか、溜まり続けているのかを、空にして確かめる
            self.emptying = self.recent > self.fastest + 50;
            self.fastest = self.recent;
            self.recent = u32::MAX;
            self.end = now + PERIOD;
        }
        self.emptying &= !self.waiting.is_empty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 60fpsで送り、最後の5秒の1秒あたりの枚数と、いちばん遅い往復を返す。
    /// 1枚を運ぶのに`cost`ミリ秒かかり、そのほかの往復の時間は時刻で変わる。
    fn send(seconds: u32, cost: u32, trip: impl Fn(u32) -> u32) -> (u32, u32) {
        let mut line = Line::new();
        let mut answers = VecDeque::new();
        let (mut free, mut last) = (0, 0);
        let (mut frames, mut slowest) = (0, 0);
        for now in 0..seconds * 1000 {
            let counted = now >= (seconds - 5) * 1000;
            while answers.front().is_some_and(|&(time, _)| time <= now) {
                let (_, sent) = answers.pop_front().unwrap();
                line.arrived(sent, now);
                if counted {
                    slowest = slowest.max(now - sent);
                }
            }
            if [0, 17, 33].contains(&(now % 50)) && line.is_ready() {
                free = free.max(now) + cost;
                last = last.max(free + trip(now)); // 追い越しはない
                answers.push_back((last, now));
                line.sent(now);
                frames += u32::from(counted);
            }
        }
        (frames / 5, slowest)
    }

    #[test]
    fn keeps_the_pace_without_piling_up() {
        assert_eq!(send(10, 1, |_| 300).0, 60);
        let farther = send(30, 1, |now| if now < 10_000 { 10 } else { 600 });
        assert!(farther.0 > 50, "{farther:?}");
        let shaky = send(30, 1, |now| 10 + now / 250 * 7919 % 160);
        assert!(shaky.0 > 50, "{shaky:?}");
        // 1秒に20枚しか運べない
        let (fps, slowest) = send(120, 50, |_| 80);
        assert!(fps == 20 && slowest < 350, "{fps} {slowest}");
    }
}
