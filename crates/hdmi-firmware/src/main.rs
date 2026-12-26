//! HDMIチップのソースを手元で作り、組み立てる。実機には接続しない。
mod asm;
mod receiver;

use anyhow::{Context, Result, bail};
use std::{env, fs, io::Write, os::unix::fs::OpenOptionsExt};

fn main() -> Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let [command, input, output] = args.as_slice() else {
        bail!("使い方: hdmi-firmware source|lt6911uxc|lt86102 入力 出力");
    };
    let data = match command.to_str() {
        Some("source") => receiver::source(&fs::read(input)?)?.into_bytes(),
        Some("lt6911uxc") => asm::assemble(&fs::read_to_string(input)?, receiver::SIZE)?,
        Some("lt86102") => asm::assemble(&fs::read_to_string(input)?, 0x10000)?,
        _ => bail!("source、lt6911uxc、lt86102のいずれかを指定する"),
    };
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(output)
        .with_context(|| format!("新しいファイルを作れない: {output:?}"))?;
    file.write_all(&data)?;
    Ok(())
}
