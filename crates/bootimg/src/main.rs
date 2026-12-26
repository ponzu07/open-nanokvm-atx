//! 起動に使うプログラムとデバイスツリーを、SPLとbootが読める形にする。
//!
//! 使い方: bootimg 入力 出力

mod axgzip;

use std::{env, fs};

use anyhow::{Context, Result, ensure};
use layout::image;

/// 圧縮したデータがこれより小さいと、SPLは展開する回路に渡す長さを間違え、末尾が壊れる。
const MIN_DATA: usize = 8 * 1024 + 16;

fn main() -> Result<()> {
    let mut arguments = env::args_os().skip(1);
    let input = arguments.next().context("入力がない")?;
    let output = arguments.next().context("出力がない")?;
    let data = fs::read(&input).with_context(|| input.display().to_string())?;
    ensure!(!data.is_empty(), "{}: 空のファイル", input.display());
    let data = compress(data);
    let image = [&image::header(&data)[..], &data].concat();
    fs::write(&output, image).with_context(|| output.display().to_string())
}

/// 後ろに足したデータは、どのプログラムも読まない。
fn compress(mut data: Vec<u8>) -> Vec<u8> {
    let mut compressed = axgzip::compress(&data);
    while compressed.len() < MIN_DATA {
        data.extend(&compressed); // 圧縮した結果は、それ以上ほとんど縮まない
        compressed = axgzip::compress(&data);
    }
    compressed
}

#[cfg(test)]
mod tests {
    use super::{MIN_DATA, compress};

    #[test]
    fn small_data_is_extended() {
        assert!(compress(vec![1; 5000]).len() >= MIN_DATA);
    }
}
