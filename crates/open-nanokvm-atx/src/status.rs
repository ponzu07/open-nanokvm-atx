//! 見るだけのコマンド。

use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::FileExt,
    path::Path,
};

use anyhow::{Context, Result, ensure};
use layout::image::Kind;
use serde_json::{Value, json};

use crate::{flags::Slot, machine::Machine, machine::output};

/// カーネルとbootがログを残すメモリー。並びは、カーネルのpersistent_ramと同じ。
const LOG: u64 = 0x480d_8000;
const LOG_SIZE: usize = 64 * 1024;
const LOG_MAGIC: u32 = 0x4347_4244;

impl Machine {
    pub fn print_status(&self, json: bool) -> Result<()> {
        if json {
            println!("{}", self.status_for_server()?);
        } else {
            println!("{}", self.status()?);
        }
        Ok(())
    }

    /// 公式のサーバーが読む。形を変えるときは、server/service/application/update_system.goも合わせる。
    pub fn status_for_server(&self) -> Result<Value> {
        let releases = self
            .records()?
            .into_iter()
            .flatten()
            .map(|record| json!({"version": record.version(), "confirmed": record.number > 0}));
        Ok(json!({"running": self.running, "releases": releases.collect::<Value>()}))
    }

    pub fn status(&self) -> Result<String> {
        const STOCK: &str = "純正のシステム";
        let running = self.running.as_deref().unwrap_or(STOCK);
        let mut lines = vec![format!("動いているもの: {running} ({:?}側)", self.slot()?)];
        let records = self.records()?;
        for record in records.iter().flatten() {
            let proven = if record.number > 0 {
                ""
            } else {
                " (まだログインがない)"
            };
            lines.push(format!("入っているリリース: {}{proven}", record.version()));
        }
        let is_installed = self.tf_a(Slot::A)? == Some(Kind::Ours);
        let usual = self.usual()?.filter(|_| is_installed);
        let usual = usual.as_ref().map_or(STOCK, |(_, record)| record.version());
        lines.push(format!("電源を入れると起動するもの: {usual}"));
        if self.next()?.is_some() {
            lines.push("再起動を待っている".into());
        }
        Ok(lines.join("\n"))
    }

    pub fn inspect(&self, package: &Path) -> Result<()> {
        let package = self.open_package(package, false)?;
        let size = package.expanded()?;
        println!(
            "{}",
            json!({"version": package.version, "expandedBytes": size})
        );
        Ok(())
    }

    pub fn print_log(&self) -> Result<()> {
        let log = if self.running.is_some() {
            // systemd-pstoreが、起動のたびに後ろの場所へ移す
            let places = ["/sys/fs/pstore", "/var/lib/systemd/pstore"];
            let files = places.map(|place| self.path(place).join("console-ramoops-0"));
            let file = files.iter().find(|file| file.exists());
            let file = file.context("ログがない。電源を切ると消える")?;
            print!(
                "{}に読んだもの\n\n",
                output(self.command("date").arg("-r").arg(file))?.trim()
            );
            fs::read(file)?
        } else {
            let mut memory = vec![0; LOG_SIZE];
            File::open(self.path("/dev/mem"))?.read_exact_at(&mut memory, LOG)?;
            unroll(&memory)?
        };
        let text = String::from_utf8_lossy(&log);
        let text = text.replace(|c: char| c.is_control() && !matches!(c, '\n' | '\t'), "");
        Ok(io::stdout().write_all(text.as_bytes())?)
    }
}

/// 終わりまで書くと先頭に戻るログを、古い順に直す。
fn unroll(memory: &[u8]) -> Result<Vec<u8>> {
    let word = |index: usize| {
        memory
            .as_chunks()
            .0
            .get(index)
            .map_or(0, |it| u32::from_le_bytes(*it))
    };
    let (end, size) = (word(1) as usize, word(2) as usize);
    let data = memory.get(12..).unwrap_or_default();
    ensure!(
        word(0) == LOG_MAGIC && size <= data.len() && end <= size,
        "ログがない。電源を切ると消える"
    );
    Ok([&data[end..size], &data[..end]].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_starts_with_its_oldest_byte() {
        let log = |end: u32, size: u32, data: &[u8]| {
            let words = [LOG_MAGIC, end, size].map(u32::to_le_bytes);
            unroll(&[words.as_flattened(), data].concat())
        };
        assert_eq!(log(3, 3, b"abc\0\0").unwrap(), b"abc");
        assert_eq!(log(2, 5, b"deabc").unwrap(), b"abcde");
        assert_eq!(log(0, 5, b"abcde").unwrap(), b"abcde");
        assert!(log(6, 6, b"abcde").is_err());
        assert!(log(4, 3, b"abcde").is_err());
        assert!(unroll(&[0; 32]).is_err());
    }
}
