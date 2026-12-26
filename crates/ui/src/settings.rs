//! /etc/kvm/kvm_ui.toml。純正の画面のプログラムと同じファイルなので、知らない項目には触れない。

use std::{
    fs::{self, File},
    io::{self, ErrorKind},
    os::unix::fs::{FileExt, MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use toml_edit::{DocumentMut, Item, Table, Value};

pub const FILE: &str = "/etc/kvm/kvm_ui.toml";

#[derive(Default)]
pub struct Settings {
    path: PathBuf,
    document: DocumentMut,
}

/// 画面の側が使う設定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oled {
    /// パネルが逆さに付いている。
    pub turned: bool,
    /// 操作がないときに消えるまでの長さ。0なら消えない。
    pub sleep: Duration,
}

impl Settings {
    /// 読めなければ、理由を記録して、初期値で動く。
    pub fn load(path: &Path) -> Self {
        Self::read(path).unwrap_or_else(|error| {
            eprintln!("settings: {error:#}");
            Self {
                path: path.into(),
                ..Self::default()
            }
        })
    }

    fn read(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
            text => text,
        };
        let name = || path.display().to_string();
        Ok(Self {
            path: path.into(),
            document: text.with_context(name)?.parse().with_context(name)?,
        })
    }

    fn value(&self, table: &str, key: &str) -> Option<&Value> {
        self.document.get(table)?.get(key)?.as_value()
    }

    pub fn flag(&self, table: &str, key: &str) -> Option<bool> {
        self.value(table, key)?.as_bool()
    }

    pub fn number(&self, table: &str, key: &str) -> Option<u32> {
        self.value(table, key)?.as_integer()?.try_into().ok()
    }

    pub fn text(&self, table: &str, key: &str) -> Option<&str> {
        self.value(table, key)?.as_str()
    }

    pub fn oled(&self) -> Oled {
        Oled {
            turned: self.flag("oled", "dir").unwrap_or(true),
            // 純正は、書いていなければ消さない。焼き付かないように、こちらは消す
            sleep: Duration::from_secs(self.number("oled", "sleep").unwrap_or(3600).into()),
        }
    }

    /// 読み直してから変える。ほかで変えられた項目を戻さず、壊れて読めない中身も消さない。
    pub fn change<const N: usize>(
        &mut self,
        table: &str,
        values: [(&str, Value); N],
    ) -> Result<()> {
        let mut new = Self::read(&self.path)?;
        let entry = new.document.entry(table).or_insert(Table::new().into());
        let entry = entry
            .as_table_like_mut()
            .with_context(|| format!("[{table}]が表ではない"))?;
        for (key, value) in values {
            entry.insert(key, Item::Value(value));
        }
        let text = format!("{}\n", new.document.to_string().trim_end());
        let name = self.path.display();
        rewrite(&self.path, text.into()).with_context(|| name.to_string())?;
        ensure!(!self.replaced(), "{name}: 別のファイルに替わっていた");
        *self = new;
        Ok(())
    }

    /// エディターや`sed -i`は、別のファイルを作って置き換える。
    /// ユニットには1つのファイルだけを見せているので、中からは、消えた古い方しか見えない。
    pub fn replaced(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|file| file.nlink() == 0)
    }
}

/// /etc/kvmにはパスワードや証明書もあり、置き換えの権限は持たないので、その場で書く。
/// 途中で電源が切れても読めるように、先に改行で伸ばし、中身は同じ長さで書く。短くはしない。
fn rewrite(path: &Path, mut text: Vec<u8>) -> io::Result<()> {
    let file = File::options().write(true).open(path)?;
    let old = file.metadata()?.len();
    text.resize(text.len().max(old as usize), b'\n');
    file.write_all_at(&b"\n".repeat(text.len() - old as usize), old)?;
    file.sync_all()?;
    file.write_all_at(&text, 0)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use std::{env, os::fd::AsRawFd, process};

    use super::*;

    fn stored(name: &str, text: &str) -> PathBuf {
        let path = env::temp_dir().join(format!("nanokvm-ui-{name}-{}", process::id()));
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn missing_keys_have_defaults() {
        let default = Oled {
            turned: true,
            sleep: Duration::from_secs(3600),
        };
        for text in ["", "[oled]", "[oled]\ndir = 1\nsleep = 'x'", "oled = 5"] {
            let path = stored("missing", text);
            assert_eq!(Settings::load(&path).oled(), default, "{text}");
            fs::remove_file(&path).unwrap();
            assert_eq!(Settings::load(&path).oled(), default);
        }
    }

    #[test]
    fn other_keys_and_comments_survive() {
        let path = stored(
            "other",
            "# x\na = [1, 2] # y\n[time]\nformat = 'a long value'\n[z.'あ']\nb = 0x1F\n",
        );
        let mut settings = Settings::load(&path);
        settings.change("time", [("format", "24h".into())]).unwrap();
        let expected = "# x\na = [1, 2] # y\n[time]\nformat = \"24h\"\n[z.'あ']\nb = 0x1F";
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.trim_end(), expected);

        settings.change("oled", [("sleep", 15.into())]).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, format!("{expected}\n\n[oled]\nsleep = 15\n"));
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_broken_file_is_left_alone() {
        let broken = "[oled]\nsleep = \n[wifi]\nx = 1\n";
        let path = stored("broken", broken);
        let mut settings = Settings::load(&path);
        settings.change("oled", [("sleep", 15.into())]).unwrap_err();
        assert_eq!(settings.oled().sleep.as_secs(), 3600);
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_change_in_a_replaced_file_is_an_error() {
        let path = stored("replaced", "[oled]\nsleep = 15\n");
        // ユニットの中と同じく、消えたファイルが、同じ場所に見え続ける
        let file = File::open(&path).unwrap();
        let seen = format!("/proc/self/fd/{}", file.as_raw_fd());
        let mut settings = Settings::load(Path::new(&seen));
        settings.change("oled", [("sleep", 30.into())]).unwrap();
        assert!(!settings.replaced());
        fs::remove_file(&path).unwrap();
        settings.change("oled", [("sleep", 60.into())]).unwrap_err();
        assert!(settings.replaced());
    }

    #[test]
    fn a_change_made_by_hand_is_not_undone() {
        let path = stored("hand", "[oled]\nsleep = 15\n");
        let mut settings = Settings::load(&path);
        fs::write(&path, "[oled]\nsleep = 15\ndir = false\n").unwrap();
        settings.change("oled", [("sleep", 30.into())]).unwrap();
        assert!(!settings.oled().turned);
        fs::remove_file(&path).unwrap();
    }
}
