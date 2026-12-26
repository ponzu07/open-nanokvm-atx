//! eth0のアドレスを決めて、systemd-networkdに設定させる。
//!
//! /boot/eth.nodhcpがあれば、1行に1つ書かれた「アドレス/長さ [ゲートウェイ]」のうち、
//! LANで使われていない最初のものを使う。なければDHCPで受け取る。一覧のどれも使えず、
//! DHCPでも受け取れなければ、直結したPCから開けるように、受け取れるまで決まった
//! アドレスを足す。サーバーは、ファイルを書き換えたあと、リンクを切ってつなぎ直す。

use std::{
    fs,
    net::Ipv4Addr,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use serde_json::Value;

const LIST: &str = "/boot/eth.nodhcp";
const NETWORK: &str = "/run/systemd/network/50-eth0.network";
const TIME_SERVERS: &str = "/run/chrony-dhcp/eth0.sources";
/// 純正と同じ、最後の手段のアドレス。
const RESERVE: &str = "192.168.90.1/22";
/// DHCPを待つ時間。
const PATIENCE: Duration = Duration::from_secs(30);

/// ルーターが前と同じアドレスを配るように、純正と同じくMACアドレスで名乗る。
const DHCP: &str = "DHCP=ipv4\n[DHCPv4]\nClientIdentifier=mac\nUseDomains=yes\n";

pub fn run() -> Result<()> {
    // 上げておかないと、つながっているかが分からない。networkdは、設定ができるまで触らない
    let status = Command::new("ip")
        .args(["link", "set", "eth0", "up"])
        .status()?;
    ensure!(status.success(), "eth0がない: {status}");
    loop {
        wait(carrier, Duration::MAX);
        let seen = state();
        let changed = || state() != seen;
        remove_reserve();
        let list = seen.1.as_deref().map(String::from_utf8_lossy);
        let lines = list.as_deref().unwrap_or_default().lines();
        let link = if let Some(address) = lines.filter_map(parse).find(is_free) {
            configure(&address.setting())?;
            Value::Null
        } else {
            configure(DHCP)?;
            let settled = || changed() || lease().is_some();
            if list.is_some() && !wait(settled, PATIENCE) {
                println!("DHCPで受け取れないので、{RESERVE}を足す");
                reserve("add").status()?;
            }
            wait(settled, Duration::MAX);
            remove_reserve();
            lease().unwrap_or_default()
        };
        set_time_servers(&link)?;
        wait(changed, Duration::MAX);
    }
}

#[derive(Debug, PartialEq)]
struct Address {
    ip: Ipv4Addr,
    prefix: u8,
    gateway: Ipv4Addr,
}

impl Address {
    /// 純正に合わせて、ゲートウェイにDNSも尋ねる。
    fn setting(&self) -> String {
        let Self {
            ip,
            prefix,
            gateway,
        } = self;
        format!("Address={ip}/{prefix}\nGateway={gateway}\nDNS={gateway}\n")
    }
}

/// ゲートウェイを省くと、サブネットの最初のアドレスにする。
fn parse(line: &str) -> Option<Address> {
    let mut words = line.split_whitespace();
    let (ip, prefix) = words.next()?.split_once('/')?;
    let (ip, prefix): (Ipv4Addr, u8) = (ip.parse().ok()?, prefix.parse().ok()?);
    if !(1..=30).contains(&prefix) {
        return None;
    }
    let gateway = match words.next() {
        Some(word) => word.parse().ok()?,
        None => Ipv4Addr::from_bits((ip.to_bits() & (u32::MAX << (32 - prefix))) + 1),
    };
    Some(Address {
        ip,
        prefix,
        gateway,
    })
}

fn is_free(address: &Address) -> bool {
    let free = Command::new("arping")
        .args(["-q", "-D", "-c", "2", "-w", "2", "-I", "eth0"])
        .arg(address.ip.to_string())
        .status()
        .is_ok_and(|status| status.success());
    if !free {
        println!("{}は、ほかの機器が使っている", address.ip);
    }
    free
}

/// 中身が同じでも、書き直すと通信が一度切れるので、変わったときだけ書く。
/// 読み直しは、前に失敗していることもあるので、毎回させる。変わっていなければ、何も起きない。
fn configure(setting: &str) -> Result<()> {
    let content = format!("[Match]\nName=eth0\n[Network]\n{setting}");
    if fs::read_to_string(NETWORK).ok().as_ref() != Some(&content) {
        fs::create_dir_all(Path::new(NETWORK).parent().unwrap())?;
        fs::write(NETWORK, content)?;
    }
    let status = Command::new("networkctl").arg("reload").status()?;
    ensure!(status.success(), "networkctl reload: {status}");
    Ok(())
}

/// networkdに設定させると、そのたびにDHCPがやり直しになるので、直接足して消す。
fn reserve(action: &str) -> Command {
    let mut command = Command::new("ip");
    command.args(["address", action, RESERVE, "dev", "eth0"]);
    command
}

fn remove_reserve() {
    let _ = quiet(&mut reserve("del")); // なければ失敗する
}

/// 変わったら、アドレスを選び直すもの。つながった回数と、設定ファイルの中身。
fn state() -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let count = fs::read("/sys/class/net/eth0/carrier_up_count");
    (count.ok(), fs::read(LIST).ok())
}

fn carrier() -> bool {
    fs::read("/sys/class/net/eth0/carrier").is_ok_and(|value| value == b"1\n")
}

/// DHCPで受け取っていれば、networkdが知っているeth0の状態を返す。
fn lease() -> Option<Value> {
    let output = Command::new("networkctl")
        .args(["status", "eth0", "--json=short"])
        .output()
        .ok()?;
    let link: Value = serde_json::from_slice(&output.stdout).ok()?;
    link["DHCPv4Client"]["Lease"].is_object().then_some(link)
}

/// DHCPで教わったNTPサーバーを、chronyに渡す。固定アドレスのときは、なくなる。
fn set_time_servers(link: &Value) -> Result<()> {
    fs::create_dir_all(Path::new(TIME_SERVERS).parent().unwrap())?;
    fs::write(TIME_SERVERS, time_servers(link))?;
    // chronyがまだ動いていなければ失敗するが、起動のときに同じファイルを読む
    let _ = quiet(Command::new("chronyc").args(["reload", "sources"]));
    Ok(())
}

fn time_servers(link: &Value) -> String {
    let servers = link["NTP"].as_array().into_iter().flatten();
    let servers =
        servers.filter_map(|server| serde_json::from_value(server["Address"].clone()).ok());
    servers
        .map(|ip: [u8; 4]| format!("server {} iburst\n", Ipv4Addr::from(ip)))
        .collect()
}

fn quiet(command: &mut Command) -> std::io::Result<std::process::ExitStatus> {
    command.stdout(Stdio::null()).stderr(Stdio::null()).status()
}

/// 1秒ごとに見て、成り立ったらtrueを返す。
fn wait(done: impl Fn() -> bool, limit: Duration) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() >= limit {
            return false;
        }
        thread::sleep(Duration::from_secs(1));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{parse, time_servers};

    #[test]
    fn reads_the_official_format() {
        let setting = |line| parse(line).map(|address| address.setting());
        assert_eq!(
            setting("192.168.2.9/22").as_deref(),
            Some("Address=192.168.2.9/22\nGateway=192.168.0.1\nDNS=192.168.0.1\n")
        );
        assert_eq!(
            setting(" 10.0.0.5/24  10.0.0.254 \r").as_deref(),
            Some("Address=10.0.0.5/24\nGateway=10.0.0.254\nDNS=10.0.0.254\n")
        );
        for line in [
            "",
            "# 192.168.0.2/24",
            "192.168.0.2",
            "192.168.0.2/33",
            "a/24",
            "10.0.0.5/24 x",
        ] {
            assert_eq!(setting(line), None, "{line}");
        }
    }

    #[test]
    fn finds_the_time_servers_of_the_lease() {
        let link = r#"{"NTP":[{"Family":2,"Address":[10,0,2,9],"ConfigSource":"DHCPv4"},{"Family":10,"Address":[254,128,0,0,0,0,0,0,0,0,0,0,0,0,0,1]}]}"#;
        assert_eq!(
            time_servers(&serde_json::from_str(link).unwrap()),
            "server 10.0.2.9 iburst\n"
        );
        assert_eq!(time_servers(&serde_json::Value::Null), "");
    }
}
