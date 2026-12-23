//! 目標のビットレートに合うように、フレームごとのQPを決める(CBR)。
//! 規則は参照元のvcenc_rc.hのもので、純正エンコーダーの動きを測って作られている。

use crate::Settings;

/// 1フレーム分の決定
pub struct Plan {
    pub qp: u32,
    /// Pフレームの目標のビット数。IDRではNone
    target: Option<f64>,
}

/// GOPの中で、直前に符号化したPフレーム
struct Previous {
    qp: u32,
    bits: f64,
    target: f64,
    /// QPを下げたために、大きさが跳ね上がった
    refined: bool,
}

#[derive(Default)]
pub struct RateControl {
    fps: u32,
    gop: u32,
    /// 1秒あたりの画素数
    pixel_rate: f64,
    bitrate: u32,
    /// 1フレームあたりの目標のビット数
    frame_bits: f64,
    /// ビットレートから決めた、最初のIDRのQP
    pub seed: u32,
    /// 次のIDRのQPをseedに戻す
    restart: bool,

    /// 予算を配る区間のフレーム数。1秒に近いGOPの整数倍
    window: u32,
    /// 区間の中で符号化したフレーム数
    position: u32,
    budget: f64,
    spent: f64,
    /// 目標を超えて使ったビット数。次の区間の予算から引く
    debt: f64,

    gops: u64,
    idr_qp: u32,
    idr_bits: f64,
    p_frames: u64,
    /// 今のGOPのPフレームの数とQPの合計
    gop_p_frames: u32,
    gop_p_qp: u32,
    previous: Option<Previous>,
}

impl RateControl {
    pub fn new(settings: &Settings) -> Self {
        let &Settings { fps, gop, .. } = settings;
        let mut rate = Self {
            fps,
            gop,
            pixel_rate: f64::from(settings.width * settings.height) * f64::from(fps),
            window: ((fps + gop / 2) / gop).max(1) * gop,
            ..Self::default()
        };
        rate.set_bitrate(settings.bitrate);
        rate
    }

    /// 目標を変える。Pフレームは今のQPから少しずつ動く。下げたときは、次のIDRを新しいseedで始める。
    pub fn set_bitrate(&mut self, bitrate: u32) {
        if bitrate == self.bitrate {
            return;
        }
        // 上げるたびに戻すと、少しずつ上げる間、キーフレームのたびに画質が落ちる
        self.restart |= self.gops == 0 || bitrate < self.bitrate;
        self.bitrate = bitrate;
        self.frame_bits = f64::from(bitrate) / f64::from(self.fps);
        self.budget = self.spent + f64::from(self.window - self.position) * self.frame_bits;
        self.debt = self.debt.min(2.0 * f64::from(bitrate));
        let bits_per_pixel = f64::from(bitrate) / self.pixel_rate;
        let seed = 32.0 + 4.8 * (0.0625 / bits_per_pixel).log2();
        self.seed = seed.clamp(32.0, 37.0).round_ties_even() as u32;
    }

    /// 次のフレームのQPを決める。符号化したら、結果を`update`で伝える。
    pub fn plan(&mut self, idr: bool) -> Plan {
        if self.position == self.window {
            self.position = 0;
            self.spent = 0.0;
            self.budget = (f64::from(self.window) * self.frame_bits - self.debt).max(0.0);
        }
        if idr {
            Plan {
                qp: self.next_idr_qp(),
                target: None,
            }
        } else {
            self.plan_p()
        }
    }

    fn next_idr_qp(&self) -> u32 {
        if self.restart {
            return self.seed;
        }
        // 前のGOPのPフレームの平均より4低くする。1回に動かすのは2まで
        let mean = if self.gop_p_frames > 0 {
            f64::from(self.gop_p_qp) / f64::from(self.gop_p_frames)
        } else {
            f64::from(self.idr_qp)
        };
        let low = self.idr_qp - 2;
        let mut high = self.idr_qp + 2;
        // seedより上げるのは、前のIDRがGOPの予算の半分を超えたときだけ
        if self.idr_bits <= 0.5 * f64::from(self.gop) * self.frame_bits {
            high = high.min(self.seed).max(low);
        }
        let qp = mean.round_ties_even() as u32 - 4;
        qp.clamp(low, high).clamp(16, 51)
    }

    fn plan_p(&self) -> Plan {
        // 区間に残るIDRの分は、前のIDRと同じ大きさとみて取り分けておく
        let idrs = match self.position {
            0 => 0,
            done => (self.window - 1) / self.gop - (done - 1) / self.gop,
        };
        let frames = (self.window - self.position - idrs).max(1);
        let left = self.budget - self.spent - f64::from(idrs) * self.idr_bits;
        let target = left / f64::from(frames);

        let qp = match &self.previous {
            Some(previous) => previous.qp.saturating_add_signed(self.step(previous)),
            None => self.idr_qp + 3,
        };
        let low = (self.idr_qp - 11).max(16);
        let high = if self.gops > 1 { 46 } else { 51 };
        Plan {
            qp: qp.clamp(low, high),
            target: Some(target.clamp(0.05 * self.frame_bits, 4.0 * self.frame_bits)),
        }
    }

    /// 直前のPフレームの、目標に対する大きさから決めたQPの変化
    fn step(&self, previous: &Previous) -> i32 {
        let ratio = previous.bits / previous.target;
        if ratio >= 1.05 && previous.refined {
            // 止まった画面の画質を上げた1枚だけのことなので、QPを戻さない
            0
        } else if ratio >= 1.25 {
            2
        } else if ratio >= 1.05 {
            1
        } else if ratio >= 0.95 {
            0
        } else if ratio >= 0.85 {
            -1
        } else if ratio >= 0.70 || self.p_frames == 1 {
            -2
        } else {
            // 大きく余っても急には下げない。最初のPだけは高めに始めたので、上で2下げている
            -1
        }
    }

    /// 符号化した結果の大きさを記録する
    pub fn update(&mut self, plan: &Plan, bytes: usize) {
        let bits = 8.0 * bytes as f64;
        if let Some(target) = plan.target {
            let refined = self
                .previous
                .as_ref()
                .is_some_and(|previous| plan.qp < previous.qp && bits >= 2.5 * previous.bits);
            self.p_frames += 1;
            self.gop_p_frames += 1;
            self.gop_p_qp += plan.qp;
            self.previous = Some(Previous {
                qp: plan.qp,
                bits,
                target,
                refined,
            });
        } else {
            self.restart = false;
            self.gops += 1;
            self.idr_qp = plan.qp;
            self.idr_bits = bits;
            self.gop_p_frames = 0;
            self.gop_p_qp = 0;
            self.previous = None;
        }
        self.position += 1;
        self.spent += bits;
        // 余らせても貯金にはしない。負債は2秒分までにする
        let debt = self.debt + (bits - self.frame_bits);
        self.debt = debt.clamp(0.0, 2.0 * f64::from(self.bitrate));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同じ重さの画面を符号化し続けて、平均のビットレートを返す。
    /// 大きさはQPが6下がるごとに2倍になり、`weight`はQP32のPフレームのビット数。
    fn encode(rate: &mut RateControl, seconds: u32, weight: f64) -> f64 {
        let mut total = 0;
        for number in 0..seconds * rate.fps {
            let idr = number % rate.gop == 0;
            let plan = rate.plan(idr);
            assert!((16..=51).contains(&plan.qp));
            let bits = weight * 2f64.powf((32.0 - f64::from(plan.qp)) / 6.0);
            // IDRは大きく、Pも内容によって上下する
            let scale = if idr {
                6.0
            } else {
                [0.8, 1.0, 1.2][number as usize % 3]
            };
            let bytes = (bits * scale / 8.0) as usize;
            rate.update(&plan, bytes);
            total += 8 * bytes;
        }
        total as f64 / f64::from(seconds)
    }

    #[test]
    fn follows_the_target() {
        for (width, height, gop, weight) in [(1920, 1080, 60, 130e3), (2560, 1440, 120, 250e3)] {
            let mut rate = RateControl::new(&Settings {
                width,
                height,
                stride: width,
                fps: 60,
                bitrate: 8_000_000,
                gop,
            });
            for target in [8_000_000, 5_000_000, 12_000_000] {
                rate.set_bitrate(target);
                encode(&mut rate, 4, weight);
                let actual = encode(&mut rate, 4, weight) / f64::from(target);
                assert!((0.9..1.1).contains(&actual), "{target}: {actual}");
            }
        }
    }
}
