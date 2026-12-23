//! AX630CのH.264エンコーダー(VC8000E)を、カーネルドライバーの/dev/es_vencを通して動かす。
//!
//! open-nanokvm-pro(<https://github.com/GoogleBot42/open-nanokvm-pro>)のpkgs/vcenc-ewlと
//! kvm_venc_open.cからの移植。Copyright (C) 2026 GoogleBot42

#[allow(unsafe_code)]
mod device;
mod headers;
mod program;
mod rate;
mod tables;

pub use device::Input;

use device::Device;
use program::{Frame, Layout};
use rate::RateControl;
use std::{io, os::fd::BorrowedFd};

/// 符号化の設定
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// 64から4096までの偶数
    pub width: u32,
    /// 64から2400までの偶数
    pub height: u32,
    /// 入力の1行の画素数。widthから4096まで
    pub stride: u32,
    /// 1から240まで
    pub fps: u32,
    /// 目標のビットレート(bit/s)
    pub bitrate: u32,
    /// キーフレームの間隔(フレーム数)。1から65536まで。
    /// 1秒より長いと、ビットレートはこの間隔の平均で合わせるので、動き出しで膨らむ。
    pub gop: u32,
}

/// 開いているエンコーダー
pub struct Encoder {
    device: Device,
    rate: RateControl,
    /// IDRの前に付けるSPSとPPS
    headers: Vec<u8>,
    init_qp: u32,
    gop: u32,
    /// 次のフレームの、GOPの中での番号
    number: u32,
}

impl Encoder {
    /// /dev/es_vencを開いて準備する。最初のフレームはキーフレームになる。
    pub fn open(settings: Settings) -> io::Result<Self> {
        let Settings {
            width,
            height,
            stride,
            ..
        } = settings;
        let supported = (64..=4096).contains(&width)
            && (64..=2400).contains(&height)
            && width.is_multiple_of(2)
            && height.is_multiple_of(2)
            && (width..=4096).contains(&stride)
            && (1..=240).contains(&settings.fps)
            && settings.bitrate > 0
            // スライスヘッダーのフレーム番号は16ビット
            && (1..=0x1_0000).contains(&settings.gop);
        if !supported {
            return Err(invalid(format!("unsupported settings: {settings:?}")));
        }
        let rate = RateControl::new(&settings);
        Ok(Self {
            device: Device::open(Layout::new(width, height, stride))?,
            headers: headers::parameter_sets(width, height, settings.fps, rate.seed),
            init_qp: rate.seed,
            rate,
            gop: settings.gop,
            number: 0,
        })
    }

    /// YUYV(4:2:2)の画像が入るdma-bufを、入力として取り込む。
    /// ドライバーはエンコーダーが閉じるまで手放さないので、使い回すバッファーごとに1回だけ呼ぶ。
    pub fn import(&self, dmabuf: BorrowedFd<'_>) -> io::Result<Input> {
        self.device.import(dmabuf)
    }

    /// 1フレームを符号化し、Annex Bのアクセスユニットとして`out`の末尾に足す。
    /// キーフレームならtrueを返す。失敗したときは`out`を変えないが、開き直しが要る。
    pub fn encode(&mut self, input: &Input, out: &mut Vec<u8>) -> io::Result<bool> {
        let keyframe = self.number == 0;
        let plan = self.rate.plan(keyframe);
        let frame = Frame {
            number: self.number,
            qp: plan.qp,
            init_qp: self.init_qp,
        };
        let size = self.device.run(input, &frame)?;

        let start = out.len();
        if keyframe {
            out.extend_from_slice(&self.headers);
        }
        self.device.read(size, out);
        self.rate.update(&plan, out.len() - start);
        self.number = (self.number + 1) % self.gop;
        Ok(keyframe)
    }

    /// 次のフレームをキーフレームにする
    pub fn request_keyframe(&mut self) {
        self.number = 0;
    }

    /// 目標のビットレートを、キーフレームを挟まずに次のフレームから変える。0は無視する。
    pub fn set_bitrate(&mut self, bitrate: u32) {
        if bitrate > 0 {
            self.rate.set_bitrate(bitrate);
        }
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_settings() {
        let settings = Settings {
            width: 1920,
            height: 1080,
            stride: 1920,
            fps: 60,
            bitrate: 8_000_000,
            gop: 60,
        };
        for settings in [
            Settings {
                width: 1919,
                ..settings
            },
            Settings {
                width: 4098,
                ..settings
            },
            Settings {
                height: 62,
                ..settings
            },
            Settings {
                stride: 1918,
                ..settings
            },
            Settings { fps: 0, ..settings },
            Settings {
                bitrate: 0,
                ..settings
            },
            Settings { gop: 0, ..settings },
        ] {
            let error = Encoder::open(settings).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{settings:?}");
        }
    }
}
