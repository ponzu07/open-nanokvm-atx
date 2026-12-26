//! 目標のビットレートに合うように、フレームごとのQPを決める。
//!
//! 動いている間は、直前のフレームの大きさを目標と比べて上げ下げする。
//! 止まると、変わらない部分には費用がかからないので、少しずつ最高の画質まで上がる。

use crate::Settings;

/// エンコーダーの表がある範囲
const BEST: u32 = 16;
const WORST: u32 = 51;
/// 画質を優先するときは、これより悪くしない。激しい動きでは目標のビットレートを超える
const WORST_VBR: u32 = 46;

pub struct RateControl {
    /// 1枚の画素数
    pixels: f64,
    /// 1秒あたりの枚数
    fps: f64,
    bitrate: f64,
    /// 次のPフレームのQP
    qp: u32,
    /// 目標より余計に送ったビット数。多くても1秒分まで数える
    debt: f64,
    /// 直前のフレームのビット数
    previous: f64,
    /// 直前にQPを下げた
    lowered: bool,
    /// 画面が動いて急に大きくなってからの枚数
    still: u32,
    /// 画質を優先する
    vbr: bool,
    /// キーフレームの間隔。0なら頼まれたときだけ
    gop: u32,
    /// 直前のキーフレームのビット数
    key: f64,
    /// キーフレームか、それよりずっと鮮明なフレームを送ってから、画面が大きく変わった枚数
    moved: u32,
}

impl RateControl {
    pub fn new(settings: &Settings) -> Self {
        Self {
            pixels: f64::from(settings.width * settings.height),
            fps: f64::from(settings.fps),
            bitrate: f64::from(settings.bitrate),
            qp: BEST,
            debt: 0.0,
            previous: 0.0,
            lowered: false,
            still: 0,
            vbr: false,
            gop: 0,
            key: 0.0,
            moved: 0,
        }
    }

    pub fn set_bitrate(&mut self, bitrate: u32) {
        self.bitrate = f64::from(bitrate);
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.fps = f64::from(fps);
    }

    pub fn set_vbr(&mut self, vbr: bool) {
        self.vbr = vbr;
    }

    pub fn set_gop(&mut self, gop: u32) {
        self.gop = gop;
    }

    /// キーフレームの間隔(枚)。キーフレームには、ビットレートの10分の1までしか使わない。
    fn interval(&self) -> f64 {
        f64::from(self.gop).max(10.0 * self.key * self.fps / self.bitrate)
    }

    /// 次をキーフレームにするか。
    ///
    /// 止まった画面では送らない。キーフレームは粗いので、送るたびに文字がぼやけ、
    /// 元の画質に戻すために、ビットレートを使い切ってしまう。画質を上げる途中のQPは
    /// 大きく揺れるので、直前のQPではなく、画面が変わり続けているかどうかで決める。
    pub fn key_due(&self) -> bool {
        self.gop > 0 && f64::from(self.moved) >= self.interval()
    }

    fn worst(&self) -> u32 {
        if self.vbr { WORST_VBR } else { WORST }
    }

    /// 次のフレームのQP。符号化したら、結果を`update`で伝える。
    pub fn qp(&self, key: bool) -> u32 {
        if !key {
            return self.qp;
        }
        // 1画素あたりのビット数から決める。動きが激しい間は、今より良くしない
        let bits = self.bitrate / self.fps / self.pixels;
        let qp = 32.0 + 4.8 * (0.0625 / bits).log2();
        (qp.round() as u32).clamp(32, self.worst()).max(self.qp)
    }

    /// 符号化した結果の大きさから、次のPフレームのQPを決める。
    /// 送るのに0.2秒より長くかかり、そのQPで作り直すほうが早ければ、trueを返す。
    pub fn update(&mut self, key: bool, qp: u32, bytes: usize) -> bool {
        let bits = 8.0 * bytes as f64;
        let finer = self.qp(true) > qp + 6;
        let mut target = self.bitrate / self.fps;
        if key {
            self.key = bits;
        } else if self.gop > 0 {
            // 次のキーフレームの分を取っておく
            target -= self.key / self.interval();
        }
        // 30fpsの動画では、変わるフレームと変わらないフレームが交互に来るので、ならして比べる
        let ratio = (bits + bits.min(self.previous)) / 2.0 / target;
        let larger = bits > 2.5 * self.previous;
        // 止まった画面の画質を上げると、上げた1枚だけが大きくなる。送りすぎていなければ、そのまま続ける。
        // 動き出しは、1画素あたり0.25ビットをたいてい超える。0.25秒もたたずに繰り返すのは、遅い動画
        let refined = self.lowered
            && larger
            && bits < 0.25 * self.pixels
            && f64::from(self.still) > self.fps / 4.0
            && self.debt < self.bitrate / 4.0;
        let next = if key || refined {
            qp
        } else if ratio > 1.05 {
            // QPを6上げると、大きさはおよそ半分になる
            qp + ((6.0 * ratio.log2()).round() as u32).max(1)
        } else if ratio < 0.95 {
            qp - 1
        } else {
            qp
        };
        self.qp = next.clamp(BEST, self.worst());
        self.lowered = self.qp < qp;
        if self.qp > qp && bits > 0.2 * self.bitrate {
            return true;
        }
        self.still = if larger && !refined {
            0
        } else {
            self.still.saturating_add(1)
        };
        self.moved = if key || finer {
            0
        } else {
            self.moved.saturating_add(u32::from(ratio > 0.5))
        };
        self.previous = bits;
        self.debt = (self.debt + bits - target).clamp(0.0, self.bitrate);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FPS: u32 = 60;

    /// 1440pの止まった画面の、QP16から51までの大きさ(kbit)。x264で測った
    struct Picture {
        /// 全体を送る分
        whole: [u32; 36],
        /// 1つ粗いQPから上げる分
        step: [u32; 36],
    }

    const TEXT: Picture = Picture {
        whole: [
            2095, 2013, 1947, 1897, 1825, 1767, 1713, 1643, 1587, 1547, 1485, 1432, 1380, 1316,
            1264, 1223, 1160, 1108, 1063, 999, 950, 909, 846, 789, 735, 667, 617, 579, 518, 473,
            428, 376, 333, 302, 256, 234,
        ],
        step: [
            204, 182, 89, 196, 136, 107, 171, 180, 68, 156, 104, 102, 140, 113, 80, 141, 114, 103,
            139, 121, 84, 140, 103, 89, 124, 95, 57, 102, 71, 61, 57, 22, 3, 1, 1, 1,
        ],
    };

    /// 細かい模様の多い写真
    const PHOTO: Picture = Picture {
        whole: [
            17825, 16726, 15896, 15065, 13973, 13110, 12411, 11331, 10349, 9677, 8509, 7634, 6858,
            5861, 5082, 4413, 3514, 2799, 2312, 1723, 1358, 1171, 914, 808, 692, 619, 549, 517,
            472, 407, 381, 358, 315, 302, 285, 278,
        ],
        step: [
            2003, 1605, 976, 2093, 1648, 1299, 2169, 2147, 1008, 2311, 1703, 1475, 1795, 1249, 836,
            1100, 651, 389, 402, 257, 128, 212, 86, 126, 79, 77, 37, 48, 38, 21, 12, 7, 2, 3, 1, 1,
        ],
    };

    impl Picture {
        fn whole(&self, qp: u32) -> f64 {
            1e3 * f64::from(self.whole[(qp - BEST) as usize])
        }

        /// 見えている画質から上げる分
        fn refine(&self, shown: u32, qp: u32) -> f64 {
            let step = |qp: u32| f64::from(self.step[(qp - BEST) as usize]);
            1e3 * (qp..shown).map(step).sum::<f64>()
        }
    }

    /// 1440pの映像
    struct Stream {
        rate: RateControl,
        fps: u32,
        /// 止まった画面が、今見えている画質。映っていなければNone
        shown: Option<u32>,
    }

    impl Stream {
        /// 1枚目のキーフレームを送ったところ
        fn start(bitrate: u32, fps: u32) -> Self {
            let mut rate = RateControl::new(&Settings {
                codec: crate::Codec::H264,
                width: 2560,
                height: 1440,
                stride: 5120,
                fps,
                bitrate,
            });
            let qp = rate.qp(true);
            rate.update(true, qp, TEXT.whole(qp) as usize / 8);
            Self {
                rate,
                fps,
                shown: None,
            }
        }

        /// 1フレームを符号化し、キーフレームか、QP、ビット数を返す。
        /// `size`は、キーフレームかどうかとQPからビット数を求める。
        fn encode(&mut self, size: impl Fn(bool, u32) -> f64) -> (bool, u32, f64) {
            let key = self.rate.key_due();
            loop {
                let qp = self.rate.qp(key);
                assert!((BEST..=WORST).contains(&qp));
                let bits = size(key, qp);
                if !self.rate.update(key, qp, (bits / 8.0) as usize) {
                    return (key, qp, bits);
                }
            }
        }

        /// `seconds`秒分を符号化し、キーフレームの数と、1秒あたりのビット数を返す。
        fn play(&mut self, seconds: u32, size: impl Fn(bool, u32) -> f64) -> (u32, f64) {
            let (mut keys, mut sent) = (0, 0.0);
            self.shown = None;
            for _ in 0..seconds * self.fps {
                let (key, _, bits) = self.encode(&size);
                keys += u32::from(key);
                sent += bits;
            }
            (keys, sent / f64::from(seconds))
        }

        /// 止まった画面を`seconds`秒分符号化し、キーフレームの数、1秒あたりのビット数、
        /// 画質が落ち着くまでの秒数を返す。
        /// `changed`は、マウスのように画面の一部だけが変わる分のビット数。
        fn hold(&mut self, picture: &Picture, seconds: u32, changed: f64) -> (u32, f64, f64) {
            let (mut keys, mut sent, mut changing) = (0, 0.0, 0);
            for index in 1..=seconds * self.fps {
                let shown = self.shown;
                let (key, qp, bits) = self.encode(|key, qp| match shown {
                    Some(shown) if !key => picture.refine(shown, qp) + changed,
                    _ => picture.whole(qp),
                });
                self.shown = shown.filter(|&shown| !key && shown < qp).or(Some(qp));
                if self.shown != shown {
                    changing = index;
                }
                keys += u32::from(key);
                sent += bits;
            }
            let settled = f64::from(changing) / f64::from(self.fps);
            (keys, sent / f64::from(seconds), settled)
        }
    }

    /// 動いた画面の大きさ。QPが6下がるごとに2倍になる。`weight`はQP32のときのビット数。
    fn moved(weight: f64) -> impl Fn(u32) -> f64 {
        move |qp| weight * 2f64.powf((32.0 - f64::from(qp)) / 6.0)
    }

    /// 動画
    fn film(key: bool, qp: u32) -> f64 {
        if key { TEXT.whole(qp) } else { moved(4e5)(qp) }
    }

    #[test]
    fn follows_the_target() {
        // 60fpsから5fpsまでの動画
        for interval in [1, 2, 3, 4, 6, 12] {
            for target in [4_000_000, 8_000_000, 20_000_000] {
                let mut stream = Stream::start(target, FPS);
                let mut frame = |number: u32| {
                    let noise = [0.8, 1.0, 1.2][number as usize % 3];
                    let (_, qp, bits) = if number.is_multiple_of(interval) {
                        stream.encode(|_, qp| moved(4e5 * noise)(qp))
                    } else {
                        stream.encode(|_, _| 4e3)
                    };
                    (qp, bits)
                };
                (0..4 * FPS).for_each(|number| _ = frame(number));
                let (qps, bits): (Vec<_>, Vec<_>) = (0..4 * FPS).map(&mut frame).unzip();
                let actual = bits.iter().sum::<f64>() / 4.0 / f64::from(target);
                assert!(
                    (0.5..1.25).contains(&actual),
                    "{interval} {target}: {actual}"
                );
                let changed = || qps.iter().step_by(interval as usize);
                let (best, worst) = (changed().min().unwrap(), changed().max().unwrap());
                assert!(worst - best <= 4, "{interval} {target}: {best}-{worst}");
            }
        }
    }

    #[test]
    fn sharpens_a_still_picture_and_recovers_quickly_from_movement() {
        for (target, seconds) in [(500_000, 20), (8_000_000, 1)] {
            let mut stream = Stream::start(target, FPS);
            stream.play(10, |_, qp| moved(6e5)(qp));
            stream.hold(&TEXT, seconds, 4e3);
            assert_eq!(stream.rate.qp(false), BEST, "{target}");
        }

        let mut stream = Stream::start(8_000_000, FPS);
        stream.hold(&TEXT, 1, 4e3);
        let frame = 8e6 / f64::from(FPS);
        let sent = [(); 10].map(|()| stream.encode(|_, qp| moved(6e5)(qp)).2 / frame);
        assert!(sent.iter().all(|&size| size < 2.5), "{sent:?}");
        assert!(sent[2..].iter().all(|&size| size < 1.5), "{sent:?}");
    }

    /// 動画のあとに画面が止まると、どの設定でも画質が上がり、キーフレームでぼやけ直さない
    #[test]
    fn still_picture_stays_sharp_after_a_film() {
        for (bitrate, vbr) in [
            (1_000_000, false),
            (3_000_000, false),
            (5_000_000, false),
            (8_000_000, true),
            (10_000_000, false),
        ] {
            for gop in [1, 5, 20, 50, 200] {
                for (fps, seconds) in [(60, 0), (60, 3), (60, 17), (30, 17), (10, 17)] {
                    let hold = |picture| {
                        let mut stream = Stream::start(bitrate, fps);
                        stream.rate.set_gop(gop);
                        stream.rate.set_vbr(vbr);
                        stream.play(seconds, film);
                        let (_, _, settled) = stream.hold(picture, 60, 4e3);
                        let (keys, _, blurred) = stream.hold(picture, 120, 4e3);
                        let case = format!("{bitrate} {vbr} {gop} {fps} {seconds}");
                        assert_eq!((keys, blurred), (0, 0.0), "{case}");
                        (settled, stream.shown, case)
                    };
                    hold(&PHOTO);
                    let (settled, shown, case) = hold(&TEXT);
                    let limit = 8e6 / f64::from(bitrate) + 40.0 / f64::from(fps);
                    assert!(settled < limit, "{case}: {settled}");
                    assert_eq!(shown, Some(BEST), "{case}");
                }
            }
        }
    }

    #[test]
    fn keeps_the_bitrate_and_sends_keys_with_any_interval() {
        for bitrate in [3_000_000, 8_000_000, 20_000_000] {
            for gop in [1, 5, 10, 20, 50, 100, 200] {
                let mut stream = Stream::start(bitrate, FPS);
                stream.rate.set_gop(gop);
                stream.play(5, film);
                let (keys, bits) = stream.play(60, film);
                // 決まった間隔か、ビットレートの10分の1で送れる数
                let affordable = 60.0 * f64::from(bitrate) / 10.0 / TEXT.whole(BEST);
                let fewest = f64::from(60 * FPS / gop).min(affordable) as u32 - 1;
                assert!(keys >= fewest, "{bitrate} {gop}: {keys}");
                let actual = bits / f64::from(bitrate);
                assert!((0.9..1.15).contains(&actual), "{bitrate} {gop}: {actual}");
            }
        }
    }

    #[test]
    fn vbr_prefers_quality_and_cbr_the_bitrate() {
        let bits = [false, true].map(|vbr| {
            let mut stream = Stream::start(2_000_000, FPS);
            stream.rate.set_vbr(vbr);
            stream.play(5, |_, qp| moved(3e5)(qp)).1 / 2e6
        });
        assert!((0.9..1.1).contains(&bits[0]), "{bits:?}");
        assert!((1.6..2.0).contains(&bits[1]), "{bits:?}");
    }
}
