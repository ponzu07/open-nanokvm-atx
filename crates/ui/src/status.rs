//! 本体のつながり具合と、動いているサーバー。

use std::{fs, path::Path};

use if_addrs::IfAddr;

pub struct Status {
    /// NanoKVMではなく、PiKVMが動いている。
    pub pikvm: bool,
    /// LANのケーブルがつながっている。
    pub eth: bool,
    /// 無線の装置がなければNone。
    pub wifi: Option<bool>,
    /// 映像を取り込むチップがつながっている。PCのケーブルの抜き差しは、本体からは分からない。
    pub hdmi: bool,
    /// PCがキーボードとマウスを認識している。
    pub hid: bool,
    /// 届いている映像の幅と高さ。
    pub size: Option<(u32, u32)>,
    /// IPv4アドレスと、その見出し。
    pub addresses: Vec<(&'static str, String)>,
}

impl Status {
    pub fn read() -> Self {
        let mut status = Self::files(Path::new("/"));
        for interface in if_addrs::get_if_addrs().unwrap_or_default() {
            let IfAddr::V4(address) = interface.addr else {
                continue;
            };
            if interface.name == "eth0" {
                status.addresses.push(("E IP:", address.ip.to_string()));
            } else if wireless(&Path::new("/sys/class/net").join(interface.name)) {
                status.addresses.push(("W IP:", address.ip.to_string()));
            }
        }
        status
    }

    fn files(root: &Path) -> Self {
        let read = |path: &Path| {
            let text = fs::read_to_string(path).unwrap_or_default();
            text.trim_end().to_owned()
        };
        let entries = |path: &str| {
            let entries = fs::read_dir(root.join(path)).into_iter().flatten();
            entries.flatten().map(|entry| entry.path())
        };
        let connected = |interface: &Path| read(&interface.join("carrier")) == "1";
        let receiver = |name: &str| read(&root.join("proc/lt6911_info").join(name));
        let length = |name: &str| receiver(name).parse().ok().filter(|&length| length > 0);
        Self {
            pikvm: read(&root.join("etc/open-nanokvm-atx/server.txt")) == "pikvm",
            eth: connected(&root.join("sys/class/net/eth0")),
            wifi: entries("sys/class/net")
                .find(|interface| wireless(interface))
                .map(|interface| connected(&interface)),
            hdmi: receiver("hdmi_rx_status") == "access",
            // PCがスリープしている間も、つながったままで、キーで起こせる
            hid: entries("sys/class/udc").any(|controller| {
                ["configured", "suspended"].contains(&read(&controller.join("state")).as_str())
            }),
            size: length("width").zip(length("height")),
            addresses: Vec::new(),
        }
    }
}

fn wireless(interface: &Path) -> bool {
    interface.join("phy80211").exists()
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    /// カーネルのファイルを並べて読ませる。
    fn read(name: &str, files: &[(&str, &str)]) -> Status {
        let root = env::temp_dir().join(format!("nanokvm-ui-{name}-{}", process::id()));
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let status = Status::files(&root);
        let _ = fs::remove_dir_all(root);
        status
    }

    #[test]
    fn everything_connected() {
        let status = read(
            "connected",
            &[
                ("sys/class/net/eth0/carrier", "1\n"),
                ("sys/class/net/lo/carrier", "1\n"),
                ("sys/class/udc/8000000.usb/state", "configured\n"),
                ("proc/lt6911_info/hdmi_rx_status", "access\n"),
                ("proc/lt6911_info/width", "2560\n"),
                ("proc/lt6911_info/height", "1440\n"),
            ],
        );
        assert!(status.eth && status.hid && status.hdmi && !status.pikvm);
        assert_eq!((status.wifi, status.size), (None, Some((2560, 1440))));
    }

    #[test]
    fn nothing_connected() {
        let status = read(
            "nothing",
            &[
                ("sys/class/net/eth0/carrier", "0\n"),
                ("sys/class/net/wlan0/carrier", "0\n"),
                ("sys/class/net/wlan0/phy80211/index", "0\n"),
                ("sys/class/udc/8000000.usb/state", "not attached\n"),
                ("proc/lt6911_info/hdmi_rx_status", "extract\n"),
                ("proc/lt6911_info/width", "0\n"),
                ("proc/lt6911_info/height", "0\n"),
            ],
        );
        assert!(!status.eth && !status.hid && !status.hdmi);
        assert_eq!((status.wifi, status.size), (Some(false), None));
    }

    #[test]
    fn missing_files_mean_not_connected() {
        let status = read("missing", &[]);
        assert!(!status.eth && !status.hid && !status.hdmi && !status.pikvm);
        assert_eq!((status.wifi, status.size), (None, None));
    }

    #[test]
    fn a_sleeping_pc_changes_only_the_size() {
        let status = read(
            "sleeping",
            &[
                ("sys/class/udc/8000000.usb/state", "suspended\n"),
                ("proc/lt6911_info/hdmi_rx_status", "access\n"),
                ("proc/lt6911_info/width", "0\n"),
                ("proc/lt6911_info/height", "0\n"),
            ],
        );
        assert!(status.hid && status.hdmi);
        assert_eq!(status.size, None);
    }

    #[test]
    fn the_choice_of_the_server_is_read() {
        // 公式のサーバーは改行を付けない
        for (choice, pikvm) in [("pikvm", true), ("pikvm\n", true), ("nanokvm", false)] {
            let status = read("choice", &[("etc/open-nanokvm-atx/server.txt", choice)]);
            assert_eq!(status.pikvm, pikvm, "{choice}");
        }
    }
}
