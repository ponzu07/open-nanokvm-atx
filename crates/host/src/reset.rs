//! 工場出荷時の設定に戻す。
//!
//! 戻す範囲は純正と同じで、純正が/bootに残す設定も消す。どちらのシステムを起動しても
//! 戻っているように、純正の側でも戻す。ほかに違うのは3つ。初めのパスワードは公開されて
//! いるので、SSHを切る。PiKVMのモードには初めのパスワードがないので、NanoKVMのモードに
//! 戻す。終わったら再起動する。
//!
//! 1つが失敗しても、残りは戻す。そのときは再起動せずに、失敗したことを伝える。
//! 途中で電源が切れたときも、もう一度行えばよい。

use std::{
    fs,
    io::{self, ErrorKind},
    path::Path,
    process::Command,
};

use anyhow::{Error, Result, ensure};

use crate::settings;

/// 両方のシステムで消すもの。
const BOTH: [&str; 14] = [
    // 途中で電源が切れても、公開されているパスワードで入られないように、最初に切る
    "etc/systemd/system/multi-user.target.wants/ssh.service",
    "etc/systemd/system/sockets.target.wants/ssh.socket",
    "etc/systemd/system/sshd.service",
    // Tailscale
    "etc/systemd/system/multi-user.target.wants/tailscaled.service",
    "etc/systemd/system/tailscaled.service",
    "etc/default/tailscaled",
    "usr/bin/tailscale",
    "usr/sbin/tailscaled",
    "var/cache/tailscale",
    // NanoKVM Admin
    "etc/systemd/system/multi-user.target.wants/kvmadmin.service",
    "etc/systemd/system/kvmadmin.service",
    "etc/kvmadmin",
    "kvmadmin",
    // 画面で動かす、利用者のアプリ
    "userapp",
];

/// こちらだけで消すもの。/rootは、純正と分け合っている。
const OURS: [&str; 3] = [
    "/root/.tailscale",
    "/etc/kvmd",
    "/etc/systemd/system/pikvm.target.wants/kvmd-ipmi.service",
];

/// 純正のPiKVMのパスワード。平文でも読まれる。
const STOCK_PIKVM: [(&str, &str); 5] = [
    ("/stock/etc/kvmd/htpasswd", "admin:admin\n"),
    ("/stock/etc/kvmd/ipmipasswd", "admin:admin\n"),
    ("/stock/etc/kvmd/vncpasswd", "admin\n"),
    ("/stock/etc/kvmd/vncpasswds/admin", "admin\n"), // 新しい版の置き場所
    ("/stock/etc/kvmd/totp.secret", ""),
];

const TIME_ZONE: &str = "/usr/share/zoneinfo/Asia/Shanghai";
const EDID: &str = "/kvmcomm/edid/nanokvm-pro-2560x1440-60.bin";

pub fn run(dry: bool) -> Result<()> {
    let mut steps = Steps { dry, failed: false };
    // 終わるまで持っておき、戻しかけの設定がほかから写らないようにする
    let _stock = (!dry).then(settings::open_stock).transpose()?;

    // 動いていると、消したあとに書き直す。「*」を付けると、入っていないものは飛ばされる
    steps.command(&["systemctl", "stop", "ssh.*", "tailscaled.*", "kvmadmin.*"]);
    for root in ["/", "/stock"] {
        for path in BOTH {
            steps.delete(&Path::new(root).join(path));
        }
    }
    let ssh_is_off = !steps.failed;
    for path in OURS {
        steps.delete(Path::new(path));
    }
    // versionは、土台のパッケージのリンク
    steps.delete_in("/etc/open-nanokvm-atx", |name| name != "version");

    // 純正と分け合っているので、1回で両方から消える。場所そのものは、マウントしてあるので残す
    steps.delete_in("/etc/kvm", |_| true);
    steps.delete_in("/var/lib/tailscale", |_| true);
    steps.delete_in("/boot", |name| {
        // .server.txtは、純正がNanoKVMとPiKVMのどちらで動くか。なければNanoKVM
        ["eth.nodhcp", "hostname", ".server.txt"].contains(&name)
            || ["usb", "rndis", "ncm", "disk.", "uac2.", "force"]
                .iter()
                .any(|start| name.starts_with(start))
    });
    steps.step("/boot/usb.ncmを作る", || {
        Ok(fs::write("/boot/usb.ncm", "")?)
    });

    for (path, content) in STOCK_PIKVM {
        if Path::new(path).exists() {
            steps.step(&format!("{path}を初めの内容にする"), || {
                settings::replace(Path::new(path), content.as_bytes())
            });
        }
    }

    steps.step(
        "ホスト名を、MACアドレスから付けたものにする",
        || {
            let name = host_name(&fs::read_to_string("/sys/class/net/eth0/address")?);
            Ok(fs::write("/etc/hostname", format!("{name}\n"))?)
        },
    );
    steps.step("時間帯をAsia/Shanghaiにする", || {
        settings::replace_link(Path::new("/etc/localtime"), Path::new(TIME_ZONE))
    });
    // 公開されているパスワードにするのは、SSHを切れたときだけ
    if ssh_is_off {
        steps.command(&["sh", "-c", "echo root:sipeed | chpasswd"]);
    }
    // 写さないと、次の起動のときに、前のものが純正から戻ってくる
    steps.step(
        "ホスト名、時間帯、パスワードを純正に写す",
        || settings::copy(settings::OURS, settings::STOCK),
    );
    steps.step("EDIDを2560x1440、60Hzのものにする", || {
        Ok(fs::write("/proc/lt6911_info/edid", fs::read(EDID)?)?)
    });

    if !steps.failed {
        // 画面が消えたのを見て、すぐに電源を切られてもよいようにする
        steps.command(&["sync"]);
        steps.command(&["systemctl", "reboot"]);
    }
    ensure!(!steps.failed, "戻せなかったものがある");
    Ok(())
}

/// 純正が最初の起動で付ける名前。MACアドレスの終わりの2つを使う。
fn host_name(mac: &str) -> String {
    let end: String = mac.trim().split(':').skip(4).collect();
    format!("kvm-{end}")
}

/// することを1行ずつ出しながら行う。dryなら、出すだけで、何も変えない。
struct Steps {
    dry: bool,
    failed: bool,
}

impl Steps {
    fn step(&mut self, what: &str, action: impl FnOnce() -> Result<()>) {
        println!("{what}");
        if !self.dry
            && let Err(error) = action()
        {
            self.fail(what, &error);
        }
    }

    fn fail(&mut self, what: &str, error: &Error) {
        eprintln!("{what}: {error:#}");
        self.failed = true;
    }

    fn command(&mut self, words: &[&str]) {
        self.step(&words.join(" "), || {
            let status = Command::new(words[0]).args(&words[1..]).status()?;
            ensure!(status.success(), "{status}");
            Ok(())
        });
    }

    fn delete(&mut self, path: &Path) {
        let what = format!("{}を消す", path.display());
        let remove = match path.symlink_metadata() {
            Ok(found) if found.is_dir() => fs::remove_dir_all,
            Ok(_) => fs::remove_file,
            Err(error) if error.kind() == ErrorKind::NotFound => return,
            Err(error) => return self.fail(&what, &error.into()),
        };
        self.step(&what, || Ok(remove(path)?));
    }

    /// 場所は残して、中身だけを消す。
    fn delete_in(&mut self, directory: &str, chosen: impl Fn(&str) -> bool) {
        match fs::read_dir(directory).and_then(Iterator::collect::<io::Result<Vec<_>>>) {
            Ok(entries) => {
                for entry in entries {
                    if chosen(&entry.file_name().to_string_lossy()) {
                        self.delete(&entry.path());
                    }
                }
            }
            Err(error) => self.fail(directory, &error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::host_name;

    #[test]
    fn takes_the_host_name_from_the_mac_address() {
        assert_eq!(host_name("02:00:00:00:0a:bc\n"), "kvm-0abc");
    }
}
