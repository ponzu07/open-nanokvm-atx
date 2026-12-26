//! ALSAでの取り込み。構造体と番号はLinuxのinclude/uapi/sound/asound.hに従う。

use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read},
};

use rustix::{
    fs::{Mode, OFlags, open},
    ioctl::{self, NoArg, Updater, opcode},
};

/// device treeで付けた、HDMIの音声のカードの名前。
const CARD: &str = "HDMI";

/// 一度に受け取るフレーム(左右1組のサンプル)の数。ドライバーが扱える最小の大きさ。
const PERIOD: u32 = 1024;
/// サーバーが呼ぶのが0.17秒遅れるまでは、途切れない。
const PERIODS: u32 = 8;

const RW_INTERLEAVED: u32 = 1 << 3; // SNDRV_PCM_ACCESS_RW_INTERLEAVED
const S16_LE: u32 = 1 << 2; // SNDRV_PCM_FORMAT_S16_LE

/// 0から2番目のmasksと、0から11番目のintervalsだけが使われる。
#[repr(C, align(8))]
struct Params {
    flags: u32,
    masks: [[u32; 8]; 8],
    intervals: [[u32; 3]; 21],
    requested: u32,
    rest: [u32; 23],
}

const _: () = assert!(size_of::<Params>() == 608);

const SET_PARAMS: ioctl::Opcode = opcode::read_write::<Params>(b'A', 0x11);
const PREPARE: ioctl::Opcode = opcode::none(b'A', 0x40);

pub struct Capture(File);

impl Capture {
    /// 取り込みは、最初の`read`で始まる。
    pub fn open() -> io::Result<Self> {
        let card = (0..32).find(|card| {
            let id = fs::read_to_string(format!("/sys/class/sound/card{card}/id"));
            id.is_ok_and(|id| id.trim_end() == CARD)
        });
        let card = card.ok_or_else(|| io::Error::other("カードがない"))?;
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let device = open(format!("/dev/snd/pcmC{card}D0c"), flags, Mode::empty())?;
        let only = |value| [value, value, 0b100]; // 整数で、この値だけ
        let mut params = Params {
            flags: 0,
            masks: [[0; 8]; 8],
            intervals: [[0; 3]; 21],
            requested: u32::MAX,
            rest: [0; 23],
        };
        params.masks[0][0] = RW_INTERLEAVED;
        params.masks[1][0] = S16_LE;
        params.masks[2] = [u32::MAX; 8];
        params.intervals[..12].fill([0, u32::MAX, 0]);
        params.intervals[2] = only(2); // チャンネル
        params.intervals[3] = only(48_000); // クロックは送り手が出すので、違う速さでも届いたまま受け取る
        params.intervals[5] = only(PERIOD);
        params.intervals[7] = only(PERIODS);
        // SAFETY: 番号はParamsの大きさから作っていて、カーネルはその範囲だけを読み書きする
        unsafe { ioctl::ioctl(&device, Updater::<SET_PARAMS, Params>::new(&mut params)) }?;
        let capture = Self(device.into());
        capture.prepare()?;
        Ok(capture)
    }

    /// 届いている分を、待たずに読む。読むのが遅れて途切れたら、始め直してNoneを返す。
    pub fn read(&mut self) -> io::Result<Option<Vec<[i16; 2]>>> {
        let mut data = vec![0; (4 * PERIOD * PERIODS) as usize];
        let size = match self.0.read(&mut data) {
            Ok(size) => size,
            Err(error) if error.kind() == ErrorKind::WouldBlock => 0,
            Err(error) if error.kind() == ErrorKind::BrokenPipe => {
                self.prepare()?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let (frames, _) = data[..size].as_chunks();
        let frame = |&[a, b, c, d]: &[u8; 4]| [[a, b], [c, d]].map(i16::from_le_bytes);
        Ok(Some(frames.iter().map(frame).collect()))
    }

    fn prepare(&self) -> io::Result<()> {
        // SAFETY: 引数を取らない
        unsafe { ioctl::ioctl(&self.0, NoArg::<PREPARE>::new())? };
        Ok(())
    }
}
