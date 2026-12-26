//! 映像プログラムと、それを使うプログラムの間の取り決め。
//!
//! 使う側は、つないだらまずcommand::CODECと設定を送り、1枚ほしいたびにcommand::NEXTを送る。
//! 映像プログラムは、NEXT1回につき1件だけ答える。頼まれないフレームは作らないので、遅れが溜まらない。
//! 切断すると、符号化も止まる。

/// 映像プログラムの待ち受け。
pub const VIDEO: &str = "/run/kvm/video.sock";

/// 使う側が送る指示。種類(u8)、0、値(u16、リトルエンディアン)の4バイト。
pub mod command {
    /// 符号化の方式。最初に1回だけ送る。
    pub const CODEC: u8 = 0;
    /// 次の1件を送る。
    pub const NEXT: u8 = 1;
    /// 次のフレームを、単独で復号できるものにする。
    pub const KEY: u8 = 2;
    /// ビットレート(kbit/s)。
    pub const BITRATE: u8 = 3;
    /// JPEGの画質(1から100)。
    pub const QUALITY: u8 = 4;
    /// 1秒あたりの枚数の上限。0なら入力のまま。
    pub const FPS: u8 = 5;
    /// キーフレームの間隔(枚数)。0なら頼まれたときだけ。
    pub const GOP: u8 = 6;
    /// 0ならCBR、1ならVBR。
    pub const RATE_CONTROL: u8 = 7;
    /// 今の様子を1件返す。CODECを送っていなくても使え、映像は動き出さない。
    pub const STATUS: u8 = 8;

    pub fn encode(command: u8, value: u16) -> [u8; 4] {
        let [low, high] = value.to_le_bytes();
        [command, 0, low, high]
    }
}

/// command::CODECの値。
pub mod codec {
    pub const JPEG: u16 = 0;
    pub const H264: u16 = 1;
    pub const H265: u16 = 2;
}

/// 映像プログラムが送る1件。先頭は、中身の長さ(u32)、種類(u32)、幅(u16)、高さ(u16)の12バイト。
pub mod packet {
    pub const HEADER: usize = 12;

    /// 前のフレームがないと復号できないフレーム。
    pub const DELTA: u32 = 0;
    /// 単独で復号できるフレーム。H.264とH.265では、先頭にパラメーターセットが付く。
    pub const KEY: u32 = 1;
    /// 映像が届いていない。
    pub const NO_SIGNAL: u32 = 2;
    /// 符号化に失敗した。中身は理由(UTF-8)。
    pub const FAILED: u32 = 3;
    /// command::STATUSへの答え。中身はStatus。
    pub const STATUS: u32 = 4;
}

/// 見ている人がいなければviewersが0で、codecには最後に使った方式が残る。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub viewers: u8,
    /// codecの値。
    pub codec: u8,
    /// JPEGの画質(1から100)。
    pub quality: u8,
    /// この1秒に送った枚数。
    pub fps: u16,
    /// ビットレートの設定(kbit/s)。
    pub bitrate: u16,
}

impl Status {
    pub fn encode(self) -> [u8; 8] {
        let [fps0, fps1] = self.fps.to_le_bytes();
        let [rate0, rate1] = self.bitrate.to_le_bytes();
        [
            self.viewers,
            self.codec,
            self.quality,
            0,
            fps0,
            fps1,
            rate0,
            rate1,
        ]
    }

    pub fn decode([viewers, codec, quality, _, fps0, fps1, rate0, rate1]: [u8; 8]) -> Self {
        Self {
            viewers,
            codec,
            quality,
            fps: u16::from_le_bytes([fps0, fps1]),
            bitrate: u16::from_le_bytes([rate0, rate1]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Status;

    #[test]
    fn status_survives_the_socket() {
        let status = Status {
            viewers: 2,
            codec: 1,
            quality: 80,
            fps: 60,
            bitrate: 10_000,
        };
        assert_eq!(Status::decode(status.encode()), status);
    }
}
