//! 利用者のコマンド。どの書き込みの途中で電源が切れても次に何かが起動する、という順に並べる。
//! 例外は、A側のTF-Aを書いている一瞬だけ(docs/boot.md)。

use std::{env, fs::DirBuilder, os::unix::fs::DirBuilderExt, path::Path};

use anyhow::{Context, Result, ensure};
use layout::image::Kind;

use crate::{
    flags::{Next, Slot},
    machine::{HOME, Machine, delete},
    package::Package,
    stock::PROGRAM,
};

impl Machine {
    /// 純正のシステムをA側に残したまま、B側から一度だけ起動する。
    pub fn try_out(
        &self,
        package: Option<&Path>,
        root: Option<&Path>,
        unsigned: bool,
    ) -> Result<()> {
        let _lock = self.lock()?;
        self.check_stock()?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(self.path(HOME))?;
        let package = self.obtain(package, unsigned)?;
        let version = &package.version;
        println!(
            "{version}を試す。純正でaptから入れたもの、PiKVMを選んでいること、NanoKVM Adminの一覧は引き継がない"
        );

        self.prepare_root(&package, root)?;
        let _new = self.unpack(&package, |_| {})?;
        self.install_packages()?;
        self.write_release(version)?;
        self.save_board()?;
        self.save_program(&self.program_of(version))?;
        self.write_tf_a(Slot::B, &self.release_tf_a(version)?)?;
        self.leave_for(Next {
            slot: Slot::B,
            trial: true,
        })?;
        println!("再起動する。15分以内に、いつものページにログインする。しなければ純正に戻る");
        self.restart()
    }

    /// 動いているリリースを、電源を入れると起動するものにする。
    pub fn install(&self) -> Result<()> {
        let _lock = self.lock()?;
        self.need_login()?;
        if self.tf_a(Slot::A)? == Some(Kind::Ours) {
            // もう書いてある。純正のシステムから戻るときか、前に再起動の手前で止まったとき
            ensure!(
                self.running.is_none() || self.slot()? == Slot::B,
                "もう、電源を入れると起動するようになっている"
            );
            ensure!(
                self.usual()?.is_some(),
                "起動できるリリースがない。updateで入れる"
            );
        } else {
            let version = self.running.as_ref().context("先にtryで試す")?;
            self.check_pairs()?;
            let stock = self
                .image(self.stock_slot()?.tf_a())?
                .context("純正のTF-Aがない")?;
            let ours = self.release_tf_a(version)?;
            // B側から動いて見せたものと同じTF-Aだけを、A側に書く。B側が純正なら、前に途中で止まっている
            let proven = self.image(Slot::B.tf_a())?;
            ensure!(
                proven.as_ref() == Some(&ours) || proven.as_ref() == Some(&stock),
                "このリリースのTF-Aで起動していない。tryからやり直す"
            );
            println!("起動に使う区画を書き換える。再起動するまで、電源を切らない");
            self.write_tf_a(Slot::B, &stock)?;
            self.write_tf_a(Slot::A, &ours)?;
        }
        self.leave_for(Next {
            slot: Slot::A,
            trial: false,
        })?;
        println!("再起動する");
        self.restart()
    }

    /// 新しいリリースを入れ、一度だけ起動する。
    pub fn update(&self, package: Option<&Path>, unsigned: bool, restart: bool) -> Result<()> {
        let _lock = self.lock()?;
        self.need_installed()?;
        self.need_login()?;
        ensure!(
            self.inner("").exists(),
            "Debianのルートがない。removeで取り除いてから、tryでやり直す"
        );
        let package = self.obtain(package, unsigned)?;
        let version = &package.version;
        ensure!(
            self.running.as_ref() != Some(version),
            "{version}は、いま動いている"
        );
        // サーバーは、進み具合の数だけを読む
        let progress = |percent: u64| {
            if !restart {
                println!("{percent}");
            }
        };
        let _new = self.unpack(&package, |percent| progress(percent * 8 / 10))?;
        self.install_packages()?;
        progress(90);
        self.write_release(version)?;
        progress(100);
        self.leave_for(Next {
            slot: Slot::A,
            trial: true,
        })?;
        if restart {
            println!(
                "{version}で再起動する。15分以内にログインする。しなければ、前のリリースに戻る"
            );
            self.restart()?;
        }
        Ok(())
    }

    /// もう1つのリリースを起動する。
    pub fn back(&self) -> Result<()> {
        let _lock = self.lock()?;
        ensure!(self.running.is_some(), "純正のシステムでは使えない");
        self.need_installed()?;
        let [first, second] = self.records()?;
        let other = if self.current()?.0 == 0 {
            second
        } else {
            first
        };
        let other = other.context("1つ前のリリースがない")?;
        let version = other.version();
        ensure!(
            self.releases().join(version).is_dir(),
            "{version}のファイルがない"
        );
        // まだログインのないリリースを試しているなら、やめるだけ。もう1つは、ログインのあったもの
        let trial = self.is_confirmed()?;
        self.leave_for(Next {
            slot: Slot::A,
            trial,
        })?;
        if trial {
            println!(
                "{version}で再起動する。15分以内にログインする。しなければ、いまのリリースに戻る"
            );
        } else {
            println!("{version}で再起動する");
        }
        self.restart()
    }

    pub fn stock(&self) -> Result<()> {
        let _lock = self.lock()?;
        ensure!(self.running.is_some(), "純正のシステムが動いている");
        self.leave_for(Next {
            slot: self.stock_slot()?,
            trial: false,
        })?;
        let way_back = if self.tf_a(Slot::A)? == Some(Kind::Ours) {
            format!("電源を入れ直すか、純正で{PROGRAM} installを動かす")
        } else {
            "もう一度tryを動かす".into()
        };
        println!("純正のシステムで再起動する。戻るには、{way_back}");
        self.restart()
    }

    /// 純正だけの状態に戻す。
    pub fn remove(&self, keep_files: bool) -> Result<()> {
        let _lock = self.lock()?;
        ensure!(
            self.running.is_none(),
            "純正のシステムで動かす。stockで起動できる"
        );
        self.check_old_firmware()?;
        self.check_mounts()?;
        let slot = self.stock_slot()?;
        let stock = self.image(slot.tf_a())?.context("純正のTF-Aがない")?;
        if self.tf_a(slot.other())? != Some(Kind::Stock) {
            println!("起動に使う区画を書き換える。終わるまで、電源を切らない");
            self.write_tf_a(slot.other(), &stock)?;
        }
        self.clear_areas()?;
        self.restore_board()?;
        let home = self.path(HOME);
        if !keep_files {
            self.delete_root()?;
            delete(&home)?;
        } else if home.exists() {
            // 記録を消したので、ここからは、リリースの中の新しいプログラムには替わらない
            self.save_program(&env::current_exe()?)?;
        }
        self.set_next(Next {
            slot: Slot::A,
            trial: false,
        })?;
        println!("取り除いた。次からも、純正のシステムだけが起動する");
        Ok(())
    }

    fn need_installed(&self) -> Result<()> {
        ensure!(
            self.tf_a(Slot::A)? == Some(Kind::Ours),
            "電源を入れると起動するようになっていない。先にinstallを動かす"
        );
        Ok(())
    }

    fn obtain(&self, package: Option<&Path>, unsigned: bool) -> Result<Package> {
        match package {
            Some(path) => self.open_package(path, unsigned),
            None => self.download_package(unsigned),
        }
    }
}
