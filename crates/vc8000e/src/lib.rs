//! AX630Cのエンコーダー(VC8000E)を、カーネルドライバーの/dev/es_vencを通して動かす。
//! H.264とH.265の回路と、JPEGの回路があり、同時に動かせる。
//!
//! open-nanokvm-pro(<https://github.com/GoogleBot42/open-nanokvm-pro>)のpkgs/vcenc-ewlと
//! kvm_venc_open.cからの移植。Copyright (C) 2026 GoogleBot42

#[allow(unsafe_code)]
mod device;
mod headers;
pub mod jpeg;
mod program;
mod rate;
mod tables;

pub use device::Input;

use device::{Core, Device};
use program::{Frame, Layout, SLICE};
use rate::RateControl;
use std::{io, os::fd::BorrowedFd};

/// H.264でCABACを使うか。
///
/// 使わなければBaselineになる。純正と同じで、ページもBaselineだと宣言して復号する。
/// 使うとMainになり、同じ画質で1割から2割小さくなる。回路の設定はどちらも純正の値で確かめてある。
const CABAC: bool = false;

/// 符号化の方式
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    H264,
    H265,
}

/// 符号化の設定
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub codec: Codec,
    /// 64から4096までの偶数
    pub width: u32,
    /// 64から2400までの偶数
    pub height: u32,
    /// 入力の1行のバイト数。1画素は2バイトで、widthから4096画素まで
    pub stride: u32,
    /// 入力の、1秒あたりの枚数。1から240まで
    pub fps: u32,
    /// 目標のビットレート(bit/s)
    pub bitrate: u32,
}

/// 開いている、H.264かH.265のエンコーダー
pub struct Encoder {
    device: Device,
    layout: Layout,
    rate: RateControl,
    /// IDRの前に付けるパラメーターセット
    headers: Vec<u8>,
    init_qp: u32,
    /// 次のフレームをキーフレームにする
    key: bool,
    /// 次のフレームの、IDRから数えた番号
    number: u16,
    /// 始めたフレームと、その入力
    started: Option<(Frame, Input)>,
}

impl Encoder {
    /// /dev/es_vencを開いて準備する。最初のフレームはキーフレームになる。
    pub fn open(settings: Settings) -> io::Result<Self> {
        let Settings {
            codec,
            width,
            height,
            stride,
            fps,
            bitrate,
        } = settings;
        if unsupported(width, height, stride) || !(1..=240).contains(&fps) || bitrate == 0 {
            return Err(invalid(format!("unsupported settings: {settings:?}")));
        }
        let layout = Layout::new(codec, width, height, stride);
        let rate = RateControl::new(&settings);
        let init_qp = rate.qp(true);
        Ok(Self {
            device: Device::open(Core::Video, layout.size, layout.output_size())?,
            layout,
            headers: headers::parameter_sets(codec, width, height, fps, init_qp),
            init_qp,
            rate,
            key: true,
            number: 0,
            started: None,
        })
    }

    /// YUYV(4:2:2)の画像が入るdma-bufを、入力として取り込む。
    /// ドライバーはエンコーダーが閉じるまで手放さないので、使い回すバッファーごとに1回だけ呼ぶ。
    pub fn import(&self, dmabuf: BorrowedFd<'_>) -> io::Result<Input> {
        self.device.import(dmabuf, self.layout.input_size())
    }

    /// 1フレームの符号化を始める。`finish`が返るまで、入力の画像を変えてはいけない。
    pub fn start(&mut self, input: &Input) -> io::Result<()> {
        let key = self.key || self.rate.key_due();
        let frame = Frame {
            key,
            number: if key { 0 } else { self.number },
            qp: self.rate.qp(key),
            init_qp: self.init_qp,
        };
        self.run(&frame, input)?;
        self.started = Some((frame, input.clone()));
        Ok(())
    }

    fn run(&mut self, frame: &Frame, input: &Input) -> io::Result<()> {
        self.device.start(input, |memory, input, status| {
            self.layout.commands(memory, input, status, frame)
        })
    }

    /// `start`で始めたフレームを、Annex Bのアクセスユニットとして`out`の末尾に足す。
    /// キーフレームならtrueを返す。失敗したときは`out`を変えないが、開き直しが要る。
    pub fn finish(&mut self, out: &mut Vec<u8>) -> io::Result<bool> {
        let Some((mut frame, input)) = self.started.take() else {
            return Err(invalid("no frame was started".into()));
        };
        let size = loop {
            let (status, size) = self.device.finish()?;
            if status & FINISHED_OR_FAILED != FINISHED
                || size == 0
                || size > self.layout.slice_limit
            {
                return Err(failed(status, size));
            }
            if !self.rate.update(frame.key, frame.qp, size as usize) {
                break size as usize;
            }
            frame.qp = self.rate.qp(frame.key);
            self.run(&frame, &input)?;
        };

        if frame.key {
            out.extend_from_slice(&self.headers);
        }
        out.extend_from_slice(self.device.output(SLICE as usize, size));
        self.key = false;
        self.number = frame.number.wrapping_add(1);
        Ok(frame.key)
    }

    /// 次のフレームをキーフレームにする。
    pub fn request_keyframe(&mut self) {
        self.key = true;
    }

    /// 1秒あたりに渡す枚数を変える。ビットレートを、その枚数に割り振る。0は無視する。
    pub fn set_fps(&mut self, fps: u32) {
        if fps > 0 {
            self.rate.set_fps(fps);
        }
    }

    /// キーフレームの間隔(枚)。0なら、最初の1枚と頼まれたときだけになる。
    pub fn set_gop(&mut self, gop: u32) {
        self.rate.set_gop(gop);
    }

    /// trueなら画質を、falseならビットレートを守ることを優先する。
    pub fn set_vbr(&mut self, vbr: bool) {
        self.rate.set_vbr(vbr);
    }

    /// 目標のビットレートを、キーフレームを挟まずに次のフレームから変える。0は無視する。
    pub fn set_bitrate(&mut self, bitrate: u32) {
        if bitrate > 0 {
            self.rate.set_bitrate(bitrate);
        }
    }
}

/// 回路の状態。0x04は1フレームの完了、0x08から0x40と0x200はエラーや時間切れの印
const FINISHED: u32 = 0x004;
const FINISHED_OR_FAILED: u32 = 0x27c;

/// どちらの回路でも扱えない大きさか。`stride`は入力の1行のバイト数。
fn unsupported(width: u32, height: u32, stride: u32) -> bool {
    let size = (64..=4096).contains(&width) && (64..=2400).contains(&height);
    let even = width.is_multiple_of(2) && height.is_multiple_of(2);
    !(size && even && (2 * width..=2 * 4096).contains(&stride))
}

fn failed(status: u32, size: u32) -> io::Error {
    io::Error::other(format!("encoding failed: status {status:#x}, {size} bytes"))
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_settings() {
        let good = Settings {
            codec: Codec::H264,
            width: 1920,
            height: 1080,
            stride: 3840,
            fps: 60,
            bitrate: 8_000_000,
        };
        for settings in [
            Settings {
                width: 1919,
                ..good
            },
            Settings {
                width: 4098,
                ..good
            },
            Settings { height: 62, ..good },
            Settings {
                stride: 3838,
                ..good
            },
            Settings { fps: 0, ..good },
            Settings { bitrate: 0, ..good },
        ] {
            let error = Encoder::open(settings).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{settings:?}");
        }
        let error = jpeg::Encoder::open(1920, 2402, 3840).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
