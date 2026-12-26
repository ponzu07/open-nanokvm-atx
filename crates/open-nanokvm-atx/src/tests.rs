//! 本体をまねたディレクトリで、本物と同じコードを動かす。

mod search;
pub mod unit;

use std::{
    env,
    fs::{self, Permissions},
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
    process::Command,
    thread,
    time::Duration,
};

use anyhow::Result;
use layout::{A_OK, B_OK, SLOT_A, SLOT_B, image};
use serde_json::json;

use crate::{
    flags::{Lines, Slot},
    machine::{Machine, RUN},
    release::{AREA, RELEASES},
    stock::PROGRAM,
};
use unit::*;

#[test]
fn a_unit_can_be_used_from_the_trial_to_the_removal() {
    let mut unit = Unit::new();
    let before = unit.partitions();
    assert_eq!(unit.running, Running::Stock);

    // 試す。ログインがあっても、電源を入れ直すと純正
    unit.run(try_out("1.0.0")).unwrap();
    unit.expect("1.0.0");
    assert_eq!(unit.machine().slot().unwrap(), Slot::B);
    unit.log_in().unwrap();
    let mut other = unit.copy();
    other.power_on();
    assert_eq!(other.running, Running::Stock);

    unit.run(Machine::install).unwrap();
    unit.expect("1.0.0");
    unit.power_on();
    unit.expect("1.0.0");
    assert_eq!(unit.partitions()[2..8], before[2..8]);

    unit.run(update("1.1.0")).unwrap();
    unit.expect("1.1.0");
    unit.log_in().unwrap();
    unit.power_on();
    unit.expect("1.1.0");
    unit.run(update("1.2.0")).unwrap();
    unit.expect("1.2.0");
    unit.log_in().unwrap();
    assert!(!unit.path(ROOT).join(&RELEASES[1..]).join("1.0.0").exists());

    unit.run(Machine::back).unwrap();
    unit.expect("1.1.0");
    unit.log_in().unwrap();
    unit.power_on();
    unit.expect("1.1.0");

    // 純正に移り、戻る
    unit.run(Machine::stock).unwrap();
    assert_eq!(unit.running, Running::Stock);
    assert_eq!(unit.machine().slot().unwrap(), Slot::B);
    unit.run(Machine::install).unwrap();
    unit.expect("1.1.0");
    unit.run(Machine::stock).unwrap();
    unit.run(|machine| machine.remove(false)).unwrap();
    assert!(unit.partitions() == before);
    assert!(!unit.path("open-nanokvm-atx").exists());
    unit.restart().unwrap();
    assert_eq!(
        (&unit.running, unit.machine().slot().unwrap()),
        (&Running::Stock, Slot::A)
    );

    unit.run(try_out("1.0.0")).unwrap();
    unit.expect("1.0.0");
}

fn release(version: &str) -> Running {
    Running::Release(version.into())
}

/// 15分たったときの見張り。
fn after_15_minutes(unit: &mut Unit) -> Result<()> {
    unit.put("proc/uptime", "900.00 0.00\n");
    unit.run(Machine::guard)?;
    unit.put("proc/uptime", "100.25 150.00\n");
    Ok(())
}

#[test]
fn a_release_without_a_login_gives_way_to_the_one_before() {
    let mut unit = Unit::new();
    unit.run(try_out("1.0.0")).unwrap();
    after_15_minutes(&mut unit).unwrap();
    assert_eq!(unit.running, Running::Stock);
    assert_eq!(unit.machine().slot().unwrap(), Slot::A);

    let mut unit = installed("1.0.0");
    unit.run(update("1.1.0")).unwrap();
    after_15_minutes(&mut unit.copy()).unwrap();
    // 普通に再起動しても、落ちても、電源を入れ直しても同じ
    for go in [
        |unit: &mut Unit| after_15_minutes(unit).unwrap(),
        |unit: &mut Unit| unit.run(Machine::back).unwrap(),
        |unit: &mut Unit| unit.restart().unwrap(),
        |unit: &mut Unit| unit.reset(),
        |unit: &mut Unit| unit.power_on(),
    ] {
        let mut unit = unit.copy();
        go(&mut unit);
        unit.expect("1.0.0");
    }

    // 戻ってみたが、ログインがなかった
    unit.log_in().unwrap();
    unit.run(Machine::back).unwrap();
    unit.expect("1.0.0");
    after_15_minutes(&mut unit).unwrap();
    unit.expect("1.1.0");
}

#[test]
fn a_release_with_a_login_stays_while_it_can_be_reached() {
    let start = installed("1.0.0");
    let crash = |unit: &Unit| {
        let mut unit = unit.copy();
        unit.reset();
        unit.running.clone()
    };
    assert_eq!(crash(&start), Running::Stock); // 起動してすぐに落ちた

    // LANにつながり、サーバーが応答する。そのあとは、1回落ちても続ける
    let mut unit = start.copy();
    after_15_minutes(&mut unit).unwrap();
    unit.expect("1.0.0");
    assert_eq!(
        unit.flags() & (SLOT_A | A_OK | SLOT_B | B_OK),
        SLOT_A | A_OK
    );
    assert_eq!(crash(&unit), release("1.0.0"));

    let mut unit = start.copy();
    unit.serve(false);
    after_15_minutes(&mut unit).unwrap();
    assert_eq!(unit.running, Running::Stock);

    // LANにつながらなくても、ログインがあれば続ける
    let mut unit = start.copy();
    unit.put("sys/class/net/eth0/carrier_up_count", "0\n");
    let other = unit.copy();
    after_15_minutes(&mut unit).unwrap();
    assert_eq!(unit.running, Running::Stock);
    fs::write(other.machine().path(RUN).join("login"), "1").unwrap();
    other.put("proc/uptime", "900.00 0.00\n");
    other.machine().judge().unwrap();
    assert_eq!(crash(&other), release("1.0.0"));
}

#[test]
fn a_broken_release_does_not_push_out_the_one_that_works() {
    let mut unit = installed("1.0.0");
    unit.run(update("1.1.0")).unwrap();
    unit.serve(false);
    // ページを開けないので、SSHから次の版を入れようとする
    unit.refuses("まだログインがない", update("1.2.0"));
    unit.run(Machine::back).unwrap();
    unit.expect("1.0.0");
    unit.run(update("1.2.0")).unwrap();
    unit.expect("1.2.0");
    after_15_minutes(&mut unit).unwrap();
    unit.expect("1.0.0");
}

#[test]
fn an_update_finishes_what_a_power_cut_left_behind() {
    let mut unit = installed("1.0.0");
    let packages = unit.path(ROOT).join("test/packages");
    fs::write(packages.join("systemd"), "half-configured 1").unwrap();
    // 利用者が自分で入れた、直らないもの
    fs::write(packages.join("broken"), "half-configured 1").unwrap();
    unit.run(update("1.1.0")).unwrap();
    unit.expect("1.1.0");
}

#[test]
fn an_orderly_restart_starts_the_same_release() {
    for unit in [&mut installed("1.0.0"), &mut {
        let mut unit = Unit::new();
        unit.run(try_out("1.0.0")).unwrap();
        unit.log_in().unwrap();
        unit
    }] {
        // サーバーが応答する前なら、落ちたときと同じ
        let mut early = unit.copy();
        let _ = fs::remove_file(early.machine().path(RUN).join("answered"));
        early.restart().unwrap();
        assert_eq!(early.running, Running::Stock);

        unit.machine().watch().unwrap();
        for _ in 0..3 {
            unit.restart().unwrap();
            unit.expect("1.0.0");
            unit.machine().watch().unwrap();
        }
    }
}

#[test]
fn a_repair_from_the_stock_system_keeps_the_other_release() {
    let mut unit = installed("1.0.0");
    unit.run(update("1.1.0")).unwrap();
    unit.log_in().unwrap();
    unit.run(Machine::stock).unwrap();
    unit.run(update("1.1.0")).unwrap();
    unit.expect("1.1.0");
    after_15_minutes(&mut unit).unwrap();
    unit.expect("1.0.0");

    // ほかにないときは、純正に移る。同じリリースで再起動を繰り返さない
    let mut unit = installed("1.0.0");
    unit.run(Machine::stock).unwrap();
    unit.run(update("1.0.0")).unwrap();
    unit.expect("1.0.0");
    after_15_minutes(&mut unit).unwrap();
    assert_eq!(unit.running, Running::Stock);
}

#[test]
fn a_trial_is_refused_on_a_unit_that_does_not_fit() {
    let start = Unit::new();
    let put = |path: &'static str, text: &'static str| {
        Box::new(move |unit: &Unit| unit.put(path, text)) as Box<dyn Fn(&Unit)>
    };
    let write = |partition: u8, offset: u64, data: Vec<u8>| {
        Box::new(move |unit: &Unit| unit.write(partition, offset, &data)) as Box<dyn Fn(&Unit)>
    };
    let large = image::header(&[0; 4 << 20].repeat(8));
    for (reason, change) in [
        ("LT6911UXC", put("proc/lt6911_info/chip_id", "lt6911c\n")),
        (
            "LT6911UXC",
            put("proc/lt6911_info/version", "NanoKVM-Pro(Desk-00000000)\n"),
        ),
        ("eMMC", put("proc/cmdline", "root=/dev/mmcblk1p17 rw")),
        ("install.sh remove", write(3, 0, foreign(OLD, "tf-a"))),
        ("install.sh remove", write(15, 0, foreign(OLD, "kernel"))),
        ("removeで直す", write(3, 0, vec![0; 512])),
        ("もう入っている", write(3, 0, ours("tf-a"))),
        ("p3とp4", write(4, 0, foreign(STOCK, "newer tf-a"))),
        ("p5とp6", write(6, 5000, vec![0; 512])),
        ("p10とp11", write(10, 0, foreign(STOCK, "newer optee"))),
        ("p14とp15", write(14, 0, ours("kernel"))),
        ("p14の後ろ半分", write(14, AREA + 5000, vec![1])),
        ("p15の後ろ半分", write(15, 2 * AREA - 1, vec![0x7f])),
        ("最初の準備", put("etc/need_expand_rootfs", "")),
        (
            "マウント",
            put(
                "proc/self/mounts",
                "/dev/x /open-nanokvm-atx/root/dev ext4 rw 0 0\n",
            ),
        ),
        ("LAN", put("sys/class/net/eth0/carrier", "0\n")),
    ] {
        let unit = start.copy();
        change(&unit);
        unit.refuses(reason, try_out("1.0.0"));
        assert!(!unit.path("open-nanokvm-atx").exists(), "{reason}");
    }
    // 後ろ半分まで使うカーネル
    let unit = start.copy();
    for partition in [14, 15] {
        unit.write(partition, 0, &large);
    }
    unit.refuses("p14とp15", try_out("1.0.0"));

    // 0x00と0xffだけなら、空いている。B側のTF-Aは、前に書いている途中で止まっていてもよい
    let mut unit = start;
    unit.write(14, AREA + 3, &[0xff; 70_000]);
    unit.write(4, 0, &[0; 512]);
    unit.run(try_out("1.0.0")).unwrap();
    unit.expect("1.0.0");
}

#[test]
fn commands_are_refused_where_they_make_no_sense() {
    let unit = Unit::new();
    unit.refuses("先にtry", Machine::install);
    unit.refuses("先にinstall", update("1.0.0"));
    unit.refuses("純正のシステムでは使えない", Machine::back);
    unit.refuses("純正のシステムが動いている", Machine::stock);
    unit.write(5, 0, &foreign(OLD, "u-boot"));
    unit.refuses("install.sh remove", |machine| machine.remove(false));

    let mut unit = Unit::new();
    unit.run(try_out("1.0.0")).unwrap();
    unit.refuses("先にinstall", update("1.1.0"));
    unit.refuses("先にinstall", Machine::back);
    unit.refuses("純正のシステムで動かす", try_out("1.1.0"));
    unit.refuses("まだログインがない", Machine::install);
    unit.log_in().unwrap();
    unit.write(4, 0, &ours("another tf-a"));
    unit.refuses("tryからやり直す", Machine::install);

    let mut unit = installed("1.0.0");
    unit.refuses("いま動いている", update("1.0.0"));
    unit.refuses("1つ前のリリースがない", Machine::back);
    unit.refuses("もう、", Machine::install);
    unit.refuses("純正のシステムで動かす", |machine| {
        machine.remove(false)
    });

    // 純正だけを使って、ルートを消してしまった
    let mut other = unit.copy();
    other.run(Machine::stock).unwrap();
    fs::remove_dir_all(other.path(ROOT)).unwrap();
    other.refuses("tryでやり直す", update("1.1.0"));

    // サーバーは、入れたあとの再起動を自分でする
    let package = FILES.package("1.1.0");
    unit.run(|machine| machine.update(Some(&package), false, false))
        .unwrap();
    unit.expect("1.0.0");
    unit.refuses("再起動を待っている", Machine::back);
    unit.restart().unwrap();
    unit.expect("1.1.0");
}

#[test]
fn a_command_waits_for_the_one_before() {
    let mut unit = installed("1.0.0");
    let machine = unit.machine();
    let lock = machine.lock().unwrap();
    thread::scope(|scope| {
        let root = unit.path(ROOT);
        let other =
            scope.spawn(move || update("1.1.0")(&Machine::at(&root, Box::new(Lines)).unwrap()));
        thread::sleep(Duration::from_millis(200));
        assert!(!other.is_finished());
        drop(lock);
        other.join().unwrap().unwrap();
    });
    unit.refuses("再起動を待っている", update("1.2.0"));
    unit.restart().unwrap();
    unit.expect("1.1.0");
}

#[test]
fn only_a_signed_package_is_accepted() {
    let unit = installed("1.0.0");
    let good = fs::read(FILES.package("1.1.0")).unwrap();
    let marker = b"-----BEGIN SSH SIGNATURE-----";
    let end = good
        .windows(marker.len())
        .rposition(|part| part == marker)
        .unwrap();
    let mut changed = good.clone();
    changed[end / 2] ^= 1;
    let mut longer = good.clone();
    longer.insert(end, b'\n');
    let signed = |purpose: &str, key: &str| {
        let path = FILES.path(&format!("signed-{purpose}-{key}"));
        fs::write(&path, &good[..end]).unwrap();
        FILES.sign(&path, purpose, key);
        fs::read(path).unwrap()
    };
    let mut other = Command::new("ssh-keygen");
    run(other
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(FILES.path("other")));
    let path = FILES.path("refused");
    for (reason, content) in [
        ("署名が正しくない", changed),
        ("署名が正しくない", longer),
        ("署名が正しくない", good[..good.len() - 60].to_vec()),
        ("署名が正しくない", signed("file", "key")),
        ("署名が正しくない", signed("open-nanokvm-atx", "other")),
        ("署名がない", good[..end].to_vec()),
        ("署名がない", Vec::new()),
    ] {
        fs::write(&path, content).unwrap();
        unit.refuses(reason, |machine| machine.update(Some(&path), false, true));
        unit.refuses(reason, |machine| machine.inspect(&path));
    }

    let package = unit
        .machine()
        .open_package(&FILES.package("1.1.0"), false)
        .unwrap();
    assert_eq!(package.version, "1.1.0");
    let list = Command::new("gzip")
        .arg("-dc")
        .arg(FILES.package("1.1.0"))
        .output()
        .unwrap();
    assert_eq!(package.expanded().unwrap(), list.stdout.len() as u64);
}

#[test]
fn a_package_with_a_wrong_content_changes_nothing() {
    let mut unit = installed("1.0.0");
    let directory = FILES.path("wrong");
    let package = FILES.path("wrong.tar.gz");
    let long = "1".repeat(65);
    for (reason, file, content) in [
        ("versionがない", "", ""),
        ("版がおかしい", "version", ""),
        ("版がおかしい", "version", "../1.0.0"),
        ("版がおかしい", "version", ".new"),
        ("版がおかしい", "version", &long),
        ("dtb.img", "boot/dtb.img", ""),
        ("kernel.img", "boot/kernel.img", "garbage"),
    ] {
        let _ = fs::remove_dir_all(&directory);
        run(Command::new("cp")
            .arg("-r")
            .arg(FILES.path("1.1.0"))
            .arg(&directory));
        if file.is_empty() {
            fs::remove_file(directory.join("version")).unwrap();
        } else {
            fs::write(directory.join(file), content).unwrap();
        }
        run(Command::new("sh")
            .current_dir(&directory)
            .args(["-c", "tar -czf ../wrong.tar.gz *"]));
        unit.refuses(reason, |machine| machine.update(Some(&package), true, true));
        let releases = unit.path(ROOT).join(&RELEASES[1..]);
        assert_eq!(names(&releases), ["1.0.0"], "{reason}");
    }
    fs::write(&package, "garbage").unwrap();
    unit.refuses("versionがない", |machine| {
        machine.update(Some(&package), true, true)
    });
    unit.run(update("1.1.0")).unwrap();
    unit.expect("1.1.0");
}

#[test]
fn a_rebuilt_release_replaces_the_one_with_the_same_name() {
    let mut unit = installed("1.0.0");
    unit.run(update("1.1.0")).unwrap();
    unit.log_in().unwrap();
    let directory = FILES.path("rebuilt");
    run(Command::new("cp")
        .arg("-r")
        .arg(FILES.path("1.0.0"))
        .arg(&directory));
    let kernel = ours("another kernel");
    fs::write(directory.join("boot/kernel.img"), &kernel).unwrap();
    run(Command::new("sh")
        .current_dir(&directory)
        .args(["-c", "tar -czf ../rebuilt.tar.gz *"]));
    let package = FILES.path("rebuilt.tar.gz");
    unit.run(|machine| machine.update(Some(&package), true, true))
        .unwrap();
    unit.expect("1.0.0");
    let release = unit.path(ROOT).join(&RELEASES[1..]).join("1.0.0");
    assert_eq!(fs::read(release.join("boot/kernel.img")).unwrap(), kernel);
}

#[test]
fn a_trial_takes_over_what_belongs_to_the_unit() {
    let mut unit = Unit::new();
    unit.run(try_out("1.0.0")).unwrap();
    let root = unit.path(ROOT);
    let text = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    for path in [
        "etc/systemd/system.conf.d/limits.conf",
        "etc/default/tailscaled",
        "etc/systemd/system/tailscaled.service",
        "usr/bin/tailscale",
        "usr/sbin/tailscaled",
    ] {
        assert_eq!(text(path), fs::read_to_string(unit.path(path)).unwrap());
    }
    let link = text("etc/systemd/network/10-eth0.link");
    assert!(
        link.contains("OriginalName=eth0\n") && link.contains("MACAddress=02:00:00:00:00:01\n")
    );
    let links = fs::read_dir(root.join(WANTS)).unwrap();
    let targets = links.map(|link| fs::read_link(link.unwrap().path()).unwrap());
    let mut enabled: Vec<_> = targets.collect();
    enabled.sort();
    assert_eq!(
        enabled,
        [
            Path::new("/etc/systemd/system/tailscaled.service"),
            Path::new("/usr/lib/systemd/system/ssh.service"),
        ]
    );
    let login = root.join("run/open-nanokvm-atx/login").metadata().unwrap();
    assert_eq!((login.mode() & 0o777, login.len()), (0o660, 0));

    // 純正の側に残すもの
    let home = unit.path("open-nanokvm-atx");
    assert_eq!(home.metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(
        fs::read_to_string(home.join("open-nanokvm-atx")).unwrap(),
        "program 1.0.0"
    );
    let mut left = names(&home);
    left.sort();
    assert_eq!(left, ["board", "open-nanokvm-atx", "root"]);

    // Debianのパッケージは、なかったものと、古いものだけを入れる
    assert_eq!(
        text("test/installed"),
        "open-nanokvm-atx 1.0.0\nextra 2.5\n"
    );
    unit.log_in().unwrap();
    unit.run(Machine::install).unwrap();
    unit.run(update("1.1.0")).unwrap();
    assert_eq!(
        text("test/installed"),
        "open-nanokvm-atx 1.0.0\nextra 2.5\nopen-nanokvm-atx 1.1.0\n"
    );
}

#[test]
fn a_second_trial_uses_the_root_that_is_there() {
    let mut unit = Unit::new();
    unit.run(try_out("1.0.0")).unwrap();
    let root = unit.path(ROOT);
    let text = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    fs::write(root.join("etc/mine"), "").unwrap();
    fs::write(root.join("etc/systemd/system.conf.d/limits.conf"), "mine").unwrap();
    unit.power_on();
    unit.put("etc/default/tailscaled", "PORT=1\n");
    unit.put("sys/class/net/eth0/address", "02:00:00:00:00:02\n");
    let avahi = unit.path(WANTS).join("avahi-daemon.service");
    symlink("/lib/avahi-daemon.service", avahi).unwrap();
    unit.run(try_out("1.1.0")).unwrap();
    unit.expect("1.1.0");
    // どちらで変えたものも、新しいほうが残る
    assert!(root.join("etc/mine").exists());
    assert_eq!(text("etc/systemd/system.conf.d/limits.conf"), "mine");
    assert_eq!(text("etc/default/tailscaled"), "PORT=1\n");
    assert!(text("etc/systemd/network/10-eth0.link").contains("MACAddress=02:00:00:00:00:02\n"));
    assert!(root.join(WANTS).join("avahi-daemon.service").is_symlink());

    unit.power_on();
    unit.run(|machine| machine.remove(false)).unwrap();
    unit.run(try_out("1.1.0")).unwrap();
    unit.expect("1.1.0");
    assert!(!root.join("etc/mine").exists());
}

fn names(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn a_failed_trial_leaves_no_files() {
    let unit = Unit::new();
    let package = FILES.package("1.0.0");
    let wrong = FILES.path("key");
    let program = |name: &str, script: &str| {
        let path = unit.path("test").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
    };
    let is_clean = || names(&unit.path("open-nanokvm-atx")).is_empty();
    unit.refuses("ルートが", |machine| {
        machine.try_out(Some(&package), Some(&wrong), true)
    });
    assert!(is_clean());
    program("curl", "echo garbage >\"$7\"");
    unit.refuses("ルートが", |machine| {
        machine.try_out(Some(&package), None, true)
    });
    assert!(is_clean());
    // 設定を写している途中で止まった
    program(
        "cp",
        "for to; do :; done; echo torn >\"$to/usr/tailscaled\"; exit 1",
    );
    unit.refuses("cp", |machine| {
        machine.try_out(Some(&package), Some(&FILES.root()), true)
    });
    assert!(is_clean());
    // 途中でディスクがいっぱいになった
    program("tar", "for to; do :; done; mkdir \"$to/usr\"; exit 1");
    unit.refuses("tar", |machine| {
        machine.try_out(Some(&package), Some(&FILES.root()), true)
    });
    assert!(is_clean());
}

#[test]
fn the_name_of_the_board_survives() {
    let mut unit = Unit::new();
    unit.run(try_out("1.0.0")).unwrap();
    unit.power_on();
    // EDIDの書き込みに失敗して、消えた
    unit.put("proc/lt6911_info/version", "\n");
    unit.run(try_out("1.0.0")).unwrap();
    unit.power_on();
    let mut other = unit.copy();
    unit.run(|machine| machine.remove(true)).unwrap();
    let board = fs::read_to_string(unit.path("proc/lt6911_info/version")).unwrap();
    assert_eq!(board, "NanoKVM-Pro(ATX-00000000)\n");
    assert!(unit.path(ROOT).exists());

    // 変換チップのドライバーがなくても、最後まで取り除く
    fs::remove_file(other.path("proc/lt6911_info/version")).unwrap();
    other.run(|machine| machine.remove(false)).unwrap();
    assert!(!other.path("open-nanokvm-atx").exists());
}

#[test]
fn the_stock_system_uses_the_program_of_the_newest_proven_release() {
    let newer = |unit: &Unit, running: &str| {
        let machine = unit.machine();
        let program = machine.newer_program(&machine.path(running)).unwrap();
        program.map(|program| fs::read_to_string(program).unwrap())
    };
    // 試している間は、最後に試したものを使う
    let mut unit = Unit::new();
    unit.run(try_out("1.0.0")).unwrap();
    unit.log_in().unwrap();
    unit.power_on();
    unit.run(try_out("1.1.0")).unwrap();
    unit.power_on();
    assert_eq!(newer(&unit, PROGRAM), None);

    let mut unit = installed("1.0.0");
    unit.run(update("1.1.0")).unwrap();
    let mut unproven = unit.copy();
    unproven.run(Machine::stock).unwrap();
    assert_eq!(newer(&unproven, PROGRAM).unwrap(), "program 1.0.0");

    unit.log_in().unwrap();
    unit.run(Machine::stock).unwrap();
    assert_eq!(newer(&unit, PROGRAM).unwrap(), "program 1.1.0");
    assert_eq!(newer(&unit, "/root/open-nanokvm-atx"), None); // 自分でダウンロードしたもの

    // ルートを残して取り除くと、動いていたものが残る
    unit.run(|machine| machine.remove(true)).unwrap();
    assert_eq!(newer(&unit, PROGRAM), None);
    let saved = fs::read(unit.path("").join(&PROGRAM[1..])).unwrap();
    assert!(saved == fs::read(env::current_exe().unwrap()).unwrap());
}

#[test]
fn packages_come_from_the_chosen_source() {
    let mut unit = Unit::new();
    unit.run(|machine| machine.try_out(None, None, true))
        .unwrap();
    unit.expect("1.0.0");
    unit.log_in().unwrap();
    unit.run(Machine::install).unwrap();
    let update = |machine: &Machine| machine.update(None, false, true);
    unit.refuses("いちばん新しい1.0.0", update);

    let settings = unit.path(ROOT).join("etc/open-nanokvm-atx");
    fs::write(settings.join("preview_updates"), "").unwrap();
    unit.run(update).unwrap();
    unit.expect("1.1.0");
    unit.log_in().unwrap();
    let choose = |enabled: bool, url: &str| {
        let source = json!({"enabled": enabled, "url": url});
        fs::write(settings.join("update-source.json"), source.to_string()).unwrap();
    };
    choose(true, "https://example.com/own/");
    unit.run(update).unwrap();
    unit.expect("1.2.0");
    unit.log_in().unwrap();
    choose(false, "https://example.com/own/");
    unit.refuses("配布元の1.1.0は、入っている1.2.0より古い", update);
    let mut stock = unit.copy();
    stock.run(Machine::stock).unwrap();
    stock.refuses("配布元の1.1.0は、入っている1.2.0より古い", update);
    choose(true, "https://example.com/old");
    unit.refuses("版は9.9.9のはずが、中身は1.0.0", update);
    choose(true, "https://example.org");
    unit.refuses(
        "ダウンロードできない: https://example.org/open-nanokvm-atx.json",
        update,
    );
    // ダウンロードしたものは残さない
    assert_eq!(
        names(&unit.path(ROOT).join("var/lib/open-nanokvm-atx")),
        ["releases"]
    );
}

#[test]
fn the_status_tells_what_runs_and_what_starts() {
    let mut unit = Unit::new();
    assert_eq!(
        unit.machine().status().unwrap(),
        "動いているもの: 純正のシステム (A側)\n電源を入れると起動するもの: 純正のシステム"
    );
    unit.run(try_out("1.0.0")).unwrap();
    unit.log_in().unwrap();
    assert_eq!(
        unit.machine().status().unwrap(),
        "動いているもの: 1.0.0 (B側)\n入っているリリース: 1.0.0\n電源を入れると起動するもの: 純正のシステム"
    );
    unit.run(Machine::install).unwrap();
    unit.run(update("1.1.0")).unwrap();
    assert_eq!(
        unit.machine().status().unwrap(),
        "動いているもの: 1.1.0 (A側)\n入っているリリース: 1.0.0\n入っているリリース: 1.1.0 (まだログインがない)\n電源を入れると起動するもの: 1.0.0"
    );
    assert_eq!(
        unit.machine().status_for_server().unwrap(),
        json!({"running": "1.1.0", "releases": [
            {"version": "1.0.0", "confirmed": true},
            {"version": "1.1.0", "confirmed": false},
        ]})
    );
}
