//! 本体の/dataと、PCにはドライブとして見せる仮想ディスク(exFATのイメージ)。
//!
//! どちらも純正のシステムと共有する。/stockは読み取り専用で見えていて、その中のイメージを直接使うと、
//! 警告もなく読み取り専用になる。だから、書き込めるbindマウントを/exfat.imgに作って、そちらを使う。
//! サーバーは/exfat.imgの有無でディスクの有無を知るので、イメージがない間は/exfat.imgも消しておく。

use std::{
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, symlink},
    path::Path,
    thread,
};

use anyhow::{Context, Result, bail, ensure};
use rustix::{
    fs::{statfs, statvfs},
    mount::{
        MountFlags, MountPropagationFlags, UnmountFlags, mount_bind, mount_change, mount_remount,
        unmount,
    },
    thread::{UnshareFlags, unshare_unsafe},
};

use crate::{Root, command};

const IMAGE: &str = "/stock/exfat.img";
const VISIBLE_IMAGE: &str = "/exfat.img";
/// イメージを、ブロックデバイスとして見せるループデバイス(/dev/loop0など)へのリンク。
const DEVICE: &str = "/run/usbdev.disk";
const DIRECTORY: &str = "/stock/data";
const DATA: &str = "/data";

/// 純正と同じで、この大きさをシステムに残し、イメージがこれより小さくなるなら作らない。
const RESERVE: u64 = 5 << 30;

pub fn run(root: &Root, verb: &str) -> Result<()> {
    show_directory(root)?;
    match verb {
        // 作るのは、利用者がページで確かめたあとだけ。起動のときはrestartを使う
        "start" => {
            if !Path::new(IMAGE).exists() {
                create()?;
            }
            show_image(root)
        }
        "stop" => hide_image(),
        // PCが書いた内容を読み直す
        "restart" => {
            hide_image()?;
            show_image(root)
        }
        "remove" => {
            hide_image()?;
            if Path::new(IMAGE).exists() {
                change_stock(|| Ok(fs::remove_file(IMAGE)?))?;
            }
            show_image(root)
        }
        _ => bail!(crate::USAGE),
    }
}

/// 本体が書いたばかりのファイルを、イメージに入れる。何もしなければ、入るまで30秒ほどかかる。
/// イメージもeMMCに書き終えて、あとで/dataを外すときに待たないようにする。
pub fn flush() -> Result<()> {
    if is_image_mounted()? {
        // exFATは、remountされると、全部を書いて、使用中の印を消す。印があると、PCは検査を勧める
        mount_remount(DATA, MountFlags::NOATIME, c"iocharset=utf8")?;
        File::open(VISIBLE_IMAGE)?.sync_all()?;
    }
    Ok(())
}

/// 一番下はいつもディレクトリーで、イメージはその上に重ねる。
fn show_directory(root: &Root) -> Result<()> {
    if !Path::new(DIRECTORY).exists() {
        change_stock(|| Ok(fs::create_dir(DIRECTORY)?))?;
    }
    if is_image_mounted()? {
        return Ok(());
    }
    if !is_same(DIRECTORY, DATA) {
        bind_writable(DIRECTORY, DATA)?;
    }
    if is_pikvm(root) {
        command("install", &["-d", "-g", "kvmd", "-m", "2775", DATA])?;
    }
    Ok(())
}

fn show_image(root: &Root) -> Result<()> {
    if !Path::new(IMAGE).exists() {
        // PCに見せている間に消されたものは、開いたまま名前だけなくなっている
        let _ = unmount(VISIBLE_IMAGE, UnmountFlags::DETACH);
        // マウント先として作った空のファイル。利用者が置いたものなら、中身がある
        if fs::metadata(VISIBLE_IMAGE).is_ok_and(|file| file.len() == 0) {
            fs::remove_file(VISIBLE_IMAGE).context(VISIBLE_IMAGE)?;
        }
        return Ok(());
    }
    if !is_same(IMAGE, VISIBLE_IMAGE) {
        File::options()
            .append(true)
            .create(true)
            .open(VISIBLE_IMAGE)
            .context(VISIBLE_IMAGE)?;
        bind_writable(IMAGE, VISIBLE_IMAGE)?;
    }
    if is_image_mounted()? {
        return Ok(());
    }
    let owner = if is_pikvm(root) {
        "gid=kvmd,fmask=0002,dmask=0002"
    } else {
        "fmask=0022,dmask=0022"
    };
    // noatimeがないと、本体がファイルを読むだけで、前に読んだままの一覧を書き戻し、
    // PCが書いたファイルを消すことがある
    let options = format!("noatime,iocharset=utf8,{owner}");
    let device = command("losetup", &["--find", "--show", VISIBLE_IMAGE])?;
    let device = device.trim_end();
    // 「mount -o loop」だと、/dev/loop0という名前でマウントされ、systemdは、そのデバイスが消えると外す。
    // 読み直すと、消えてすぐにまた現れるので、マウントし直したものまで外すことがある
    let _ = fs::remove_file(DEVICE);
    symlink(device, DEVICE).context(DEVICE)?;
    let mounted = command(
        "mount",
        &["-c", "-t", "exfat", "-o", &options, DEVICE, DATA], // -cは、リンクをたどらない
    );
    // /dataを外したときに、ループデバイスも消えるようにする
    command("losetup", &["--detach", device])?;
    mounted.map(drop)
}

/// 開いているファイルがあれば失敗する。無理に外すと、同じイメージを2重に使って壊しかねない。
fn hide_image() -> Result<()> {
    if is_image_mounted()? {
        unmount(DATA, UnmountFlags::empty()).context("/dataが使われている")?;
    }
    Ok(())
}

fn create() -> Result<()> {
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    if let Some(path) = mounted_in_data(&mounts) {
        bail!("{path}に何かがマウントされている。その中身まで消してしまうので、作らない");
    }
    let space = statvfs("/stock")?;
    let size = image_size(space.f_bavail * space.f_frsize)?;
    change_stock(|| {
        let new = "/stock/exfat.img.new";
        let result = format(new, size).and_then(|()| {
            // ページで断ったとおり、/dataの中身は消す。イメージに名前を付ける前に消すので、
            // 途中で電源が切れても、見えなくなったファイルが場所を取り続けることはない
            for entry in fs::read_dir(DIRECTORY)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    fs::remove_dir_all(entry.path())?;
                } else {
                    fs::remove_file(entry.path())?;
                }
            }
            fs::rename(new, IMAGE)?;
            Ok(File::open("/stock")?.sync_all()?)
        });
        if result.is_err() {
            let _ = fs::remove_file(new);
        }
        result
    })
}

fn format(path: &str, size: u64) -> Result<()> {
    let file = File::create(path)?;
    file.set_len(size)?;
    command("mkfs.exfat", &[path])?;
    Ok(file.sync_all()?)
}

fn image_size(free: u64) -> Result<u64> {
    const GIB: u64 = 1 << 30;
    ensure!(
        free >= 2 * RESERVE,
        "空きが足りない(要る{}GiB、ある{}GiB)",
        2 * RESERVE / GIB,
        free / GIB
    );
    Ok(free - RESERVE)
}

/// イメージを置いたNASなどが、/dataの下にマウントされていれば、その場所。
fn mounted_in_data(mountinfo: &str) -> Option<&str> {
    mountinfo
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .find(|path| path.starts_with("/data/") || path.starts_with("/stock/data/"))
}

/// このスレッドからだけ/stockに書けるようにして、workを行う。
fn change_stock(work: impl FnOnce() -> Result<()> + Send) -> Result<()> {
    let result = thread::scope(|scope| {
        scope
            .spawn(|| {
                private_mounts()?;
                mount_change(
                    "/",
                    MountPropagationFlags::PRIVATE | MountPropagationFlags::REC,
                )?;
                mount_remount("/stock", MountFlags::BIND, c"")?;
                work()
            })
            .join()
    });
    result
        .expect("パニックはプロセスを終わらせる")
        .context("/stock")
}

#[allow(unsafe_code)]
fn private_mounts() -> io::Result<()> {
    // SAFETY: 分けるのはマウントだけで、ファイル記述子の表はほかのスレッドと同じまま
    Ok(unsafe { unshare_unsafe(UnshareFlags::NEWNS) }?)
}

fn bind_writable(source: &str, target: &str) -> Result<()> {
    mount_bind(source, target)
        .and_then(|()| mount_remount(target, MountFlags::BIND, c""))
        .with_context(|| target.to_owned())
}

fn is_same(a: &str, b: &str) -> bool {
    let id = |path| fs::metadata(path).map(|file| (file.dev(), file.ino())).ok();
    id(a).is_some() && id(a) == id(b)
}

fn is_image_mounted() -> Result<bool> {
    const EXFAT_SUPER_MAGIC: i64 = 0x2011_BAB0;
    Ok(statfs(DATA).context(DATA)?.f_type as i64 == EXFAT_SUPER_MAGIC)
}

/// PiKVMのプログラムは、rootではなくkvmdグループの利用者として/dataを使う。
fn is_pikvm(root: &Root) -> bool {
    root.setting("/etc/open-nanokvm-atx/server.txt").as_deref() == Some("pikvm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_5_gib_and_refuses_less_than_5_gib() {
        assert_eq!(image_size(24 << 30).unwrap(), 19 << 30);
        assert_eq!(image_size(10 << 30).unwrap(), 5 << 30);
        assert!(image_size((10 << 30) - 1).is_err());
        assert!(image_size(0).is_err());
    }

    #[test]
    fn notices_what_is_mounted_in_data() {
        let own = "28 1 254:0 /data /data rw,relatime shared:1 - ext4 /dev/root rw
29 28 7:0 / /data rw,relatime shared:9 - exfat /dev/loop0 rw
30 1 254:0 / /stock ro,relatime shared:1 - ext4 /dev/root rw";
        assert_eq!(mounted_in_data(own), None);
        let nas = format!("{own}\n31 28 0:40 / /data/nas rw shared:12 - fuse.sshfs nas: rw");
        assert_eq!(mounted_in_data(&nas), Some("/data/nas"));
    }
}
