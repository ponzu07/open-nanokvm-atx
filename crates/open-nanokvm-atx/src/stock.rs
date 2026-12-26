//! 純正のシステムとの関わり。入れてよい本体かを確かめ、設定を引き継ぐ。

use std::{
    fs::{self, File},
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use layout::image::Kind;

use crate::{
    flags::Slot,
    machine::{HOME, Machine, Unfinished, delete, output, publish},
    package::Package,
    release::{AREA, partition},
};

/// 展開しているか、消している途中のルート。使えるものと取り違えないように、名前を分ける。
const PART: &str = "root.part";
/// 純正の側に置く、このプログラム。
pub const PROGRAM: &str = "/open-nanokvm-atx/open-nanokvm-atx";
const BOARD: &str = "/proc/lt6911_info/version";

/// 試すときに写すもの。ほかの設定は、起動のたびに分け合う(docs/architecture.md)。
const SETTINGS: [&str; 7] = [
    "etc/systemd/system.conf.d",
    "etc/systemd/journald.conf.d",
    "usr/bin/tailscale",
    "usr/sbin/tailscaled",
    "etc/default/tailscaled",
    "etc/systemd/system/tailscaled.service",
    "etc/systemd/system/tailscaled.service.d",
];

/// 純正で有効なら、こちらでも有効にするサービス。
const SERVICES: [&str; 4] = [
    "/usr/lib/systemd/system/ssh.service",
    "/usr/lib/systemd/system/avahi-daemon.service",
    "/etc/systemd/system/tailscaled.service",
    "/usr/local/lib/systemd/system/kvm-sleep.service",
];

impl Machine {
    /// 試してよい本体か。何かを書く前に、分かることはすべて確かめる。
    pub fn check_stock(&self) -> Result<()> {
        ensure!(self.running.is_none(), "純正のシステムで動かす");
        self.check_board()?;
        self.check_old_firmware()?;
        match self.tf_a(Slot::A)? {
            Some(Kind::Stock) => {}
            Some(_) => bail!("もう入っている。起動するにはinstall、入れ替えるにはupdateを動かす"),
            None => bail!("A側のTF-Aが壊れている。電源を切らずに、removeで直す"),
        }
        // removeは、B側のTF-Aを、A側と同じものに戻す
        let [a, b] = [self.image(3)?, self.image(4)?];
        ensure!(
            a == b || b.is_none_or(|b| b.kind != Kind::Stock),
            "純正のp3とp4の中身が違う。取り除いたときに、元に戻せない"
        );
        self.check_pairs()?;
        self.check_areas()?;
        for file in [
            "/etc/fstab2",
            "/etc/need_expand_rootfs",
            "/boot/check_resize2fs",
        ] {
            ensure!(
                !self.path(file).exists(),
                "純正の最初の準備が終わっていない: {file}"
            );
        }
        self.check_mounts()?;
        if !self.inner("").exists() {
            self.need_space(2 << 30)?;
        }
        let carrier = self.text("/sys/class/net/eth0/carrier");
        ensure!(
            carrier.is_ok_and(|carrier| carrier.trim() == "1"),
            "LANにつながっていない。つながらないと、試すときにログインできない"
        );
        Ok(())
    }

    fn check_board(&self) -> Result<()> {
        let bridge = self.text("/proc/lt6911_info/chip_id").unwrap_or_default();
        let board = self.text(BOARD).unwrap_or_default();
        let saved = self.text(&format!("{HOME}/board")).unwrap_or_default();
        ensure!(
            bridge.trim() == "lt6911uxc"
                && [board, saved].iter().any(|name| name.contains("(ATX-")),
            "ATX(PCIe)の、変換チップがLT6911UXCの本体だけに使える"
        );
        let command_line = self.text("/proc/cmdline")?;
        ensure!(
            command_line.contains("root=/dev/mmcblk0p17 "),
            "eMMCから起動してやり直す"
        );
        Ok(())
    }

    /// RAMだけで動いていた前の版は、片側の4つの区画を書き換えている。
    pub fn check_old_firmware(&self) -> Result<()> {
        for partition in [3, 4, 5, 6, 12, 13, 14, 15] {
            let image = self.image(partition)?;
            ensure!(
                image.is_none_or(|image| image.kind != Kind::Old),
                "前の版が入っている。先に、前の版のinstall.sh removeで取り除く"
            );
        }
        Ok(())
    }

    /// TF-Aのほかは、どちらの側からも同じ純正のものが起動するか。
    pub fn check_pairs(&self) -> Result<()> {
        for (first, second) in [(5, 6), (10, 11), (12, 13), (14, 15)] {
            let image = self.image(first)?;
            let is_stock = image
                .as_ref()
                .is_some_and(|image| image.kind == Kind::Stock);
            ensure!(
                is_stock && image == self.image(second)?,
                "純正のp{first}とp{second}の中身が違う。先に、純正のシステムを更新する"
            );
        }
        Ok(())
    }

    /// リリースの置き場所が、空いているか、前に使ったままか。
    fn check_areas(&self) -> Result<()> {
        for area in 0..2 {
            let partition = partition(area);
            let kernel = self.image(partition)?.map_or(0, |image| image.bytes.len());
            let is_blank = || {
                let half = self.read(partition, AREA, AREA as usize)?;
                anyhow::Ok(half.iter().all(|byte| matches!(byte, 0 | 0xff)))
            };
            ensure!(
                kernel as u64 <= AREA && (self.is_area_ours(area)? || is_blank()?),
                "p{partition}の後ろ半分が空いていない"
            );
        }
        Ok(())
    }

    /// 消すものの中に、よそのディレクトリがつながっていないか。
    pub fn check_mounts(&self) -> Result<()> {
        let mounts = self.text("/proc/self/mounts")?;
        let mut places = mounts.lines().filter_map(|line| line.split(' ').nth(1));
        ensure!(
            !places.any(|place| place.starts_with(HOME)),
            "{HOME}の下にマウントがある。外してからやり直す"
        );
        Ok(())
    }

    /// このリポジトリのシステムのルートの中で、プログラムを動かす。
    pub fn inside(&self, program: &str) -> Command {
        if self.running.is_some() {
            return self.command(program);
        }
        // ここでのマウントは、ほかからは見えず、プログラムが終わると消える
        let enter = "mount --bind /dev \"$0/dev\" && mount -t proc proc \"$0/proc\" && exec chroot \"$0\" \"$@\"";
        let mut command = self.command("unshare");
        command.args(["--mount", "sh", "-c", enter]);
        command.arg(self.inner("/")).arg(program);
        command
    }

    /// Debianのルートを用意する。前に試したときのものがあれば、入れたものや変えた設定ごと使う。
    pub fn prepare_root(&self, package: &Package, archive: Option<&Path>) -> Result<()> {
        let root = self.inner("");
        if root.exists() {
            println!("前に展開したDebianを、そのまま使う。新しくするには、先にremoveを動かす");
            return self.copy_settings(&root);
        }
        self.unpack_root(package, archive, &root)
    }

    fn unpack_root(&self, package: &Package, archive: Option<&Path>, root: &Path) -> Result<()> {
        let [download, new] =
            ["root.tar.xz", PART].map(|name| Unfinished(root.with_file_name(name)));
        // パッケージの署名が、ルートの中身も保証する
        let listed = package.member("root.sha256")?;
        let (hash, name) = listed.trim_end().split_once("  ").context("root.sha256")?;
        let archive = match archive {
            Some(archive) => archive
                .canonicalize()
                .context(archive.display().to_string())?,
            None => {
                self.download(name, &download.0)?;
                download.0.clone()
            }
        };
        let actual = output(self.command("sha256sum").arg(&archive))?;
        ensure!(
            actual.split(' ').next() == Some(hash),
            "ルートが、パッケージに書いてある{name}と違う"
        );

        println!("ルートを展開する");
        delete(&new.0)?;
        fs::create_dir(&new.0)?;
        let mut tar = self.command("tar");
        tar.args([
            "--numeric-owner",
            "--xattrs",
            "--xattrs-include=security.capability",
        ]);
        output(tar.arg("-xJf").arg(&archive).arg("-C").arg(&new.0))?;
        self.copy_settings(&new.0)?;
        publish(&new.0, root)
    }

    pub fn delete_root(&self) -> Result<()> {
        let root = self.inner("");
        let part = root.with_file_name(PART);
        delete(&part)?;
        if root.exists() {
            publish(&root, &part)?;
        }
        delete(&part)
    }

    fn copy_settings(&self, root: &Path) -> Result<()> {
        for path in SETTINGS.iter().filter(|path| self.path(path).exists()) {
            // 前に試したときのあとで、こちらで変えたものは残す
            let mut copy = self.command("cp");
            output(copy.args(["-au", "--parents", path]).arg(root))?;
        }
        let wants = "etc/systemd/system/multi-user.target.wants";
        for unit in SERVICES {
            let name = unit.rsplit('/').next().unwrap_or_default();
            let link = root.join(wants).join(name);
            if self.path(wants).join(name).is_symlink() && !link.is_symlink() {
                symlink(unit, link).with_context(|| name.to_owned())?;
            }
        }
        // 純正はinitramfsの中でMACアドレスを決める。変わると、DHCPで配られるアドレスも変わる
        let address = self.text("/sys/class/net/eth0/address")?;
        let link = format!(
            "[Match]\nOriginalName=eth0\n\n[Link]\nMACAddress={}\n",
            address.trim()
        );
        fs::write(root.join("etc/systemd/network/10-eth0.link"), link).context("10-eth0.link")?;
        // 時計用の電池がない。最初の起動の時刻は、このファイルの時刻から始まる
        File::create(root.join("usr/lib/clock-epoch"))?;
        Ok(())
    }

    /// 基板の名前は、EDIDの書き込みに失敗すると消えることがある。純正は、これで機種を見分ける。
    pub fn save_board(&self) -> Result<()> {
        let board = self.text(BOARD)?;
        if !board.trim().is_empty() {
            fs::write(self.path(HOME).join("board"), board)?;
        }
        Ok(())
    }

    pub fn restore_board(&self) -> Result<()> {
        let Ok(saved) = fs::read_to_string(self.path(HOME).join("board")) else {
            return Ok(());
        };
        match self.text(BOARD) {
            Ok(board) if !board.trim().is_empty() => {}
            Ok(_) => fs::write(self.path(BOARD), saved).context("基板の名前を書き戻せない")?,
            Err(_) => println!(
                "HDMIの変換チップのドライバーがないので、基板の名前を確かめられない。消えていたら、{BOARD}に{}を書く",
                saved.trim()
            ),
        }
        Ok(())
    }

    /// 純正のシステムが動いているときに使うプログラム。
    pub fn save_program(&self, program: &Path) -> Result<()> {
        let saved = self.path(PROGRAM);
        let new = Unfinished(saved.with_extension("new"));
        fs::copy(program, &new.0).with_context(|| program.display().to_string())?;
        publish(&new.0, &saved)
    }

    /// `save_program`で置いたものは、試したときのまま。入れて更新したあとは、代わりにこれを動かす。
    pub fn newer_program(&self, running: &Path) -> Result<Option<PathBuf>> {
        if running != self.path(PROGRAM) || self.tf_a(Slot::A)? != Some(Kind::Ours) {
            return Ok(None);
        }
        let usual = self.usual()?;
        let program = usual.map(|(_, record)| self.program_of(record.version()));
        Ok(program.filter(|program| program.exists()))
    }

    pub fn program_of(&self, version: &str) -> PathBuf {
        self.releases().join(version).join("bin/open-nanokvm-atx")
    }
}
