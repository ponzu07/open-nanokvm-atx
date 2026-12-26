//! 一覧の機器がオンラインかを、接続できるかだけで確かめる。何も送らず、相手の中身も読まない。

use std::{
    collections::{HashMap, HashSet},
    fs,
    net::IpAddr,
    sync::Arc,
    time::Duration,
};

use time::OffsetDateTime;
use tokio::{
    net::TcpStream,
    task::JoinSet,
    time::{interval, timeout},
};

use crate::{
    store::{Data, Device, lock},
    web::App,
};

/// 同時に確かめる数。
pub const CONCURRENCY: usize = 32;

/// 443だけにつなぐと、公式のサーバーが毎回エラーをログに残すので、80を先に確かめる。
const PORTS: [(u16, &str); 2] = [(80, "http"), (443, "https")];

/// アドレスを確かめた結果。
#[derive(Default)]
pub struct Status {
    /// 開くときのプロトコル。オフラインならNone
    pub scheme: Option<&'static str>,
    /// 最後につながった相手のMACアドレス。別のLANの相手とこの本体では空
    pub mac: String,
    pub last_seen: Option<OffsetDateTime>,
}

impl Status {
    /// 答えた相手が、その機器か。アドレスは別の機器に渡ることがある。
    pub fn is_of(&self, device: &Device) -> bool {
        self.mac.is_empty() || device.mac.is_empty() || self.mac == device.mac
    }
}

pub async fn run(app: Arc<App>) {
    let mut tick = interval(Duration::from_secs(60));
    loop {
        tick.tick().await;
        let addresses = app.store.data().addresses();
        lock(&app.statuses).retain(|address, _| addresses.contains(address));
        check(&app, addresses).await;
    }
}

pub async fn check(app: &Arc<App>, addresses: Vec<IpAddr>) {
    let mut checks = JoinSet::new();
    for address in addresses {
        let app = app.clone();
        checks.spawn(async move {
            let _slot = app.checks.acquire().await;
            let scheme = scheme(address, PORTS).await;
            let mut statuses = lock(&app.statuses);
            let status = statuses.entry(address).or_default();
            status.scheme = scheme;
            if scheme.is_some() {
                let table = fs::read_to_string("/proc/self/net/arp").unwrap_or_default();
                status.mac = macs(&table).remove(&address).unwrap_or_default();
                status.last_seen = Some(now());
            }
        });
    }
    checks.join_all().await;

    let result = app.store.update({
        let app = app.clone();
        move |data| {
            record(data, &lock(&app.statuses));
            Ok(())
        }
    });
    if let Err::<(), std::io::Error>(error) = result.await {
        println!("<3>確かめた結果を保存できない: {error}");
    }
}

async fn scheme(address: IpAddr, ports: [(u16, &'static str); 2]) -> Option<&'static str> {
    for (port, scheme) in ports {
        let connection = TcpStream::connect((address, port));
        if let Ok(Ok(_)) = timeout(Duration::from_secs(3), connection).await {
            return Some(scheme);
        }
    }
    None
}

fn record(data: &mut Data, statuses: &HashMap<IpAddr, Status>) {
    let macs: HashSet<_> = (data.devices.values())
        .map(|device| device.mac.clone())
        .collect();
    for device in data.devices.values_mut() {
        let Some(status) = statuses.get(&device.address) else {
            continue;
        };
        let Some(seen) = status.last_seen.filter(|_| status.is_of(device)) else {
            continue;
        };
        // ほかの行の機器が、このアドレスを使っていることがある
        if device.mac.is_empty() && !macs.contains(&status.mac) {
            device.mac.clone_from(&status.mac);
        }
        // eMMCに書く回数を減らすため、オフラインになったときと、1時間ごとに保存する
        let is_due = (device.last_seen).is_none_or(|saved| seen - saved >= time::Duration::HOUR);
        if status.scheme.is_none() || is_due {
            device.last_seen = Some(seen);
        }
    }
}

/// 同じLANにいる機器のMACアドレス。カーネルのARPの表を読む。
pub fn macs(table: &str) -> HashMap<IpAddr, String> {
    table
        .lines()
        .filter_map(|line| {
            let columns: Vec<_> = line.split_whitespace().collect();
            let [address, _, state, mac, ..] = columns[..] else {
                return None;
            };
            // 0は、まだ返事がない相手
            (state != "0x0").then_some((address.parse().ok()?, mac.to_owned()))
        })
        .collect()
}

pub fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc().truncate_to_second()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use tokio::net::TcpListener;

    use super::*;
    use crate::store::{Device, tests::device};

    #[tokio::test]
    async fn finds_open_ports() {
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let open = TcpListener::bind((address, 0)).await.unwrap();
        let closed = TcpListener::bind((address, 0)).await.unwrap();
        let [open_port, closed_port] =
            [&open, &closed].map(|port| port.local_addr().unwrap().port());
        drop(closed);
        let first = [(open_port, "http"), (closed_port, "https")];
        let second = [(closed_port, "http"), (open_port, "https")];
        let none = [(closed_port, "http"), (closed_port, "https")];
        assert_eq!(scheme(address, first).await, Some("http"));
        assert_eq!(scheme(address, second).await, Some("https"));
        assert_eq!(scheme(address, none).await, None);
    }

    const ADDRESS: &str = "192.0.2.1";

    fn statuses(status: Status) -> HashMap<IpAddr, Status> {
        HashMap::from([(ADDRESS.parse().unwrap(), status)])
    }

    #[test]
    fn saves_when_a_device_was_last_seen() {
        let time = |minutes: i64| OffsetDateTime::from_unix_timestamp(60 * minutes).unwrap();
        let mut data = Data::default();
        data.add_device(Device {
            mac: "02:00:5e:00:53:01".into(),
            ..device(ADDRESS)
        });
        for (scheme, mac, seen, saved) in [
            (None, "", None, None),
            (Some("http"), "", Some(time(1)), Some(time(1))),
            (Some("http"), "", Some(time(60)), Some(time(1))),
            (Some("http"), "", Some(time(61)), Some(time(61))),
            (Some("http"), "", Some(time(62)), Some(time(61))),
            (None, "", Some(time(62)), Some(time(62))),
            (None, "", None, Some(time(62))),
            // 別の機器が答えた
            (
                Some("http"),
                "02:00:5e:00:53:02",
                Some(time(200)),
                Some(time(62)),
            ),
            (
                Some("http"),
                "02:00:5e:00:53:01",
                Some(time(200)),
                Some(time(200)),
            ),
        ] {
            let status = Status {
                scheme,
                mac: mac.into(),
                last_seen: seen,
            };
            record(&mut data, &statuses(status));
            assert_eq!(
                data.devices[&1].last_seen, saved,
                "{scheme:?} {mac} {seen:?}"
            );
        }
    }

    #[test]
    fn learns_mac_addresses() {
        let macs = macs(
            "IP address       HW type     Flags       HW address            Mask     Device\n\
             192.0.2.1        0x1         0x2         02:00:5e:00:53:01     *        eth0\n\
             192.0.2.2        0x1         0x0         00:00:00:00:00:00     *        eth0\n",
        );
        assert_eq!(macs.len(), 1);
        let answered = || Status {
            mac: macs[&ADDRESS.parse::<IpAddr>().unwrap()].clone(),
            last_seen: Some(now()),
            ..Status::default()
        };
        let learn = |known: &str, status| {
            let mut data = Data::default();
            data.add_device(device(ADDRESS));
            data.add_device(Device {
                mac: known.into(),
                ..device("192.0.2.2")
            });
            record(&mut data, &statuses(status));
            data.devices[&1].mac.clone()
        };
        assert_eq!(learn("", answered()), "02:00:5e:00:53:01");
        // つながったことのない相手では、別の機器のものかもしれない
        assert_eq!(learn("", Status::default()), "");
        // ほかの行の機器が、このアドレスを使っている
        assert_eq!(learn("02:00:5e:00:53:01", answered()), "");
    }
}
