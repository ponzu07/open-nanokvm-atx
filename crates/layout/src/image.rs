//! 起動イメージの形。先頭の1024バイトのヘッダーに、圧縮したデータが続く。
//!
//! 形は純正のSPLが決めている。純正のイメージも、ここから作るものも、この形をしている。

pub const HEADER: usize = 1024;

// ヘッダーを32bitの並びと見たときの位置と、そこに入る値
const SUM: usize = 0;
pub const MAGIC: (usize, u32) = (1, 0x5554_3322);
const FEATURES: usize = 2;
pub const LENGTH: usize = 3;
const DATA_SUM: usize = 5;
/// SPLも純正のツールも使わない欄。ここから作ったものの印を置く。
const MARK: (usize, u32) = (239, u32::from_le_bytes(*b"ONKA"));

/// データの合計を確かめさせる印。純正のイメージには、ほかの印も付いている。
const CHECK_DATA: u32 = 1 << 13;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Stock,
    Ours,
    /// このリポジトリの、印を付けていなかったころのもの。
    Old,
}

/// 圧縮したデータに付けるヘッダーを作る。
///
/// 署名の欄は空にする。SPLが署名を確かめるのは、ヒューズでその設定にしたチップだけ。
pub fn header(data: &[u8]) -> [u8; HEADER] {
    let mut words = [0; HEADER / 4];
    words[MAGIC.0] = MAGIC.1;
    words[FEATURES] = CHECK_DATA;
    words[LENGTH] = data.len() as u32;
    words[DATA_SUM] = sum(data);
    words[MARK.0] = MARK.1;
    words[SUM] = words[FEATURES..]
        .iter()
        .fold(0, |sum, word| sum.wrapping_add(*word));
    let mut header = [0; HEADER];
    for (bytes, word) in header.as_chunks_mut().0.iter_mut().zip(words) {
        *bytes = word.to_le_bytes();
    }
    header
}

/// ヘッダーが壊れていなければ、イメージの種類とデータの長さを返す。
pub fn describe(header: &[u8; HEADER]) -> Option<(Kind, u32)> {
    if word(header, MAGIC.0) != MAGIC.1 || word(header, SUM) != sum(&header[FEATURES * 4..]) {
        return None;
    }
    let kind = if word(header, MARK.0) == MARK.1 {
        Kind::Ours
    } else if word(header, FEATURES) == CHECK_DATA {
        Kind::Old
    } else {
        Kind::Stock
    };
    Some((kind, word(header, LENGTH)))
}

/// ヘッダーに続くデータが、書いたときのままか。SPLと同じく、確かめる印のないものは調べない。
pub fn data_is_whole(header: &[u8; HEADER], data: &[u8]) -> bool {
    word(header, FEATURES) & CHECK_DATA == 0 || word(header, DATA_SUM) == sum(data)
}

fn word(header: &[u8; HEADER], index: usize) -> u32 {
    u32::from_le_bytes(header.as_chunks().0[index])
}

/// 32bitごとの和。SPLと同じく、余った端数は数えない。
fn sum(data: &[u8]) -> u32 {
    let words = data.as_chunks().0.iter();
    words.fold(0, |sum, word| sum.wrapping_add(u32::from_le_bytes(*word)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: [u8; 8] = [1, 0, 0, 0, 2, 0, 0, 0];

    #[test]
    fn header_is_what_the_first_stage_loader_reads() {
        let mark = 0x414b_4e4f;
        let header = header(&DATA);
        let words: [u32; 6] = core::array::from_fn(|index| word(&header, index));
        assert_eq!(words, [0x2000 + 8 + 3 + mark, 0x5554_3322, 0x2000, 8, 0, 3]);
        assert_eq!(header[0x3bc..0x3c0], *b"ONKA");
        // 和はあふれてもよい
        assert_eq!(
            word(&super::header(&[1, 0, 0, 0, 255, 255, 255, 255]), DATA_SUM),
            0
        );
    }

    #[test]
    fn images_are_told_apart() {
        let ours = header(&DATA);
        assert_eq!(describe(&ours), Some((Kind::Ours, 8)));
        assert!(data_is_whole(&ours, &DATA));
        assert!(!data_is_whole(&ours, &[1, 0, 0, 0, 3, 0, 0, 0]));

        let without_mark = |features: u32| {
            let mut header = ours;
            header[MARK.0 * 4..][..4].fill(0);
            header[FEATURES * 4..][..4].copy_from_slice(&features.to_le_bytes());
            let sum = sum(&header[FEATURES * 4..]);
            header[..4].copy_from_slice(&sum.to_le_bytes());
            header
        };
        assert_eq!(describe(&without_mark(0x0054_fafe)), Some((Kind::Stock, 8)));
        assert_eq!(describe(&without_mark(0x2000)), Some((Kind::Old, 8)));
        assert!(!data_is_whole(&without_mark(0x0054_fafe), &[0; 8]));
        assert!(data_is_whole(&without_mark(0x0054_dafe), &[0; 8]));
    }

    #[test]
    fn a_damaged_header_is_refused() {
        for index in 0..HEADER {
            let mut header = header(&DATA);
            header[index] ^= 0x10;
            assert_eq!(describe(&header), None, "{index}");
        }
        assert_eq!(describe(&[0; HEADER]), None);
        assert_eq!(describe(&[!0; HEADER]), None);
    }
}
