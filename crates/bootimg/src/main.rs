//! カーネルとデバイスツリーを、純正のU-Bootが起動できる形にする。
//!
//! 使い方: bootimg 入力 出力

mod axgzip;

use std::{env, fs};

use anyhow::{Context, Result, ensure};

/// U-Bootのsecureboot.hにあるimg_headerの大きさ。
const HEADER_SIZE: usize = 1024;
/// 圧縮したデータがこれより小さいと、U-Bootは展開する回路に渡す長さを間違え、末尾が壊れる。
const MIN_PAYLOAD: usize = 8 * 1024 + 16;

fn main() -> Result<()> {
    let mut arguments = env::args_os().skip(1);
    let input = arguments.next().context("入力がない")?;
    let output = arguments.next().context("出力がない")?;
    let data = fs::read(&input).with_context(|| input.display().to_string())?;
    ensure!(!data.is_empty(), "{}: 空のファイル", input.display());
    let payload = compress(data);
    let image = [header(&payload).as_flattened(), &payload].concat();
    fs::write(&output, image).with_context(|| output.display().to_string())
}

/// カーネルもデバイスツリーも自分の長さを持つので、後ろに足したデータは読まれない。
fn compress(mut data: Vec<u8>) -> Vec<u8> {
    let mut payload = axgzip::compress(&data);
    while payload.len() < MIN_PAYLOAD {
        data.extend(&payload); // 圧縮した結果は、それ以上ほとんど縮まない
        payload = axgzip::compress(&data);
    }
    payload
}

/// 署名の欄は空にする。U-Bootが署名を確かめるのは、ヒューズでその設定にしたチップだけ。
fn header(payload: &[u8]) -> [[u8; 4]; HEADER_SIZE / 4] {
    let mut words = [0; HEADER_SIZE / 4];
    words[1] = 0x5554_3322;
    words[2] = 1 << 13; // ペイロードの合計を確かめさせる
    words[3] = payload.len() as u32;
    words[5] = sum(payload
        .as_chunks()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word)));
    words[0] = sum(words[2..].iter().copied());
    words.map(u32::to_le_bytes)
}

fn sum(words: impl Iterator<Item = u32>) -> u32 {
    words.fold(0, u32::wrapping_add)
}

#[cfg(test)]
mod tests {
    use super::{MIN_PAYLOAD, compress, header};

    #[test]
    fn small_data_is_extended() {
        assert!(compress(vec![1; 5000]).len() >= MIN_PAYLOAD);
    }

    #[test]
    fn header_describes_the_payload() {
        let words = header(&[1, 0, 0, 0, 255, 255, 255, 255]).map(u32::from_le_bytes);
        assert_eq!(words[..6], [0x2000 + 8, 0x5554_3322, 0x2000, 8, 0, 0]);
        let words = header(&[1, 0, 0, 0, 2, 0, 0, 0]).map(u32::from_le_bytes);
        assert_eq!(words[..6], [0x2000 + 8 + 3, 0x5554_3322, 0x2000, 8, 0, 3]);
    }
}
