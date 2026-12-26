//! USBでつながるPCに見せる機器(キーボード、マウス、ドライブ、ネットワーク、マイク)を用意する。
//!
//! 見張り(guard)のほかは、仕事を終えたら戻る。何を見せるかは/bootに置かれたファイルで決まり、
//! 今の状態はカーネルが持っているので、覚えておくことがない。
//! サーバーは、純正と同じ場所にあるスクリプトからこれを呼ぶ。

mod disk;
mod gadget;
mod guard;
mod hid;
mod network;

use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            net::UnixDatagram,
        },
    },
    path::PathBuf,
    process::{Command, ExitCode},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::{fs::Mode, process::umask};

const USAGE: &str =
    "使い方: usbdev start|stop|restart|hid-only|role|guard、usbdev disk start|stop|restart|remove";

/// キーボードとマウスは使えるが、頼まれた機能の一部を外した。
const INCOMPLETE: u8 = 3;

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let root = Root::new("/");
    match run(&root, &arguments) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(INCOMPLETE),
        Err(error) => {
            root.note(&format!("{error:#}"));
            ExitCode::FAILURE
        }
    }
}

/// 頼まれた機能の一部を外したら、falseを返す。
fn run(root: &Root, arguments: &[&str]) -> Result<bool> {
    // 呼んだ側の設定によらず、systemd-networkdが読めるファイルを作る
    umask(Mode::from_raw_mode(0o022));
    if arguments == ["guard"] {
        guard::run(root);
    }

    let _lock = lock()?;
    match arguments {
        ["start" | "restart"] => gadget::start(root, false),
        ["hid-only"] => gadget::start(root, true),
        ["stop"] => gadget::stop(root).map(|()| true),
        // 純正と同じように受け付けるが、この本体のUSBはPCにつなぐ専用で、切り替える先がない
        ["role", ..] => Ok(true),
        ["disk", verb] => disk::run(root, verb).map(|()| true),
        _ => bail!(USAGE),
    }
}

/// 2人が同時に操作しても、順番に行う。返したファイルを閉じるまで、ほかは待つ。
pub fn lock() -> Result<File> {
    let file = File::options()
        .append(true)
        .create(true)
        .mode(0o600) // 開ける人は、ロックもできる
        .open("/run/usbdev.lock")
        .context("/run/usbdev.lock")?;
    file.lock()?;
    Ok(file)
}

/// ファイルの置き場所。試験では、本体の代わりに空のディレクトリーを使う。
pub struct Root(PathBuf);

impl Root {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.0.join(path.trim_start_matches('/'))
    }

    pub fn exists(&self, path: &str) -> bool {
        self.path(path).exists()
    }

    /// 利用者が書いた設定。中身がなければ、ファイルがないのと同じに扱う。
    pub fn setting(&self, path: &str) -> Option<String> {
        let text = String::from_utf8_lossy(&fs::read(self.path(path)).ok()?).into_owned();
        Some(text.trim_end().to_owned()).filter(|text| !text.is_empty())
    }

    /// 標準エラーと、システムの記録に残す。サーバーは、うまくいったときの出力を捨てる。
    pub fn note(&self, message: &str) {
        // eprintln!は、読む相手がいなくなっていると、パニックを起こす
        if stderr_is_journal() {
            let _ = writeln!(io::stderr(), "{message}");
            return;
        }
        let _ = writeln!(io::stderr(), "usbdev: {message}");
        let _ = UnixDatagram::unbound().and_then(|socket| {
            socket.set_nonblocking(true)?;
            let line = format!("<12>usbdev: {message}");
            socket.send_to(line.as_bytes(), self.path("/dev/log"))
        });
    }
}

/// systemdのサービスとして動いていれば、標準エラーがそのまま記録に残る。
fn stderr_is_journal() -> bool {
    let stderr = io::stderr().as_fd().try_clone_to_owned();
    let Ok(stderr) = stderr.and_then(|stderr| File::from(stderr).metadata()) else {
        return false;
    };
    env::var("JOURNAL_STREAM").is_ok_and(|id| id == format!("{}:{}", stderr.dev(), stderr.ino()))
}

/// ほかのプログラムに任せ、その出力を返す。失敗したら、エラーの出力を理由にする。
pub fn command(program: &str, arguments: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .with_context(|| program.to_owned())?;
    ensure!(
        output.status.success(),
        "{program}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_without_content_is_no_setting() {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::new(directory.path());
        assert_eq!(root.setting("/x"), None);
        for (content, expected) in [
            ("", None),
            (" \r\n", None),
            ("0x3346\r\n", Some("0x3346")),
            ("  a b\n\n", Some("  a b")),
        ] {
            fs::write(root.path("/x"), content).unwrap();
            assert_eq!(root.setting("/x").as_deref(), expected, "{content:?}");
        }
    }
}
