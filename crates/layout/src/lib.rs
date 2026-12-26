//! 起動に使うものの並びと決まり。bootimg、boot、コマンドが共有する。
//!
//! 純正のシステムは、カーネルの2つの区画(64MiBずつ)の先頭の9MiBほどしか使わない。
//! その後ろ半分の32MiBずつを、リリースのカーネルの置き場所にする。先頭の512バイトが、そのリリースの記録になる。

#![no_std]

pub mod image;

/// 置き場所の、区画の先頭からの位置。単位は、ここから下もすべて512バイト。
pub const AREA_START: u32 = 32768 * 2;
/// 置き場所の、eMMCの先頭からの位置。
pub const AREAS: [u32; 2] = [22272 * 2 + AREA_START, 87808 * 2 + AREA_START];
pub const AREA_SIZE: u32 = 32768 * 2;
/// 置き場所の先頭からの位置。
pub const DTB: u32 = 8;
pub const KERNEL: u32 = 1024;

/// 起動に使う側を決めるレジスター。書き込みは、立てるものと落とすもので分かれている。電源を切るまで残る。
pub const FLAGS: u32 = 0x0239_0024;
pub const FLAGS_SET: u32 = 0x0239_0028;
pub const FLAGS_CLEAR: u32 = 0x0239_002c;
// SPLと純正が使うビット
pub const SLOT_A: u32 = 1 << 2;
pub const SLOT_B: u32 = 1 << 3;
pub const A_OK: u32 = 1 << 4;
pub const B_OK: u32 = 1 << 5;
// 純正が使わないビット
/// 一度だけ、ふだん起動するものではないほうのリリースを起動させる。
pub const TRIAL: u32 = 1 << 28;
/// 電源を入れてから、bootが一度は動いた。
pub const STARTED: u32 = 1 << 29;

const MAGIC: [u8; 4] = *b"ONKA";
const VERSION: usize = 16;

/// 512バイト。32bitの並びとして読み書きする。
pub type Sector = [[u8; 4]; 128];

/// 記録を消すときに書くもの。記録としては読めないが、置き場所を使っていることは残る。
pub const ERASED: Sector = {
    let mut sector = [[0; 4]; 128];
    sector[0] = MAGIC;
    sector
};

/// 置き場所に書き終えたリリースの記録。
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// ログインのあった順の番号。まだない間は0。
    pub number: u32,
    version: [[u8; 4]; VERSION],
}

impl Record {
    pub fn new(number: u32, version: &str) -> Option<Self> {
        let mut words = [[0; 4]; VERSION];
        let bytes = words.as_flattened_mut().get_mut(..version.len())?;
        bytes.copy_from_slice(version.as_bytes());
        Some(Self {
            number,
            version: words,
        })
    }

    pub fn version(&self) -> &str {
        let mut parts = self.version.as_flattened().split(|&byte| byte == 0);
        str::from_utf8(parts.next().unwrap_or_default()).unwrap_or_default()
    }

    pub fn read(sector: &Sector) -> Option<Self> {
        let [magic, sum, number, ..] = *sector;
        (magic == MAGIC && sum == self::sum(sector)).then(|| Self {
            number: u32::from_le_bytes(number),
            version: core::array::from_fn(|index| sector[3 + index]),
        })
    }

    pub fn write(&self) -> Sector {
        let mut sector = [[0; 4]; 128];
        sector[0] = MAGIC;
        sector[2] = self.number.to_le_bytes();
        sector[3..3 + VERSION].copy_from_slice(&self.version);
        sector[1] = sum(&sector);
        sector
    }
}

fn sum(sector: &Sector) -> [u8; 4] {
    let mix = |sum: u32, word: &[u8; 4]| sum.rotate_left(1) ^ u32::from_le_bytes(*word);
    sector[2..].iter().fold(1, mix).to_le_bytes()
}

/// 起動する置き場所を選ぶ。ふだんは、最後にログインのあったもの。
/// 試すときは、その反対で、まだログインのないものか、1つ前のもの。
pub fn choose(records: &[Option<Record>; 2], trial: bool) -> Option<usize> {
    match records {
        [None, None] => None,
        [Some(_), None] => Some(0),
        [None, Some(_)] => Some(1),
        [Some(first), Some(second)] => Some(usize::from((first.number < second.number) != trial)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(numbers: [Option<u32>; 2]) -> [Option<Record>; 2] {
        numbers.map(|number| number.map(|number| Record::new(number, "1.0.0").unwrap()))
    }

    #[test]
    fn normal_start_takes_the_last_confirmed_release() {
        assert_eq!(choose(&records([Some(3), Some(4)]), false), Some(1));
        assert_eq!(choose(&records([Some(5), Some(4)]), false), Some(0));
        assert_eq!(choose(&records([Some(0), Some(1)]), false), Some(1));
        assert_eq!(choose(&records([Some(1), Some(0)]), false), Some(0));
    }

    #[test]
    fn trial_takes_the_other_one() {
        assert_eq!(choose(&records([Some(0), Some(1)]), true), Some(0));
        assert_eq!(choose(&records([Some(1), Some(0)]), true), Some(1));
        assert_eq!(choose(&records([Some(5), Some(4)]), true), Some(1));
    }

    #[test]
    fn a_single_release_is_always_taken() {
        for trial in [false, true] {
            assert_eq!(choose(&records([Some(0), None]), trial), Some(0));
            assert_eq!(choose(&records([None, Some(7)]), trial), Some(1));
            assert_eq!(choose(&records([None, None]), trial), None);
        }
    }

    #[test]
    fn a_record_survives_the_flash_and_a_damaged_one_is_ignored() {
        let record = Record::new(7, "1.12.3+20261226101500.0123abc").unwrap();
        let sector = record.write();
        assert_eq!(Record::read(&sector), Some(record.clone()));
        assert_eq!(record.version(), "1.12.3+20261226101500.0123abc");
        for index in 0..512 {
            for bit in 0..8 {
                let mut damaged = sector;
                damaged.as_flattened_mut()[index] ^= 1 << bit;
                assert_eq!(Record::read(&damaged), None, "{index} {bit}");
            }
        }
        assert_eq!(Record::read(&[[0; 4]; 128]), None);
        assert_eq!(Record::read(&[[!0; 4]; 128]), None);
        assert_eq!(Record::read(&ERASED), None);
    }

    #[test]
    fn a_version_is_kept_whole_or_refused() {
        let longest = [b'1'; 64];
        let longest = str::from_utf8(&longest).unwrap();
        assert_eq!(Record::new(1, longest).unwrap().version(), longest);
        assert!(Record::new(1, str::from_utf8(&[b'1'; 65]).unwrap()).is_none());
    }

    #[test]
    fn areas_are_the_second_halves_of_the_kernel_partitions() {
        // 768K, 512K, 256K*2, 1536K*2, 1M, 6M*2, 1M*2, 1M*2, 64M*2
        let first = (768 + 512 + 256 * 2 + 1536 * 2 + 1024 + 6144 * 2 + 1024 * 2 + 1024 * 2) * 2;
        let partition = 64 * 1024 * 2;
        assert_eq!(AREAS, [first + partition / 2, first + partition * 3 / 2]);
        assert_eq!((AREA_START, AREA_SIZE), (partition / 2, partition / 2));
    }
}
