//! LANのNanoKVMを、mDNSで探す。
//!
//! NanoKVMは、SSHのサービスをmDNSで知らせている。5353番ではないポートから尋ねると、
//! 普通のDNSと同じ形の答えが、尋ねたポートに直接返る(RFC 6762の6.7)。

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    ops::Range,
    time::Duration,
};

use tokio::{
    net::UdpSocket,
    task::JoinSet,
    time::{Instant, timeout_at},
};

use crate::{
    check::macs,
    input,
    store::{Data, Device, Source},
};

const MDNS: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);

/// _ssh._tcp.localのPTRを尋ねる。
const QUERY: &[u8] = b"\0\0\0\0\0\x01\0\0\0\0\0\0\x04_ssh\x04_tcp\x05local\0\0\x0c\0\x01";
const SERVICE: [&str; 3] = ["_ssh", "_tcp", "local"];

const A: u16 = 1;
const PTR: u16 = 12;
const SRV: u16 = 33;

/// 1つのLANから受け取る答えの数。
const MAX_ANSWERS: usize = 256;

/// Sipeedに割り当てられたMACアドレスの、先頭の28ビット。
const SIPEED: &str = "48:da:35:6";

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub address: IpAddr,
    pub name: String,
    /// 別のLANから中継された相手では空
    pub mac: String,
}

/// 見つけたNanoKVMを返す。3秒かかる。
pub async fn discover() -> io::Result<Vec<Found>> {
    let own = own_addresses().await?;
    let mut searches = JoinSet::new();
    for address in own.keys() {
        searches.spawn(ask(*address, MDNS));
    }
    let mut hosts = BTreeMap::new();
    for result in searches.join_all().await {
        match result {
            Ok(found) => hosts.extend(found),
            Err(error) => println!("<3>mDNSで尋ねられない: {error}"),
        }
    }
    let macs = macs(&fs::read_to_string("/proc/self/net/arp")?);
    Ok(hosts
        .into_iter()
        .filter(|(address, host)| host.is_nanokvm(macs.get(address)))
        .map(|(address, host)| Found {
            address,
            name: host.name,
            // この本体は、ARPの表にない
            mac: (macs.get(&address).or(own.get(&address)))
                .cloned()
                .unwrap_or_default(),
        })
        .collect())
}

/// 尋ねるときに送り元にするアドレスと、そのMACアドレス。このアドレスのあるLANに届く。
async fn own_addresses() -> io::Result<HashMap<IpAddr, String>> {
    let routes = fs::read_to_string("/proc/self/net/route")?;
    let mut addresses = HashMap::new();
    for interface in fs::read_dir("/sys/class/net")? {
        let interface = interface?;
        let name = interface.file_name();
        let read = |file| fs::read_to_string(interface.path().join(file)).unwrap_or_default();
        if !has_route(&routes, &name.to_string_lossy()) || !is_lan(&read("flags"), &read("uevent"))
        {
            continue;
        }
        // 何も送らずに、カーネルに送り元のアドレスを選ばせる
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
        socket.bind_device(Some(name.as_encoded_bytes()))?;
        if socket.connect(MDNS).await.is_ok() {
            let mac = read("address").trim().to_owned();
            addresses.insert(socket.local_addr()?.ip(), mac);
        }
    }
    Ok(addresses)
}

/// アドレスのないインターフェースには経路もない。そこでは、カーネルが、ほかのインターフェースの
/// アドレスを選んでしまう。
fn has_route(routes: &str, interface: &str) -> bool {
    routes
        .lines()
        .any(|line| line.split('\t').next() == Some(interface))
}

/// VPNのような1対1の回線には尋ねない。USBでつないだPCとの回線では、この本体が別のアドレスでも見つかる。
fn is_lan(flags: &str, uevent: &str) -> bool {
    const UP: u32 = 0x1;
    const LOOPBACK: u32 = 0x8;
    const POINT_TO_POINT: u32 = 0x10;
    const MULTICAST: u32 = 0x1000;

    let flags = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).unwrap_or(0);
    flags & (UP | LOOPBACK | POINT_TO_POINT | MULTICAST) == UP | MULTICAST
        && !uevent.contains("DEVTYPE=gadget")
}

async fn ask(from: IpAddr, to: SocketAddr) -> io::Result<BTreeMap<IpAddr, Host>> {
    let socket = UdpSocket::bind((from, 0)).await?;
    let mut packet = [0; 9000];
    let mut hosts = BTreeMap::new();
    // 無線LANでは届かないことがあるので、くり返し尋ねる
    for _ in 0..3 {
        socket.send_to(QUERY, to).await?;
        let end = Instant::now() + Duration::from_secs(1);
        while let Ok(received) = timeout_at(end, socket.recv_from(&mut packet)).await {
            let (length, source) = received?;
            for (address, host) in read(&packet[..length], source.ip()).unwrap_or_default() {
                if hosts.len() < MAX_ANSWERS && hosts.insert(address, host).is_none() {
                    // 直接も尋ねると、カーネルが相手のMACアドレスを調べ、ARPの表に載せる
                    let _ = socket.send_to(QUERY, (address, to.port())).await;
                }
            }
        }
    }
    Ok(hosts)
}

/// SSHのサービスを知らせている機器。
#[derive(Debug, PartialEq)]
struct Host {
    name: String,
    service: String,
}

impl Host {
    fn is_nanokvm(&self, mac: Option<&String>) -> bool {
        let host = self.name.split('.').next().unwrap_or_default();
        // 出荷時の名前は、kvm-と4桁の16進数。重なると、後ろに-2などが付く
        let is_default = host.strip_prefix("kvm-").is_some_and(|rest| {
            let (digits, number) = rest.split_once('-').unwrap_or((rest, "2"));
            digits.len() == 4
                && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
                && number.bytes().all(|byte| byte.is_ascii_digit())
        });
        // 名前を変えた機器は、MACアドレスで見分ける。それがわからない相手は、Proが知らせるサービスの
        // 名前で見分ける。avahiの手引きにもある名前なので、ほかのLinuxの機器も使うことがある
        is_default
            || match mac {
                Some(mac) => mac.starts_with(SIPEED),
                None => self.service == format!("{host} ssh"),
            }
    }
}

/// 答えの1件を読む。形が崩れていればNone。
fn read(packet: &[u8], source: IpAddr) -> Option<Vec<(IpAddr, Host)>> {
    let records = records(packet)?;
    let find = |kind, owner: Vec<String>| {
        records
            .iter()
            .filter(move |record| record.kind == kind && record.owner == owner)
            .map(|record| record.data.clone())
    };
    let mut hosts = Vec::new();
    for data in find(PTR, SERVICE.map(String::from).into()) {
        let (service, _) = name(packet, data.start)?;
        let Some(data) = find(SRV, service.clone()).next() else {
            continue;
        };
        let (host, _) = name(packet, data.start + 6)?;
        let addresses: Vec<IpAddr> = find(A, host.clone())
            .filter_map(|data| <[u8; 4]>::try_from(&packet[data]).ok())
            .map(IpAddr::from)
            .collect();
        // ルーターが別のLANから中継した答えでは、送り元はルーターなので、答えの中のアドレスを使う。
        // 確かめるときに外のサーバーにつなぎに行かないよう、LANのアドレスだけにする
        let address = if addresses.is_empty() || addresses.contains(&source) {
            Some(source)
        } else {
            addresses.into_iter().find(is_private)
        };
        if let Some(address) = address
            && let Some(name) = input::host_name(&host.join("."))
        {
            let service = service.into_iter().next()?;
            hosts.push((address, Host { name, service }));
        }
    }
    Some(hosts)
}

fn is_private(address: &IpAddr) -> bool {
    matches!(address, IpAddr::V4(address) if address.is_private())
}

struct Record {
    owner: Vec<String>,
    kind: u16,
    data: Range<usize>,
}

fn records(packet: &[u8]) -> Option<Vec<Record>> {
    let number = |at: usize| Some(u16::from_be_bytes(packet.get(at..at + 2)?.try_into().ok()?));
    let is_answer = number(2)? & 0x8000 != 0;
    let mut at = 12;
    for _ in 0..number(4)? {
        at = name(packet, at)?.1 + 4;
    }
    let count = [6, 8, 10]
        .into_iter()
        .map(|at| number(at).map(usize::from))
        .sum::<Option<usize>>()?;
    let mut records = Vec::new();
    for _ in 0..count {
        let (owner, next) = name(packet, at)?;
        let start = next + 10;
        at = start + usize::from(number(next + 8)?);
        packet.get(start..at)?;
        records.push(Record {
            owner,
            kind: number(next)?,
            data: start..at,
        });
    }
    is_answer.then_some(records)
}

/// 名前を小文字で読み、続きの位置と一緒に返す。
fn name(packet: &[u8], mut at: usize) -> Option<(Vec<String>, usize)> {
    let mut labels = Vec::new();
    let mut length = 0;
    let mut end = None;
    loop {
        match usize::from(*packet.get(at)?) {
            0 => return Some((labels, end.unwrap_or(at + 1))),
            size @ 1..=63 => {
                let label = packet.get(at + 1..at + 1 + size)?;
                labels.push(String::from_utf8_lossy(label).to_lowercase());
                at += 1 + size;
                length += 1 + size;
            }
            // 前に出た名前の続きを指す。指す先が必ず手前で、長さに限りがあれば、くり返しは終わる
            high @ 0xc0.. => {
                let target = (high & 0x3f) << 8 | usize::from(*packet.get(at + 1)?);
                end.get_or_insert(at + 2);
                if target >= at {
                    return None;
                }
                at = target;
            }
            _ => return None,
        }
        if length > 255 {
            return None;
        }
    }
}

/// 一覧の機器が、見つけた機器と同じか。変わりにくいものから順に、両方でわかっているもので決める。
/// アドレスは別の機器に渡ることがあるので、ほかに手がかりがないときだけ使う。
fn is_same(device: &Device, found: &Found) -> bool {
    if device.mac.starts_with(SIPEED) && found.mac.starts_with(SIPEED) {
        device.mac == found.mac
    } else if device.name.ends_with(".local") {
        // 無線では中継器のMACアドレスが見えることがあるので、名前を先に比べる
        device.name == found.name
    } else if !device.mac.is_empty() && !found.mac.is_empty() {
        device.mac == found.mac
    } else {
        device.address == found.address
    }
}

/// 見つけた機器を一覧に入れ、増えた数を返す。
pub fn merge(data: &mut Data, found: Vec<Found>) -> usize {
    let mut added = 0;
    for found in found {
        let rows = data.devices.values_mut();
        let row = rows
            .filter(|device| is_same(device, &found))
            .max_by_key(|device| {
                let Device {
                    address, name, mac, ..
                } = device;
                (
                    *mac == found.mac,
                    *name == found.name,
                    *address == found.address,
                )
            });
        if let Some(device) = row {
            device.address = found.address;
            // 人が書いた、mDNSではない名前は残す
            if device.name.is_empty() || device.name.ends_with(".local") {
                device.name = found.name;
            }
            if !found.mac.is_empty() {
                device.mac = found.mac;
            }
        } else {
            data.add_device(Device {
                address: found.address,
                name: found.name,
                mac: found.mac,
                remark: String::new(),
                source: Source::Discovered,
                last_seen: None,
            });
            added += 1;
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::device;

    /// ラベルを.で区切った名前。!なら、22バイト目の「local」を指す。
    fn encode(name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for label in name.split('.') {
            if label == "!" {
                return [bytes, vec![0xc0, 22]].concat();
            }
            bytes.push(label.len() as u8);
            bytes.extend(label.as_bytes());
        }
        bytes.push(0);
        bytes
    }

    fn record(owner: &str, kind: u16, data: &[u8]) -> Vec<u8> {
        let mut record = encode(owner);
        record.extend(kind.to_be_bytes());
        record.extend([0, 1, 0, 0, 0, 10]);
        record.extend((data.len() as u16).to_be_bytes());
        record.extend(data);
        record
    }

    /// 1台の答え。尋ねた内容に続けて、PTR、SRV、Aを並べる。
    fn answer(service: &str, host: &str, addresses: &[[u8; 4]]) -> Vec<u8> {
        let service = format!("{service}._ssh._tcp.!");
        let server = [&[0, 0, 0, 0, 0, 22], &encode(&format!("{host}.!"))[..]].concat();
        let mut packet = QUERY.to_vec();
        packet[2] = 0x84;
        packet[7] = 1;
        packet[11] = 1 + addresses.len() as u8;
        packet.extend(record("_ssh._tcp.!", PTR, &encode(&service)));
        packet.extend(record(&service, SRV, &server));
        for address in addresses {
            packet.extend(record(&format!("{host}.!"), A, address));
        }
        packet
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn asks_only_in_lans() {
        assert!(is_lan("0x1003\n", "INTERFACE=eth0\nIFINDEX=2\n"));
        assert!(is_lan("0x1003\n", "DEVTYPE=wlan\nINTERFACE=wlan0\n"));
        for (flags, uevent) in [
            ("0x1002\n", "INTERFACE=eth0\nIFINDEX=2\n"),
            ("0x9\n", "INTERFACE=lo\nIFINDEX=1\n"),
            ("0x1091\n", "INTERFACE=tailscale0\nIFINDEX=3\n"),
            ("0x1003\n", "DEVTYPE=gadget\nINTERFACE=usb0\n"),
            ("", ""),
        ] {
            assert!(!is_lan(flags, uevent), "{flags}{uevent}");
        }
    }

    #[test]
    fn asks_only_from_own_addresses() {
        let routes = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\n\
                      eth0\t00000000\t010200C0\t0003\t0\t0\t0\t00000000\n\
                      eth0\t000200C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\n";
        assert!(has_route(routes, "eth0"));
        assert!(!has_route(routes, "wlan0"));
        assert!(!has_route(routes, "eth"));
    }

    #[test]
    fn reads_answers() {
        let own = ip("192.0.2.7");
        for (addresses, expected) in [
            (vec![[192, 0, 2, 7]], Some("192.0.2.7")),
            (vec![], Some("192.0.2.7")),
            (vec![[10, 0, 0, 5], [192, 0, 2, 7]], Some("192.0.2.7")),
            // 中継された答え
            (vec![[203, 0, 113, 5], [10, 0, 0, 5]], Some("10.0.0.5")),
            (vec![[203, 0, 113, 5]], None),
        ] {
            let packet = answer("KVM-1A2B SSH", "KVM-1A2B", &addresses);
            let hosts = read(&packet, own).unwrap();
            let host = Host {
                name: "kvm-1a2b.local".into(),
                service: "kvm-1a2b ssh".into(),
            };
            let expected: Vec<_> = expected
                .map(|address| (ip(address), host))
                .into_iter()
                .collect();
            assert_eq!(hosts, expected);
        }
        let packet = answer("x", "a b", &[]);
        assert_eq!(read(&packet, own).unwrap(), []);
    }

    #[test]
    fn survives_garbage() {
        let good = answer("kvm-1a2b SSH", "kvm-1a2b", &[[192, 0, 2, 7]]);
        for length in 0..good.len() {
            assert_eq!(read(&good[..length], ip("192.0.2.7")), None, "{length}");
        }
        assert_eq!(read(QUERY, ip("192.0.2.7")), None);
        // 自分や後ろを指す名前、くり返しになる名前
        for name in [
            &[0xc0, 12][..],
            &[0xc0, 14, 0xc0, 12],
            &[1, b'a', 0xc0, 12],
            &[0x40],
            &[0xff],
        ] {
            let mut packet = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
            packet.extend(name);
            packet.extend([0; 10]);
            assert_eq!(read(&packet, ip("192.0.2.7")), None, "{name:?}");
        }
        let mut random = 1_u64;
        for _ in 0..200_000 {
            let mut packet = good.clone();
            for _ in 0..4 {
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                let at = (random >> 40) as usize % packet.len();
                packet[at] = (random >> 32) as u8;
            }
            read(&packet, ip("192.0.2.7"));
        }
    }

    #[test]
    fn recognizes_nanokvm() {
        let is_nanokvm = |name: &str, service: &str, mac: &str| {
            let host = Host {
                name: name.into(),
                service: service.into(),
            };
            host.is_nanokvm(Some(&mac.to_owned()).filter(|mac| !mac.is_empty()))
        };
        assert!(is_nanokvm("kvm-1a2b.local", "kvm-1a2b", ""));
        assert!(is_nanokvm("kvm-1a2b-12.local", "", "02:00:5e:00:53:01"));
        assert!(is_nanokvm("rack.local", "rack", "48:da:35:6f:00:01"));
        assert!(!is_nanokvm("rack.local", "rack", "48:da:35:7f:00:01"));
        assert!(is_nanokvm("rack.local", "rack ssh", ""));
        assert!(!is_nanokvm("nas.local", "nas ssh", "02:00:5e:00:53:01"));
        assert!(!is_nanokvm("kvm-host.local", "kvm-host", ""));
        assert!(!is_nanokvm("kvm-1a2b3.local", "kvm-1a2b3", ""));
        assert!(!is_nanokvm("kvm-1a2b-x.local", "kvm-1a2b-x", ""));
        assert!(!is_nanokvm("", "", ""));
    }

    /// LANに出ないように、ループバックで1台のふりをする。
    #[tokio::test]
    async fn asks_until_answered() {
        let own = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let responder = UdpSocket::bind((own, 0)).await.unwrap();
        let to = responder.local_addr().unwrap();
        let questions = async {
            let mut packet = [0; 100];
            // 3回のほかに、最初に答えた後に1回、直接尋ねられる
            for count in 0..4 {
                let (length, client) = responder.recv_from(&mut packet).await.unwrap();
                assert_eq!(&packet[..length], QUERY);
                // 1回目は届かなかったことにする
                if count > 0 {
                    responder.send_to(b"garbage", client).await.unwrap();
                    let packet = answer("kvm-1a2b SSH", "kvm-1a2b", &[]);
                    responder.send_to(&packet, client).await.unwrap();
                }
            }
        };
        let (hosts, ()) = tokio::join!(ask(own, to), questions);
        let hosts = hosts.unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[&own].name, "kvm-1a2b.local");
    }

    /// 「アドレス,名前,MACアドレス,備考」の行から、一覧を作る。
    fn list(text: &str) -> Data {
        let mut data = Data::default();
        for line in text.lines() {
            let fields: Vec<_> = line.split(',').map(String::from).collect();
            let [address, name, mac, remark] = fields.try_into().unwrap();
            data.add_device(Device {
                name,
                mac,
                remark,
                ..device(&address)
            });
        }
        data
    }

    fn text(data: &Data) -> String {
        let rows = data.devices.values();
        rows.map(|row| format!("{},{},{},{}\n", row.address, row.name, row.mac, row.remark))
            .collect()
    }

    /// 「アドレス,名前,MACアドレス」の行の機器を見つけて、一覧に入れる。
    fn discover(data: &mut Data, text: &str) -> usize {
        let found = text.lines().map(|line| {
            let fields: Vec<_> = line.split(',').collect();
            Found {
                address: ip(fields[0]),
                name: fields[1].into(),
                mac: fields[2].into(),
            }
        });
        merge(data, found.collect())
    }

    #[test]
    fn adds_each_device_once() {
        let mut data = Data::default();
        let found = "192.0.2.1,a.local,\n192.0.2.2,b.local,48:da:35:60:00:0b\n";
        assert_eq!(discover(&mut data, found), 2);
        assert_eq!(discover(&mut data, found), 0);
        assert_eq!(text(&data), found.replace('\n', ",\n"));
        assert_eq!(data.devices[&1].source, Source::Discovered);
    }

    #[test]
    fn keeps_remarks_with_their_devices() {
        for [rack, desk] in [
            ["48:da:35:60:00:0a", "48:da:35:60:00:0b"],
            // 別のLANから中継された2台
            [""; 2],
            // 無線の中継器の後ろにいて、同じMACアドレスに見える2台
            ["02:00:5e:00:53:01"; 2],
        ] {
            let rack = |number| format!("192.0.2.{number},kvm-000a.local,{rack}");
            let desk = |number| format!("192.0.2.{number},kvm-000b.local,{desk}");
            let rows = |first, second| format!("{},Rack\n{},Desk\n", rack(first), desk(second));
            for (found, expected) in [
                // アドレスが入れ替わった
                (desk(1) + "\n" + &rack(2), rows(2, 1)),
                // 空いたアドレスに移り、前のアドレスを別の機器がもらった
                (desk(1) + "\n" + &rack(3), rows(3, 1)),
                // 止まっている間に、アドレスを取られた
                (desk(1), rows(1, 1)),
            ] {
                let mut data = list(&rows(1, 2));
                assert_eq!(discover(&mut data, &found), 0);
                assert_eq!(text(&data), expected);
                assert_eq!(discover(&mut data, &(rack(4) + "\n" + &desk(5))), 0);
                assert_eq!(text(&data), rows(4, 5));
            }
        }
    }

    #[test]
    fn updates_known_devices() {
        for (row, found, expected) in [
            // 名前を変えた
            (
                "192.0.2.1,kvm-000a.local,48:da:35:60:00:0a,Rack\n",
                "192.0.2.1,rack.local,48:da:35:60:00:0a",
                "192.0.2.1,rack.local,48:da:35:60:00:0a,Rack\n",
            ),
            // 有線から無線に替えた
            (
                "192.0.2.1,kvm-000a.local,48:da:35:60:00:0a,Rack\n",
                "192.0.2.2,kvm-000a.local,02:00:5e:00:53:01",
                "192.0.2.2,kvm-000a.local,02:00:5e:00:53:01,Rack\n",
            ),
            // 人が書いた、mDNSではない名前は残す
            (
                "192.0.2.1,rack.example.com,02:00:5e:00:53:01,Rack\n",
                "192.0.2.2,kvm-000a.local,02:00:5e:00:53:01",
                "192.0.2.2,rack.example.com,02:00:5e:00:53:01,Rack\n",
            ),
            // アドレスだけがわかっている
            (
                "192.0.2.1,,,Rack\n",
                "192.0.2.1,kvm-000a.local,48:da:35:60:00:0a",
                "192.0.2.1,kvm-000a.local,48:da:35:60:00:0a,Rack\n",
            ),
            // アドレスだけの行より、MACアドレスの合う行を選ぶ
            (
                "192.0.2.1,,,Rack\n192.0.2.2,,48:da:35:60:00:0b,Desk\n",
                "192.0.2.1,kvm-000b.local,48:da:35:60:00:0b",
                "192.0.2.1,,,Rack\n192.0.2.1,kvm-000b.local,48:da:35:60:00:0b,Desk\n",
            ),
        ] {
            let mut data = list(row);
            assert_eq!(discover(&mut data, found), 0);
            assert_eq!(text(&data), expected);
        }
    }

    #[test]
    fn adds_a_new_device_at_an_old_address() {
        for (row, found) in [
            (
                "192.0.2.1,,48:da:35:60:00:0a,Rack\n",
                "192.0.2.1,kvm-000b.local,48:da:35:60:00:0b",
            ),
            (
                "192.0.2.1,kvm-000a.local,,Rack\n",
                "192.0.2.1,kvm-000b.local,48:da:35:60:00:0b",
            ),
            (
                "192.0.2.1,rack.example.com,02:00:5e:00:53:01,Rack\n",
                "192.0.2.1,kvm-000b.local,02:00:5e:00:53:02",
            ),
        ] {
            let mut data = list(row);
            assert_eq!(discover(&mut data, found), 1);
            assert_eq!(text(&data), format!("{row}{found},\n"));
        }
    }
}
