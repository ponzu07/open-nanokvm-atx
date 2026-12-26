//! USB越しのネットワーク。PCへのアドレスの配布などは、systemd-networkdに任せる。
//!
//! アドレスは純正と同じ計算で決める。PCには、どちらのシステムでも同じ機器に見える。

use std::{fmt::Write, fs, net::Ipv4Addr};

use anyhow::Result;
use sha2::{Digest, Sha512};

use crate::{Root, command};

/// (/bootのファイル名に使う名前、configfsでの名前)。この順に作る。
const MODES: [(&str, &str); 2] = [("rndis", "rndis.usb0"), ("ncm", "ncm.usb0")];

pub struct Network {
    pub mode: &'static str,
    pub function: &'static str,
    /// MACアドレス。1つのケーブルの両端なので、PC側と本体側の2つが要る
    pub host: String,
    pub device: String,
    address: Ipv4Addr,
    prefix: u32,
    /// PCからアドレスをもらう
    client: bool,
    dns: Option<String>,
    /// PCの通信を通す先のインターフェース
    forward: Option<String>,
}

/// /bootの印がある種類。
pub fn requested(root: &Root) -> Vec<Network> {
    MODES
        .into_iter()
        .filter(|(mode, _)| root.exists(&format!("/boot/usb.{mode}")))
        .map(|(mode, function)| Network::new(root, mode, function))
        .collect()
}

/// systemd-networkdと転送の設定を、これだけにする。
/// 失敗しても、キーボードやドライブは使えるので、記録して先へ進む。
/// systemctlの返事は、システムが忙しいと遅い。だから、PCから外している間には呼ばない。
pub fn apply(root: &Root, networks: &[Network]) {
    if let Err(error) = try_apply(root, networks) {
        root.note(&format!("USB越しのネットワークの設定: {error:#}"));
    }
}

fn try_apply(root: &Root, networks: &[Network]) -> Result<()> {
    let changed: Vec<_> = MODES
        .into_iter()
        .map(|(mode, function)| {
            let path = root.path(&format!("/run/systemd/network/10-usb-{mode}.network"));
            // /bootのファイルで変えられるので、カーネルが受け付けた値を読む。作れなかったものには、ない
            let address = format!("/sys/kernel/config/usb_gadget/g0/functions/{function}/dev_addr");
            let network = networks.iter().find(|network| network.mode == mode);
            let file = network
                .zip(root.setting(&address))
                .map(|(network, address)| network.networkd(&address));
            (path, file)
        })
        .filter(|(path, file)| *file != fs::read_to_string(path).ok())
        .collect();
    // つなぎ直したインターフェースは、前と同じ設定なら、systemd-networkdが自分で見つける。
    // サーバーはつないだ直後にイメージを入れるので、要らないことで待たせない
    if changed.is_empty() {
        return Ok(());
    }
    // 転送を断れないなら、ネットワークも使わせない。次に呼ばれたときに、またここから試す
    command("nft", &[&rules(networks)])?;
    if networks.iter().any(|network| network.forward.is_some()) {
        fs::write(root.path("/proc/sys/net/ipv4/ip_forward"), "1")?;
    }
    fs::create_dir_all(root.path("/run/systemd/network"))?;
    for (path, file) in changed {
        match file {
            Some(file) => fs::write(path, file)?,
            None => fs::remove_file(path)?,
        }
    }
    // 起動の途中でまだ動いていなければ、動き始めたときに読む
    command(
        "systemctl",
        &[
            "--no-block",
            "try-reload-or-restart",
            "systemd-networkd.service",
        ],
    )?;
    Ok(())
}

/// USBの先のPCの通信は、.forwardのインターフェースへだけ、本体のアドレスに変えて通す。
/// 転送は、VPNなどのために本体全体で入っていることがある。だから、.forwardがなくても、ほかは断る。
fn rules(networks: &[Network]) -> String {
    let (mut forward, mut postrouting) = (String::new(), String::new());
    for to in networks.iter().flat_map(|network| &network.forward) {
        forward += &format!(
            "iifname \"usb*\" oifname \"{to}\" accept
iifname \"{to}\" oifname \"usb*\" ct state established,related accept
"
        );
        postrouting += &format!("iifname \"usb*\" oifname \"{to}\" masquerade\n");
    }
    format!(
        "destroy table inet usbdev
table inet usbdev {{
chain forward {{
type filter hook forward priority filter
{forward}iifname \"usb*\" drop
oifname \"usb*\" drop
}}
chain postrouting {{
type nat hook postrouting priority srcnat
{postrouting}}}
}}"
    )
}

impl Network {
    fn new(root: &Root, mode: &'static str, function: &'static str) -> Self {
        let setting = |name: &str| root.setting(&format!("/boot/{mode}.{name}"));
        let key = root.setting("/device_key").unwrap_or_else(|| {
            root.note("/device_keyがないので、USBのアドレスはどの本体とも同じになる");
            String::new()
        });
        let (mac, mut address) = derive(&key, mode);
        let mut prefix = 24;
        if let Some(text) = setting("ipv4") {
            if let Some(parsed) = parse_address(&text) {
                (address, prefix) = parsed;
            } else {
                root.note(&format!("/boot/{mode}.ipv4を使えない: {text}"));
            }
        }
        let client = root.exists(&format!("/boot/{mode}.dhcp"));
        // PCからアドレスをもらうときは、PCの方がルーターになる
        let forward = setting("forward").filter(|name| {
            // nftは「*」を、ほかのインターフェースにも合う印として読む
            let valid = name.len() < 16
                && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
            if !valid {
                root.note(&format!("/boot/{mode}.forwardを使えない: {name}"));
            }
            valid && !client
        });
        let dns = setting("dns").and_then(|text| {
            let servers: Vec<_> = text.split_whitespace().collect();
            let valid = servers
                .iter()
                .all(|server| server.parse::<Ipv4Addr>().is_ok());
            if !valid {
                root.note(&format!("/boot/{mode}.dnsを使えない: {text}"));
            }
            valid.then(|| servers.join(" "))
        });
        Self {
            mode,
            function,
            host: format!("{mac}:01"),
            device: format!("{mac}:02"),
            address,
            prefix,
            client,
            dns: dns.or(forward.as_ref().map(|_| "8.8.8.8 8.8.4.4".to_owned())),
            forward,
        }
    }

    /// 最初のアドレス。
    fn start(&self) -> u32 {
        u32::from(self.address) & (u32::MAX << (32 - self.prefix))
    }

    fn networkd(&self, device: &str) -> String {
        // PCがルーターを名乗っても、本体の通信をPCへ向けない
        let mut file = format!(
            "[Match]
MACAddress={device}

[Link]
RequiredForOnline=no

[Network]
IPv6AcceptRA=no
"
        );
        if self.client {
            // LANにつながっている間は、LANの経路を使う
            return file + "DHCP=ipv4\n\n[DHCPv4]\nRouteMetric=2048\n";
        }
        let _ = write!(
            file,
            "Address={}/{}
DHCPServer=yes

[DHCPServer]
DefaultLeaseTimeSec=864000
MaxLeaseTimeSec=864000
EmitNTP=no
EmitTimezone=no
",
            self.address, self.prefix
        );
        if self.prefix <= 24 {
            // 純正と同じ、末尾が100から200まで
            let first = u32::from(self.address) & !0xff | 100;
            let offset = first - self.start();
            let _ = writeln!(file, "PoolOffset={offset}\nPoolSize=101");
        }
        // 転送しないときにルーターを名乗ると、PCの通信が行き止まりに入る
        file += &match &self.forward {
            // 転送先は、systemd-networkdには要らない。変わったことがファイルに表れるように書く
            Some(to) => format!("# {to}へ転送する\nEmitRouter=yes\n"),
            None => "EmitRouter=no\n".to_owned(),
        };
        match &self.dns {
            Some(dns) => file + &format!("DNS={dns}\n"),
            None => file + "EmitDNS=no\n",
        }
    }
}

/// 純正と同じ計算で、MACアドレスの先頭5バイトと、本体側のIPアドレスを決める。
fn derive(key: &str, mode: &str) -> (String, Ipv4Addr) {
    let id = format!("ax_uid: 0x{key}\n");
    let mac = Sha512::digest(format!("{id}{mode}\n"));
    let first = mac[0] & 0xfe | 0x02; // 1台を表す、自分で決めたアドレス
    let mac = format!(
        "{first:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[1], mac[2], mac[3], mac[4]
    );

    let hash = Sha512::digest(&id);
    let ncm = mode == "ncm";
    let (mut second, mut third) = (u32::from(hash[0]), u32::from(hash[1]));
    if ncm {
        third += 1;
    }
    if second == third {
        second += if ncm { 1 } else { 2 };
    }
    if second >= 255 {
        second = if ncm { 253 } else { 252 };
    }
    if third >= 255 {
        third = if ncm { 254 } else { 251 };
    }
    (
        mac,
        Ipv4Addr::from(10 << 24 | second << 16 | third << 8 | 1),
    )
}

/// 「10.10.10.1/24」の形を読む。長さがなければ24とみなす。
fn parse_address(text: &str) -> Option<(Ipv4Addr, u32)> {
    let (address, prefix) = text.split_once('/').unwrap_or((text, "24"));
    let prefix = prefix
        .parse()
        .ok()
        .filter(|prefix| (8..=30).contains(prefix))?;
    Some((address.parse().ok()?, prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(files: &[(&str, &str)]) -> Network {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::new(directory.path());
        fs::create_dir(root.path("/boot")).unwrap();
        fs::write(root.path("/device_key"), "0123456789abcdef\n").unwrap();
        for (name, content) in files {
            fs::write(root.path("/boot").join(name), content).unwrap();
        }
        Network::new(&root, "ncm", "ncm.usb0")
    }

    /// networkdの設定のうち、名前がnameで始まる行。
    fn lines(files: &[(&str, &str)], name: &str) -> Vec<String> {
        let file = network(files).networkd("02:00:5e:10:00:02");
        let lines = file.lines().filter(|line| line.starts_with(name));
        lines.map(str::to_owned).collect()
    }

    /// 純正の計算の結果。番号は架空のもの。
    #[test]
    fn derives_the_addresses_of_the_stock_system() {
        for (key, ncm_mac, rndis_mac, ncm, rndis) in [
            (
                "0123456789abcdef",
                "72:a3:f7:c9:4c",
                "0e:5a:15:60:87",
                "10.95.187.1",
                "10.95.186.1",
            ),
            (
                "0000000000000039",
                "72:f4:e2:35:9c",
                "4e:45:84:54:0d",
                "10.87.254.1",
                "10.87.251.1",
            ),
            (
                "0000000000000051",
                "be:45:df:19:b3",
                "26:55:2c:7b:08",
                "10.60.61.1",
                "10.62.60.1",
            ),
            (
                "000000000000010c",
                "d2:e5:96:e3:d1",
                "32:77:19:0b:81",
                "10.253.47.1",
                "10.252.46.1",
            ),
        ] {
            assert_eq!(
                derive(key, "ncm"),
                (ncm_mac.to_owned(), ncm.parse().unwrap())
            );
            assert_eq!(
                derive(key, "rndis"),
                (rndis_mac.to_owned(), rndis.parse().unwrap())
            );
        }
    }

    #[test]
    fn offers_a_route_only_when_it_leads_somewhere() {
        assert_eq!(lines(&[], "Address="), ["Address=10.95.187.1/24"]);
        assert_eq!(lines(&[], "Emit")[2..], ["EmitRouter=no", "EmitDNS=no"]);
        assert!(!rules(&[network(&[])]).contains("accept"));

        let forward = [("ncm.forward", "eth0\n")];
        assert_eq!(lines(&forward, "EmitRouter"), ["EmitRouter=yes"]);
        assert_eq!(lines(&forward, "DNS="), ["DNS=8.8.8.8 8.8.4.4"]);
        assert_ne!(lines(&forward, ""), lines(&[("ncm.forward", "wlan0")], ""));
        let rules = rules(&[network(&forward)]);
        assert!(
            rules.contains("iifname \"usb*\" oifname \"eth0\" accept"),
            "{rules}"
        );
        let client = network(&[forward[0], ("ncm.dhcp", "")]);
        assert_eq!(client.forward, None);

        let dns = [("ncm.dns", "192.0.2.53\n 192.0.2.54\n")];
        assert_eq!(lines(&dns, "DNS="), ["DNS=192.0.2.53 192.0.2.54"]);
        assert_eq!(lines(&dns, "EmitRouter"), ["EmitRouter=no"]);
    }

    #[test]
    fn reads_the_address_from_boot() {
        let read = |text| {
            let files = [("ncm.ipv4", text)];
            [lines(&files, "Address="), lines(&files, "Pool")].concat()
        };
        let pool = ["PoolOffset=100", "PoolSize=101"];
        assert_eq!(
            read("10.10.10.1/24\n"),
            ["Address=10.10.10.1/24", pool[0], pool[1]]
        );
        assert_eq!(
            read("10.10.10.1"),
            ["Address=10.10.10.1/24", pool[0], pool[1]]
        );
        assert_eq!(
            read("10.10.10.1/16"),
            ["Address=10.10.10.1/16", "PoolOffset=2660", pool[1]]
        );
        assert_eq!(read("10.10.10.1/28"), ["Address=10.10.10.1/28"]);
        for wrong in [
            "",
            "10.10.10",
            "10.10.10.1/33",
            "10.10.10.1/x",
            "eth0\nDHCP=yes",
        ] {
            assert_eq!(read(wrong)[0], "Address=10.95.187.1/24", "{wrong}");
        }
    }

    #[test]
    fn ignores_garbage() {
        for wrong in [
            "eth0; drop",
            "a\"b",
            "eth*",
            "an-interface-name-that-is-too-long",
            "two\nlines",
        ] {
            assert_eq!(network(&[("ncm.forward", wrong)]).forward, None, "{wrong}");
        }
        assert_eq!(network(&[("ncm.dns", "192.0.2.53 example.com")]).dns, None);
    }
}
