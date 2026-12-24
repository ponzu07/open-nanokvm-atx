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
}

/// 開いているエンコーダー
pub struct Encoder {
    device: Device,
    rate: RateControl,
    /// IDRの前に付けるSPSとPPS
    headers: Vec<u8>,
    init_qp: u32,
    /// 次のフレームをキーフレームにする
    key: bool,
    /// 次のフレームの、IDRから数えた番号
    number: u16,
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
            && settings.bitrate > 0;
        if !supported {
            return Err(invalid(format!("unsupported settings: {settings:?}")));
        }
        let rate = RateControl::new(&settings);
        let init_qp = rate.qp(true);
        Ok(Self {
            device: Device::open(Layout::new(width, height, stride))?,
            headers: headers::parameter_sets(width, height, settings.fps, init_qp),
            init_qp,
            rate,
            key: true,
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
        let key = self.key;
        let mut frame = Frame {
            key,
            number: if key { 0 } else { self.number },
            qp: self.rate.qp(key),
            init_qp: self.init_qp,
        };
        let mut size = self.device.run(input, &frame)?;
        while self.rate.update(key, frame.qp, size) {
            frame.qp = self.rate.qp(key);
            size = self.device.run(input, &frame)?;
        }

        if key {
            out.extend_from_slice(&self.headers);
        }
        self.device.read(size, out);
        self.key = false;
        self.number = frame.number.wrapping_add(1);
        Ok(key)
    }

    /// 次のフレームをキーフレームにする。頼まない限り、キーフレームは最初の1枚だけになる。
    pub fn request_keyframe(&mut self) {
        self.key = true;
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
        ] {
            let error = Encoder::open(settings).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{settings:?}");
        }
    }
}
