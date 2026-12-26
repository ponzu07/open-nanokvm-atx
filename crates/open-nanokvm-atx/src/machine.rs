//! 本体への入り口。ほかのところは、本体のファイルとレジスターに、ここを通して触る。

use std::{
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
#[cfg(not(test))]
use rustix::fs::syncfs;

#[cfg(test)] // 本物は遅い
use crate::tests::unit::syncfs;
use crate::{
    flags::{Flags, Lines, Next, Slot},
    memory::Memory,
};

/// 再起動で消えるもの。releaseはinitが、ほかはこのプログラムが作る。
pub const RUN: &str = "/run/open-nanokvm-atx";
/// 純正のルートの中で、このリポジトリのものをすべて置く場所。
pub const HOME: &str = "/open-nanokvm-atx";
/// 純正とこのリポジトリのカーネルが、起動の引数で受け取る区画の並び。
const PARTITIONS: &str = "mmcblk0:768K(spl),512K(ddrinit),256K(atf),256K(atf_b),1536K(uboot),1536K(uboot_b),1M(env),6M(logo),6M(logo_b),1M(optee),1M(optee_b),1M(dtb),1M(dtb_b),64M(kernel),64M(kernel_b),";

pub struct Machine {
    /// 本体では/。テストでは、本体をまねたディレクトリ。
    root: PathBuf,
    pub flags: Box<dyn Flags>,
    /// 動いているリリースの版。純正のシステムならない。
    pub running: Option<String>,
}

impl Machine {
    pub fn open() -> Result<Self> {
        let mut machine = Self::at(Path::new("/"), Box::new(Lines))?;
        ensure!(
            machine.text("/proc/cmdline")?.contains(PARTITIONS),
            "NanoKVM-Pro ATXではないか、区画の並びが違う"
        );
        if machine.running.is_none() {
            machine.flags = Box::new(Memory::open(Path::new("/dev/mem"))?);
        }
        Ok(machine)
    }

    pub fn at(root: &Path, flags: Box<dyn Flags>) -> Result<Self> {
        let link = root.join("run/open-nanokvm-atx/release");
        let running = match fs::read_link(&link) {
            Ok(release) => {
                let version = release
                    .file_name()
                    .context("リリースへのリンクがおかしい")?;
                Some(version.to_string_lossy().into_owned())
            }
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error).with_context(|| link.display().to_string()),
        };
        Ok(Self {
            root: root.into(),
            flags,
            running,
        })
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    /// このリポジトリのルートの中の場所。純正のシステムからも、同じ名前で使える。
    pub fn inner(&self, path: &str) -> PathBuf {
        match self.running {
            Some(_) => self.path(path),
            None => self.path(&format!("{HOME}/root{path}")),
        }
    }

    pub fn text(&self, path: &str) -> Result<String> {
        fs::read_to_string(self.path(path)).with_context(|| path.to_owned())
    }

    pub fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command.current_dir(&self.root);
        #[cfg(test)] // 本体を変えるプログラムは、見せかけのものに差し替える
        command.env("PATH", format!("{}:/usr/bin", self.path("/test").display()));
        command
    }

    /// 本体を変えるコマンドを、同時に1つだけ動かす。再起動を待つ間は、もう動かさない。
    pub fn lock(&self) -> Result<File> {
        fs::create_dir_all(self.path(RUN))?;
        let lock = File::create(self.path(RUN).join("lock"))?;
        if lock.try_lock().is_err() {
            eprintln!("ほかのコマンドが終わるのを待つ");
            lock.lock()?;
        }
        ensure!(self.next()?.is_none(), "再起動を待っている。先に再起動する");
        Ok(lock)
    }

    /// 次の再起動で起動するものを決める。このリポジトリのシステムでは、止まるときに
    /// `guard stop`がレジスターに書く。
    pub fn leave_for(&self, next: Next) -> Result<()> {
        if self.running.is_none() {
            self.set_next(next)?;
        }
        let trial = if next.trial { " trial" } else { "" };
        let text = format!("{:?}{trial}", next.slot);
        fs::write(self.path(RUN).join("next"), text).context("next")
    }

    pub fn next(&self) -> Result<Option<Next>> {
        let text = match fs::read_to_string(self.path(RUN).join("next")) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            text => text.context("next")?,
        };
        let slot = if text.starts_with('B') {
            Slot::B
        } else {
            Slot::A
        };
        let trial = text.ends_with("trial");
        Ok(Some(Next { slot, trial }))
    }

    pub fn restart(&self) -> Result<()> {
        output(self.command("systemctl").arg("reboot")).map(drop)
    }
}

/// 終わるまで待ち、出力を返す。
pub fn output(command: &mut Command) -> Result<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .stdin(Stdio::null())
        .output()
        .with_context(|| program.clone())?;
    let error = String::from_utf8_lossy(&output.stderr);
    ensure!(output.status.success(), "{program}: {}", error.trim());
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 作り終えたものに、本来の名前を付ける。電源が切れても、その名前で作りかけのものが残ることはない。
pub fn publish(made: &Path, name: &Path) -> Result<()> {
    let directory = File::open(made.parent().context("ディレクトリがない")?)?;
    syncfs(&directory)?;
    #[cfg(test)]
    crate::tests::unit::step();
    fs::rename(made, name).with_context(|| name.display().to_string())?;
    Ok(syncfs(&directory)?)
}

/// 作りかけのもの。本来の名前を付けないまま終わったら、失敗したときも残さない。
pub struct Unfinished(pub PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = delete(&self.0);
    }
}

/// なければ何もしない。
pub fn delete(path: &Path) -> Result<()> {
    #[cfg(test)]
    crate::tests::unit::deleting(path);
    let result = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result.with_context(|| path.display().to_string()),
    }
}
