//! カーネルに埋め込む最初のプログラム。eMMCにあるDebianのルートへ移り、systemdに替わる。
//!
//! 移れなければ、理由をカーネルのログに残して再起動する。「起動してよい」の印はまだ
//! ないので、次は、前に動いていたリリースか純正が起動する。

use std::{
    convert::Infallible,
    fs::{self, OpenOptions},
    os::unix::{fs::symlink, process::CommandExt},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use rustix::{
    mount::{MountFlags, UnmountFlags, mount, mount_bind, mount_move, mount_remount, unmount},
    process::{chdir, chroot},
    stdio::{dup2_stderr, dup2_stdout},
    system::{RebootCommand, reboot},
};

/// 純正のルートがある区画。Debianのルートは、その中の1つのディレクトリに置く。
const DISK: &str = "/dev/mmcblk0p17";
const ROOT: &str = "/disk/open-nanokvm-atx/root";
const RELEASES: &str = "/var/lib/open-nanokvm-atx/releases";
/// このカーネルと組になるリリース。ビルドのときに渡す。
const RELEASE: Option<&str> = option_env!("RELEASE");

fn main() {
    let Err(error) = switch();
    println!("init: {error:#}");
    let _ = reboot(RebootCommand::Restart);
    loop {
        thread::park();
    }
}

fn switch() -> Result<Infallible> {
    let flags = MountFlags::NOSUID | MountFlags::NOEXEC;
    mount("devtmpfs", "/dev", "devtmpfs", flags, None).context("/dev")?;

    // 標準出力をカーネルのログにつなぐ。シリアルと、再起動後も残るメモリーに出る
    let log = OpenOptions::new().write(true).open("/dev/kmsg")?;
    dup2_stdout(&log)?;
    dup2_stderr(&log)?;

    // 読み取り専用のまま渡す。systemdが検査(fsck)をしてから、書き込めるようにする
    let start = Instant::now();
    while !Path::new(DISK).exists() && start.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(20)); // eMMCの検出は、initの起動後も続く
    }
    let flags = MountFlags::RDONLY | MountFlags::NOATIME;
    mount(DISK, "/disk", "ext4", flags, c"errors=remount-ro").context(DISK)?;

    // e2fsckは、/proc/mountsの中でこの区画の最初に出てくるものが/でないと、使用中とみなして
    // 検査しない。並びはマウントした順なので、/stockは/のあとに作り直す
    mount_bind(ROOT, "/root").context(ROOT)?;
    mount_bind("/disk", "/root/stock").context("/stock")?;
    unmount("/disk", UnmountFlags::empty())?;
    // 純正のsudoなどは、もう更新されない。穴が見つかっても、rootになるのに使えないようにする
    let flags = MountFlags::BIND | MountFlags::RDONLY | MountFlags::NOSUID | MountFlags::NODEV;
    mount_remount("/root/stock", flags, c"").context("/stock")?;
    mount_move("/dev", "/root/dev")?;

    // systemdは、マウント済みの/runをそのまま使う。土台のリンクは、ここを通ってリリースを指す
    let release = format!(
        "{RELEASES}/{}",
        RELEASE.context("RELEASEを渡さずにビルドした")?
    );
    fs::metadata(format!("/root{release}")).context(release.clone())?;
    let flags = MountFlags::NOSUID | MountFlags::NODEV;
    mount("tmpfs", "/root/run", "tmpfs", flags, c"mode=0755,size=20%").context("/run")?;
    fs::create_dir("/root/run/open-nanokvm-atx")?;
    symlink(release, "/root/run/open-nanokvm-atx/release")?;

    fs::remove_file("/init")?; // RAMを空ける
    chdir("/root")?;
    mount_move(".", "/")?;
    chroot(".")?;
    chdir("/")?;
    Err(Command::new("/sbin/init").exec()).context("/sbin/init")
}
