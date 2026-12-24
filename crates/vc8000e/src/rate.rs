//! 目標のビットレートに合うように、フレームごとのQPを決める。
//!
//! 動いている間は、直前のフレームの大きさを目標と比べて上げ下げする。
//! 止まると、変わらない部分には費用がかからないので、少しずつ最高の画質まで上がる。

use crate::Settings;

/// エンコーダーの表がある範囲
const BEST: u32 = 16;
const WORST: u32 = 51;

pub struct RateControl {
    fps: f64,
    /// 1秒あたりの画素数
    pixel_rate: f64,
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
}

impl RateControl {
    pub fn new(settings: &Settings) -> Self {
        let fps = f64::from(settings.fps);
        Self {
            fps,
            pixel_rate: f64::from(settings.width * settings.height) * fps,
            bitrate: f64::from(settings.bitrate),
            qp: BEST,
            debt: 0.0,
            previous: 0.0,
            lowered: false,
            still: 0,
        }
    }

    pub fn set_bitrate(&mut self, bitrate: u32) {
        self.bitrate = f64::from(bitrate);
    }

    /// 次のフレームのQP。符号化したら、結果を`update`で伝える。
    pub fn qp(&self, key: bool) -> u32 {
        if !key {
            return self.qp;
        }
        // 1画素あたりのビット数から決める。動きが激しい間は、今より良くしない
        let bits = self.bitrate / self.pixel_rate;
        let qp = 32.0 + 4.8 * (0.0625 / bits).log2();
        (qp.round() as u32).clamp(32, WORST).max(self.qp)
    }

    /// 符号化した結果の大きさから、次のPフレームのQPを決める。
    /// 送るのに0.2秒より長くかかり、そのQPで作り直すほうが早ければ、trueを返す。
    pub fn update(&mut self, key: bool, qp: u32, bytes: usize) -> bool {
        let bits = 8.0 * bytes as f64;
        let target = self.bitrate / self.fps;
        // 30fpsの動画では、変わるフレームと変わらないフレームが交互に来るので、ならして比べる
        let ratio = (bits + bits.min(self.previous)) / 2.0 / target;
        let larger = bits > 2.5 * self.previous;
        // 止まった画面の画質を上げると、上げた1枚だけが大きくなる。送りすぎていなければ、そのまま続ける。
        // 動き出しは、1画素あたり0.25ビットをたいてい超える。0.25秒もたたずに繰り返すのは、遅い動画
        let refined = self.lowered
            && larger
            && bits < 0.25 * self.pixel_rate / self.fps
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
        self.qp = next.clamp(BEST, WORST);
        self.lowered = self.qp < qp;
        if self.qp > qp && bits > 0.2 * self.bitrate {
            return true;
        }
        self.still = if larger && !refined {
            0
        } else {
            self.still.saturating_add(1)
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

    fn start(bitrate: u32) -> RateControl {
        let mut rate = RateControl::new(&Settings {
            width: 2560,
            height: 1440,
            stride: 2560,
            fps: FPS,
            bitrate,
        });
        rate.update(true, rate.qp(true), 200_000);
        rate
    }

    /// 1フレームを符号化し、QPとビット数を返す。`size`は、QPからビット数を求める。
    fn encode(rate: &mut RateControl, size: impl Fn(u32) -> f64) -> (u32, f64) {
        loop {
            let qp = rate.qp(false);
            assert!((BEST..=WORST).contains(&qp));
            let bits = size(qp);
            if !rate.update(false, qp, (bits / 8.0) as usize) {
                return (qp, bits);
            }
        }
    }

    /// 動いた画面の大きさ。QPが6下がるごとに2倍になる。`weight`はQP32のときのビット数。
    fn moved(weight: f64) -> impl Fn(u32) -> f64 {
        move |qp| weight * 2f64.powf((32.0 - f64::from(qp)) / 6.0)
    }

    #[test]
    fn follows_the_target() {
        // 60fpsから5fpsまでの動画
        for interval in [1, 2, 3, 4, 6, 12] {
            for target in [4_000_000, 8_000_000, 20_000_000] {
                let mut rate = start(target);
                let mut frame = |number: u32| {
                    let noise = [0.8, 1.0, 1.2][number as usize % 3];
                    if number.is_multiple_of(interval) {
                        encode(&mut rate, moved(4e5 * noise))
                    } else {
                        encode(&mut rate, |_| 4e3)
                    }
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
            let mut rate = start(target);
            for _ in 0..10 * FPS {
                encode(&mut rate, moved(6e5));
            }
            // 止まると、QPがそれまでの最低を下回ったときだけ、よくした分だけ大きくなる
            let better = moved(8.7e4);
            let mut best = WORST;
            for _ in 0..seconds * FPS {
                let (qp, _) = encode(&mut rate, |qp| if qp < best { better(qp) } else { 4e3 });
                best = best.min(qp);
            }
            assert_eq!(best, BEST, "{target}");
        }

        let mut rate = start(8_000_000);
        for _ in 0..FPS {
            encode(&mut rate, |_| 4e3);
        }
        let frame = 8e6 / f64::from(FPS);
        let sent = [(); 10].map(|()| encode(&mut rate, moved(6e5)).1 / frame);
        assert!(sent.iter().all(|&size| size < 2.5), "{sent:?}");
        assert!(sent[2..].iter().all(|&size| size < 1.5), "{sent:?}");
    }
}
