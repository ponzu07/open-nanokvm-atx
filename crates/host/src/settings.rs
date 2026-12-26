//! 純正のシステムと同じに保つ設定のうち、bindマウントで分け合えないもの。
//!
//! 書き換えるプログラム(passwd、timedatectl、hostnamectl)が、ファイルを作り直して
//! 置き換えるので、写しを持つ。起動のときに純正側から写し、こちらで変わったら書き戻す。

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{ErrorKind, Write},
    mem::MaybeUninit,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, chown, symlink},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use rustix::{
    fs::inotify::{self, CreateFlags, WatchFlags},
    mount::{MountFlags, mount_remount},
    system::sethostname,
};

pub const STOCK: &str = "/stock/etc";
pub const OURS: &str = "/etc";
/// マウントして分け合うものと、作るときの権限。純正を初期化すると消えることがある。
const SHARED: [(&str, u32); 4] = [
    ("etc/kvm", 0o755),
    ("root", 0o700),
    ("data", 0o755),
    ("var/lib/tailscale", 0o700),
];

/// 起動の早いうちに、純正側から写す。
pub fn import() -> Result<()> {
    let _lock = open_stock()?;
    for (directory, mode) in SHARED {
        let path = Path::new("/stock").join(directory);
        let made = DirBuilder::new().recursive(true).mode(mode).create(path);
        report(directory, made.map_err(Into::into));
    }
    // 1つが壊れていても、残りを写して、起動を続ける
    let _ = copy(STOCK, OURS);
    report("sethostname", set_host_name());
    Ok(())
}

/// こちらで変わったものを、純正側へ書き戻す。
pub fn export() -> Result<()> {
    let _lock = open_stock()?;
    copy(OURS, STOCK)
}

/// 変わるたびに書き戻す。写している間の変更も、カーネルが覚えていて、次の回で写る。
pub fn watch() -> Result<()> {
    let changes = inotify::init(CreateFlags::CLOEXEC)?;
    // リンクを消して作り直したときは、CREATEだけが来る
    let flags = WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_TO | WatchFlags::CREATE;
    inotify::add_watch(&changes, OURS, flags)?;
    loop {
        // 今は書き戻せなくても、次の変更でまた試す
        report("export", export());
        inotify::Reader::new(&changes, &mut [MaybeUninit::uninit(); 4096]).next()?;
    }
}

/// /stockは読み取り専用で見えている。このサービスの名前空間(PrivateMounts)だけで書けるようにする。
/// 同時に動くと、書きかけのファイルを取り合うので、返すファイルを閉じるまで、ほかを待たせる。
pub fn open_stock() -> Result<File> {
    let lock = File::create("/run/nanokvm-settings.lock")?;
    lock.lock()?;
    let flags = MountFlags::BIND | MountFlags::NOSUID | MountFlags::NODEV;
    mount_remount("/stock", flags, c"").context("/stock")?;
    Ok(lock)
}

/// 1つが壊れていても、残りは写す。
pub fn copy(from: &str, to: &str) -> Result<()> {
    let (from, to) = (Path::new(from), Path::new(to));
    let copied = [
        ("hostname", copy_file as fn(&Path, &Path) -> Result<()>),
        ("localtime", copy_link),
        ("shadow", copy_password),
    ]
    .map(|(name, copy)| report(name, copy(&from.join(name), &to.join(name))));
    ensure!(!copied.contains(&false), "写せなかったものがある");
    Ok(())
}

/// 失敗したら、理由をログに残して、falseを返す。
fn report(what: &str, result: Result<()>) -> bool {
    if let Err(error) = &result {
        eprintln!("{what}: {error:#}");
    }
    result.is_ok()
}

/// systemdは、写す前の名前を読み終えている。
fn set_host_name() -> Result<()> {
    Ok(sethostname(
        fs::read_to_string("/etc/hostname")?.trim().as_bytes(),
    )?)
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let content = fs::read(from)?;
    // サーバーは、空にしてから書き直す。その間か、そこで電源が切れたあとの中身は写さない
    ensure!(!content.is_empty(), "{}が空", from.display());
    replace(to, &content)
}

fn copy_link(from: &Path, to: &Path) -> Result<()> {
    replace_link(to, &fs::read_link(from)?)
}

pub fn replace_link(path: &Path, target: &Path) -> Result<()> {
    if fs::read_link(path).is_ok_and(|old| old == target) {
        return Ok(());
    }
    let new = path.with_extension("new");
    remove(&new)?;
    symlink(target, &new)?;
    Ok(fs::rename(&new, path)?)
}

fn copy_password(from: &Path, to: &Path) -> Result<()> {
    let text = with_password(&fs::read_to_string(to)?, &fs::read_to_string(from)?)?;
    replace(to, text.as_bytes())
}

/// rootのパスワードのハッシュと変更日だけを、もう一方のものにする。
fn with_password(text: &str, source: &str) -> Result<String> {
    let root = |line: &&str| line.starts_with("root:");
    let theirs = source.lines().find(root).context("rootの行がない")?;
    let theirs: Vec<_> = theirs.split(':').take(3).collect();
    ensure!(theirs.len() == 3, "rootの行の形が違う");
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match line.splitn(4, ':').nth(3) {
            Some(rest) if root(&line) => out += &format!("{}:{rest}\n", theirs.join(":")),
            _ => out += &format!("{line}\n"),
        }
    }
    Ok(out)
}

/// 持ち主と権限を保って置き換える。途中で電源が切れても、前のものか新しいものが残る。
pub fn replace(path: &Path, content: &[u8]) -> Result<()> {
    if fs::read(path)? == content {
        return Ok(());
    }
    let new = path.with_extension("new");
    remove(&new)?;
    let old = fs::metadata(path)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    file.set_permissions(old.permissions())?;
    chown(&new, Some(old.uid()), Some(old.gid()))?;
    file.write_all(content)?;
    file.sync_all()?;
    Ok(fs::rename(&new, path)?)
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::with_password;

    #[test]
    fn takes_only_roots_password() {
        let ours = "root:*:20000:0:99999:7:::\nsshd:!*:20000::::::\n";
        let theirs = "daemon:x:1:0:99999:7:::\nroot:$y$j9T$a$b:20812:1:2:3:::\n";
        assert_eq!(
            with_password(ours, theirs).unwrap(),
            "root:$y$j9T$a$b:20812:0:99999:7:::\nsshd:!*:20000::::::\n"
        );
        assert!(with_password(ours, "daemon:x:1::::::\n").is_err());
        assert!(with_password(ours, "root:x\n").is_err());
    }
}
