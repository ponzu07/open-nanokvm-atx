//! 本体をまねたディレクトリ。区画、レジスター、純正のルートのファイルがある。
//!
//! SPL、TF-A、boot、initの決まり(docs/boot.md)と、本体を変えるプログラムは、ここでまねる。

use std::{
    cell::RefCell,
    env,
    fs::{self, File, OpenOptions, Permissions},
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::{FileExt, MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU32, Ordering},
    },
    thread,
};

use anyhow::Result;
use layout::{
    A_OK, B_OK, Record, SLOT_A, SLOT_B, TRIAL,
    image::{self, HEADER, Kind},
};

use crate::{
    flags::{Flags, Slot},
    machine::{Machine, RUN},
    release::{AREA, RELEASES, partition},
};

pub const ROOT: &str = "open-nanokvm-atx/root";
pub const WANTS: &str = "etc/systemd/system/multi-user.target.wants";
pub const STOCK: u32 = 0x0054_fafe;
pub const OLD: u32 = 0x2000;

// ---- 止まることのある場所 ----

/// 引数は、本体ごと落ちるか。
type Watcher = Box<dyn Fn(bool)>;

thread_local! {
    /// 本体に何かを書く前と、書いている途中に呼ばれるもの。
    pub static WATCHER: RefCell<Option<Watcher>> = const { RefCell::new(None) };
}

/// プログラムだけが止まることも、本体ごと落ちることもある。
pub fn step() {
    stop(false);
}

fn stop(crashed: bool) {
    WATCHER.with_borrow(|watcher| {
        if let Some(watch) = watcher {
            watch(crashed);
        }
    });
}

/// 区画への書き込みは、前の半分だけで止まることもある。
pub fn writing(partition: &Path, offset: u64, data: &[u8]) {
    step();
    let file = OpenOptions::new().write(true).open(partition).unwrap();
    file.write_all_at(&data[..data.len() / 2], offset).unwrap();
    step();
}

/// dpkgは、頼られているsystemdの設定もし直す。途中で止まると、済んでいないものが残る。
pub fn installing(root: &Path) {
    let systemd = root.join("test/packages/systemd");
    let before = fs::read(&systemd).unwrap();
    fs::write(&systemd, "half-configured 1").unwrap();
    step();
    fs::write(&systemd, before).unwrap();
}

pub fn deleting(path: &Path) {
    if fs::symlink_metadata(path).is_err() {
        return;
    }
    step();
    for entry in fs::read_dir(path).into_iter().flatten().step_by(2) {
        run(Command::new("rm").arg("-r").arg(entry.unwrap().path()));
    }
    step();
}

pub fn syncfs(_: &File) -> rustix::io::Result<()> {
    Ok(())
}

// ---- 本体 ----

/// 立てる番地と落とす番地が分かれていて、2回に分けて書く。
struct Register(Arc<AtomicU32>);

impl Flags for Register {
    fn read(&self) -> Result<u32> {
        Ok(self.0.load(Ordering::Relaxed))
    }

    fn change(&self, clear: u32, set: u32) -> Result<()> {
        step();
        self.0.fetch_and(!clear, Ordering::Relaxed);
        stop(true); // この間に、プログラムだけが止まることはない
        self.0.fetch_or(set, Ordering::Relaxed);
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Running {
    Stock,
    Release(String),
    /// SPLが止まり、何も起動しない。
    Nothing,
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        if !thread::panicking() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

/// `clone`したものは、同じ本体を指す。`copy`は、別の本体を作る。
#[derive(Clone)]
pub struct Unit {
    root: Arc<Directory>,
    flags: Arc<AtomicU32>,
    pub running: Running,
}

impl Unit {
    /// 純正のシステムが動いている、まだ何も入れていない本体。
    pub fn new() -> Self {
        let mut unit = Self {
            root: FILES.new_directory(),
            flags: Arc::default(),
            running: Running::Stock,
        };
        for (path, text) in [
            ("proc/cmdline", "console=ttyS0 root=/dev/mmcblk0p17 rw"),
            ("proc/self/mounts", "/dev/root / ext4 rw 0 0\n"),
            ("proc/uptime", "100.25 150.00\n"),
            ("proc/lt6911_info/chip_id", "lt6911uxc\n"),
            ("proc/lt6911_info/version", "NanoKVM-Pro(ATX-00000000)\n"),
            ("sys/class/net/eth0/address", "02:00:00:00:00:01\n"),
            ("sys/class/net/eth0/carrier", "1\n"),
            ("sys/class/net/eth0/carrier_up_count", "1\n"),
            ("etc/systemd/system.conf.d/limits.conf", "[Manager]\n"),
            ("etc/default/tailscaled", "PORT=41641\n"),
            ("etc/systemd/system/tailscaled.service", "[Unit]\n"),
            ("usr/bin/tailscale", "tailscale"),
            ("usr/sbin/tailscaled", "tailscaled"),
        ] {
            unit.put(path, text);
        }
        unit.serve(true);
        for service in ["ssh", "tailscaled"] {
            let name = format!("{service}.service");
            fs::create_dir_all(unit.path(WANTS)).unwrap();
            symlink(format!("/lib/{name}"), unit.path(WANTS).join(name)).unwrap();
        }
        make_programs(&unit.path("test"), &FILES.path("site"));
        fs::create_dir(unit.path("dev")).unwrap();
        for (partition, kib, name) in [
            (3, 256, "tf-a"),
            (4, 256, "tf-a"),
            (5, 1536, "u-boot"),
            (6, 1536, "u-boot"),
            (10, 1024, "optee"),
            (11, 1024, "optee"),
            (12, 1024, "dtb"),
            (13, 1024, "dtb"),
            (14, 65536, "kernel"),
            (15, 65536, "kernel"),
        ] {
            File::create(unit.partition(partition))
                .unwrap()
                .set_len(kib * 1024)
                .unwrap();
            unit.write(partition, 0, &foreign(STOCK, &format!("stock {name}")));
        }
        unit.power_on();
        unit
    }

    pub fn copy(&self) -> Self {
        let root = FILES.new_directory();
        run(Command::new("cp")
            .args(["-a", "--reflink=auto", "--sparse=always"])
            .arg(self.path("."))
            .arg(&root.0));
        Self {
            root,
            flags: Arc::new(self.flags().into()),
            running: self.running.clone(),
        }
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.root.0.join(path)
    }

    pub fn flags(&self) -> u32 {
        self.flags.load(Ordering::Relaxed)
    }

    pub fn put(&self, path: &str, text: &str) {
        fs::create_dir_all(self.path(path).parent().unwrap()).unwrap();
        fs::write(self.path(path), text).unwrap();
    }

    fn partition(&self, partition: u8) -> PathBuf {
        self.path(&format!("dev/mmcblk0p{partition}"))
    }

    pub fn write(&self, partition: u8, offset: u64, data: &[u8]) {
        let file = OpenOptions::new()
            .write(true)
            .open(self.partition(partition))
            .unwrap();
        file.write_all_at(data, offset).unwrap();
    }

    /// 起動に使う区画の中身。
    pub fn partitions(&self) -> Vec<Vec<u8>> {
        let read = |partition| fs::read(self.partition(partition)).unwrap();
        [3, 4, 5, 6, 10, 11, 12, 13, 14, 15].map(read).into()
    }

    /// サーバーが応答するか。
    pub fn serve(&self, answers: bool) {
        let port = FILES.ports[usize::from(answers)];
        self.put(
            "etc/kvm/server.yaml",
            &format!("proto: https\nport:\n    http: {port}\n"),
        );
    }

    /// いま動いているシステムから見た本体。
    pub fn machine(&self) -> Machine {
        let root = match self.running {
            Running::Release(_) => self.path(ROOT),
            _ => self.path(""),
        };
        Machine::at(&root, Box::new(Register(self.flags.clone()))).unwrap()
    }

    pub fn power_on(&mut self) {
        self.flags.store(0, Ordering::Relaxed);
        self.reset();
    }

    /// レジスターを残してリセットする。systemdを通らずに落ちたときも同じ。
    pub fn reset(&mut self) {
        let root = self.path(ROOT);
        let _ = fs::remove_dir_all(self.path("run"));
        let _ = fs::remove_dir_all(root.join("run"));
        for shared in ["dev", "proc", "sys", "etc/kvm"] {
            if root.join(shared).is_symlink() {
                fs::remove_file(root.join(shared)).unwrap();
                fs::create_dir(root.join(shared)).unwrap();
            }
        }
        self.running = Running::Stock; // 区画を、純正と同じ場所から読む
        self.running = (0..4).find_map(|_| self.boot()).unwrap_or(Running::Nothing);
        if let Running::Release(version) = &self.running {
            for (shared, place) in [("dev", ""), ("proc", ""), ("sys", ""), ("etc/kvm", "../")] {
                fs::remove_dir(root.join(shared)).unwrap();
                symlink(format!("../../{place}{shared}"), root.join(shared)).unwrap();
            }
            fs::create_dir_all(root.join("run/open-nanokvm-atx")).unwrap();
            let release = format!("{RELEASES}/{version}");
            symlink(release, root.join("run/open-nanokvm-atx/release")).unwrap();
            self.machine().make_login_mark().unwrap();
        }
    }

    /// 1回のリセットのあとに起動するもの。もう一度リセットするならない。
    fn boot(&self) -> Option<Running> {
        let flags = self.flags();
        let (slot, flags) = match flags & (SLOT_A | SLOT_B) {
            0 => (Slot::A, flags | SLOT_A),
            SLOT_A if flags & A_OK != 0 => (Slot::A, flags & !A_OK),
            SLOT_A => (Slot::B, flags & !SLOT_A | SLOT_B),
            SLOT_B if flags & B_OK != 0 => (Slot::B, flags & !B_OK),
            SLOT_B => (Slot::A, flags & !SLOT_B | SLOT_A),
            _ => panic!("両方の側が選ばれている"),
        };
        let ok = if slot == Slot::A { A_OK } else { B_OK };
        let set = |flags| self.flags.store(flags, Ordering::Relaxed);
        set(flags);
        let machine = self.machine();
        match machine.tf_a(slot).unwrap() {
            None => return Some(Running::Nothing),
            Some(Kind::Stock) => {
                set(flags | ok); // 純正は、起動し終えると印を付ける
                return Some(Running::Stock);
            }
            Some(_) => {}
        }

        let trial = flags & TRIAL != 0;
        if trial {
            let ok = if slot == Slot::A { A_OK } else { 0 };
            set(flags & !TRIAL | ok);
        }
        let records = machine.records().unwrap();
        let area = layout::choose(&records, trial)?;
        let version = records[area].as_ref().unwrap().version();
        // 記録のあるリリースは、いつもすべてそろっている
        let root = self.path(ROOT);
        let release = root.join(&RELEASES[1..]).join(version);
        for (name, offset) in [("dtb", 4096), ("kernel", 512 * 1024)] {
            let image = fs::read(release.join(format!("boot/{name}.img"))).unwrap();
            let written = machine.read(partition(area), AREA + offset, image.len());
            assert!(written.unwrap() == image, "{version}の{name}が違う");
        }
        for file in ["version", "bin/open-nanokvm-atx", "debs/extra_2.5_all.deb"] {
            assert!(release.join(file).exists(), "{version}の{file}がない");
        }
        let base = fs::read_to_string(release.join("base.deb")).unwrap();
        let installed = fs::read_to_string(root.join("test/packages/open-nanokvm-atx")).unwrap();
        assert!(installed.rsplit(' ').next() >= base.rsplit(' ').next());
        assert!(root.join("usr/lib/clock-epoch").exists());
        Some(Running::Release(version.into()))
    }

    /// このあとの動きを決めるものを、すべて混ぜた値。番号は、大小だけが意味を持つ。
    pub fn key(&self) -> String {
        let machine = self.machine();
        let mut key = DefaultHasher::new();
        for slot in [3, 4] {
            machine.read(slot, 0, 32 << 10).unwrap().hash(&mut key);
        }
        let records = machine.records().unwrap();
        let last = records.iter().flatten().map(|record| record.number).max();
        for (area, record) in records.iter().enumerate() {
            machine.is_area_ours(area).unwrap().hash(&mut key);
            if let Some(record) = record {
                let is_last = Some(record.number) == last;
                (record.version(), record.number == 0, is_last).hash(&mut key);
                for offset in [4096, 512 * 1024] {
                    let image = machine.read(partition(area), AREA + offset, 24 << 10);
                    image.unwrap().hash(&mut key);
                }
            }
        }
        for mark in ["login", "answered", "next"] {
            fs::read(machine.path(RUN).join(mark)).ok().hash(&mut key);
        }
        let named: Vec<_> = records.iter().flatten().map(Record::version).collect();
        for name in ["root", "root.part"] {
            let path = self.path("open-nanokvm-atx").join(name);
            path.exists().hash(&mut key);
            if name == "root" {
                hash_tree(&path, &named, &mut key);
            }
        }
        format!("{:?} {:#x} {:x}", self.running, self.flags(), key.finish())
    }

    /// コマンドを動かし、再起動を頼まれたら再起動する。
    pub fn run(&mut self, command: impl FnOnce(&Machine) -> Result<()>) -> Result<()> {
        let machine = self.machine();
        command(&machine)?;
        if fs::remove_file(machine.path("/run/reboot")).is_ok() {
            step();
            self.restart()?;
        }
        Ok(())
    }

    /// 動いているシステムから、普通に再起動する。
    pub fn restart(&mut self) -> Result<()> {
        if let Running::Release(_) = self.running {
            self.machine().guard_stop()?;
        }
        self.reset();
        Ok(())
    }

    /// ログインし、見張りがそれに気づく。
    pub fn log_in(&self) -> Result<()> {
        let machine = self.machine();
        fs::write(machine.path("/run/open-nanokvm-atx/login"), "1")?;
        machine.watch()
    }

    pub fn expect(&self, release: &str) {
        assert_eq!(
            self.running,
            Running::Release(release.into()),
            "{:#x}",
            self.flags()
        );
    }

    /// コマンドを断り、起動に使うものを何も変えない。
    pub fn refuses(&self, reason: &str, command: impl FnOnce(&Machine) -> Result<()>) {
        let (partitions, flags) = (self.partitions(), self.flags());
        let error = command(&self.machine()).expect_err(reason);
        assert!(format!("{error:#}").contains(reason), "{reason}: {error:#}");
        assert!(
            self.partitions() == partitions && self.flags() == flags,
            "{reason}"
        );
    }
}

/// 記録のないリリースと、展開している途中のものは、あることだけを数える。中身は使われない。
fn hash_tree(path: &Path, named: &[&str], key: &mut DefaultHasher) {
    let mut entries: Vec<_> = fs::read_dir(path).into_iter().flatten().collect();
    entries.sort_by_key(|entry| entry.as_ref().unwrap().file_name());
    let is_releases = path.ends_with("releases");
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name == "installed" || name == "run" {
            continue; // 試験のための記録と、上で数えたもの
        }
        if is_releases && !named.contains(&name) {
            name.starts_with('.').hash(key);
            continue;
        }
        name.hash(key);
        if path.is_symlink() {
            fs::read_link(&path).unwrap().hash(key);
        } else if path.is_dir() {
            hash_tree(&path, named, key);
        } else {
            fs::read(&path).unwrap().hash(key);
        }
        0_u8.hash(key);
    }
}

pub fn try_out(version: &str) -> impl Fn(&Machine) -> Result<()> {
    let package = FILES.package(version);
    move |machine| machine.try_out(Some(&package), Some(&FILES.root()), true)
}

pub fn update(version: &str) -> impl Fn(&Machine) -> Result<()> {
    let package = FILES.package(version);
    move |machine| machine.update(Some(&package), false, true)
}

/// `version`を、電源を入れると起動するようにした本体。
pub fn installed(version: &str) -> Unit {
    let mut unit = Unit::new();
    unit.run(try_out(version)).unwrap();
    unit.log_in().unwrap();
    unit.run(Machine::install).unwrap();
    unit.expect(version);
    unit
}

// ---- 試験に使うファイル ----

pub struct Files {
    directory: PathBuf,
    /// 中のプログラムが止まっている中継と、応答するサーバーのポート。
    ports: [u16; 2],
}

pub static FILES: LazyLock<Files> = LazyLock::new(Files::make);

impl Files {
    fn make() -> Self {
        // 書き終えるのを何度も待つので、多くのPCでメモリーの中にある場所を使う
        let place = env!("CARGO_MANIFEST_DIR").replace('/', "-");
        let directory = env::temp_dir().join(place.trim_start_matches('-'));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let files = Self {
            directory: directory.canonicalize().unwrap(),
            ports: ["502 Bad Gateway", "307 Temporary Redirect"].map(serve),
        };
        let key = files.path("key");
        run(Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
            .arg(&key));

        // Debianのルートの代わり
        let root = files.path("root");
        for directory in [
            "dev",
            "proc",
            "sys",
            "run",
            "test/packages",
            "etc/kvm",
            "etc/systemd/network",
            "usr/lib",
            WANTS,
        ] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        make_programs(&root.join("test"), &files.path("site"));
        fs::write(root.join("test/packages/systemd"), "installed 1").unwrap();
        let group = files.directory.metadata().unwrap().gid();
        fs::write(
            root.join("etc/group"),
            format!("root:x:0:\nkvmd:x:{group}:\n"),
        )
        .unwrap();
        fs::create_dir(root.join("etc/open-nanokvm-atx")).unwrap();
        let public = fs::read_to_string(key.with_extension("pub")).unwrap();
        let signer = format!("release namespaces=\"open-nanokvm-atx\" {public}");
        fs::write(root.join("etc/open-nanokvm-atx/signers"), signer).unwrap();
        fs::create_dir_all(root.join("var/lib/dpkg")).unwrap();
        let status = "Package: extra\nArchitecture: all\nVersion: 2.5\n\n";
        fs::write(root.join("var/lib/dpkg/status"), status).unwrap();
        for directory in ["out", "target/debs"] {
            fs::create_dir_all(files.path(directory)).unwrap();
        }
        fs::write(files.path("target/debs/extra_2.5_all.deb"), "extra 2.5").unwrap();
        fs::write(files.path("root/released"), "").unwrap();
        run(Command::new("sh")
            .current_dir(&files.directory)
            .arg("-c")
            .arg("tar -cf target/root.tar -C root . && xz -c target/root.tar >out/root.tar.xz"));

        for (version, channel) in [("1.0.0", "stable"), ("1.1.0", "preview"), ("1.2.0", "own")] {
            files.make_package(version);
            let site = files.path("site").join(channel);
            fs::create_dir_all(&site).unwrap();
            let package = files.package(version);
            let name = package.file_name().unwrap().to_str().unwrap();
            fs::copy(&package, site.join(name)).unwrap();
            fs::copy(files.root(), site.join("root.tar.xz")).unwrap();
            let manifest = format!(r#"{{"version": "{version}", "name": "{name}"}}"#);
            fs::write(site.join("open-nanokvm-atx.json"), manifest).unwrap();
        }
        // 古いパッケージを、新しいと偽る配布元
        let old = files.path("site/old");
        run(Command::new("cp")
            .arg("-r")
            .arg(files.path("site/stable"))
            .arg(&old));
        let manifest = r#"{"version": "9.9.9", "name": "open-nanokvm-atx_1.0.0.tar.gz"}"#;
        fs::write(old.join("open-nanokvm-atx.json"), manifest).unwrap();
        files
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.directory.join(path)
    }

    fn new_directory(&self) -> Arc<Directory> {
        static LAST: AtomicU32 = AtomicU32::new(0);
        let directory = self.path(&format!("unit-{}", LAST.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&directory).unwrap();
        Arc::new(Directory(directory))
    }

    pub fn package(&self, version: &str) -> PathBuf {
        self.path(&format!("out/open-nanokvm-atx_{version}.tar.gz"))
    }

    pub fn root(&self) -> PathBuf {
        self.path("out/root.tar.xz")
    }

    fn make_package(&self, version: &str) {
        let release = self.path(version);
        for directory in ["boot", "bin"] {
            fs::create_dir_all(release.join(directory)).unwrap();
        }
        for (path, content) in [
            ("version", format!("{version}\n").into_bytes()),
            ("boot/tf-a.img", ours("tf-a")),
            ("boot/dtb.img", ours(&format!("dtb {version}"))),
            ("boot/kernel.img", ours(&format!("kernel {version}"))),
            ("bin/open-nanokvm-atx", format!("program {version}").into()),
            ("base.deb", format!("open-nanokvm-atx {version}").into()),
        ] {
            fs::write(release.join(path), content).unwrap();
        }
        // 本物のパッケージを作るもの
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../build/release.sh");
        run(Command::new("sh")
            .current_dir(&self.directory)
            .args(["-eu", script])
            .env("stage", &release)
            .env("SOURCE_DATE_EPOCH", "0"));
        self.sign(&self.package(version), "open-nanokvm-atx", "key");
    }

    pub fn sign(&self, package: &Path, purpose: &str, key: &str) {
        let content = fs::read(package).unwrap();
        let mut sign = Command::new("ssh-keygen");
        sign.args(["-q", "-Y", "sign", "-n", purpose, "-f"])
            .arg(self.path(key));
        run(sign.arg(package));
        let signature = format!("{}.sig", package.display());
        fs::write(package, [content, fs::read(&signature).unwrap()].concat()).unwrap();
        fs::remove_file(signature).unwrap();
    }
}

/// 要求を1つ受けるたびに、応答を返す。
fn serve(answer: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for client in listener.incoming() {
            let mut client = client.unwrap();
            let _ = client.read(&mut [0; 256]);
            let _ = write!(client, "HTTP/1.1 {answer}\r\n\r\n");
        }
    });
    port
}

/// 本体を変えるプログラムの代わり。ルートに移って動かされる。
fn make_programs(directory: &Path, site: &Path) {
    fs::create_dir_all(directory.join("packages")).unwrap();
    for (name, script) in [
        ("systemctl", "[ \"$*\" = reboot ] && touch run/reboot"),
        (
            "unshare",
            "shift 4; cd \"$1\"; shift; PATH=\"$PWD/test:/usr/bin\" exec \"$@\"",
        ),
        ("dpkg-deb", "cat \".$3\""),
        ("dpkg-query", "cat \"test/packages/$3\""),
        (
            "dpkg",
            r#"if [ "$1" = --compare-versions ]; then
                [ "$(printf '%s\n' "$2" "$4" | sort -V | head -n 1)" = "$4" ]
                exit
            fi
            shift 2
            if [ "$1" = --configure ]; then
                sed -i s/^half-configured/installed/ test/packages/*
                [ ! -e test/packages/broken ]
                exit
            fi
            grep -q ^installed test/packages/systemd || exit 1
            shift
            for file; do
                read -r package version < ".$file"
                printf 'installed %s' "$version" > "test/packages/$package"
                echo "$package $version" >> test/installed
            done"#,
        ),
        (
            "curl",
            r#"for url; do :; done
            case $url in
            https://github.com/*/releases/latest/download/*) file=SITE/stable/${url##*/} ;;
            https://github.com/*/releases/download/preview/*) file=SITE/preview/${url##*/} ;;
            https://example.com/*) file=SITE/${url#https://example.com/} ;;
            esac
            if [ "$1" = -f#L ]; then cp "$file" "$7"; else cat "$file"; fi"#,
        ),
    ] {
        let path = directory.join(name);
        let script = script.replace("SITE", site.to_str().unwrap());
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
    }
}

pub fn run(command: &mut Command) -> Vec<u8> {
    let output = command.output().unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?}: {error}");
    output.stdout
}

fn data(name: &str) -> Vec<u8> {
    name.bytes().cycle().take(20_000).collect()
}

pub fn ours(name: &str) -> Vec<u8> {
    let data = data(name);
    [&image::header(&data)[..], &data].concat()
}

/// ここで作ったものではないイメージ。印がなく、`features`が違う。
pub fn foreign(features: u32, name: &str) -> Vec<u8> {
    let mut image = ours(name);
    let (words, _) = image[..HEADER].as_chunks_mut();
    words[239] = [0; 4];
    words[2] = features.to_le_bytes();
    let sum = words[2..].iter().fold(0_u32, |sum, word| {
        sum.wrapping_add(u32::from_le_bytes(*word))
    });
    words[0] = sum.to_le_bytes();
    image
}
