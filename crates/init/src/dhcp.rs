//! 最小のDHCPクライアント(RFC 2131)。
//!
//! 更新も含めて、送信も返事もすべて一斉送信にする。アドレスがあるときとないときで処理を分けずに済む。

use std::{
    convert::Infallible,
    io::{self, ErrorKind},
    net::{Ipv4Addr, UdpSocket},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use rustix::rand::{GetRandomFlags, getrandom};

use crate::net::{Address, Interface};

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;

const COOKIE: [u8; 4] = [99, 130, 83, 99];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Lease {
    address: Address,
    server: Ipv4Addr,
    seconds: u32,
}

#[derive(Debug, PartialEq)]
enum Reply {
    Offer(Lease),
    Ack(Lease),
    Nak,
}

pub fn run(interface: Interface, mac: [u8; 6], hostname: &str) -> Result<Infallible> {
    let client = Client {
        socket: interface.socket(),
        mac,
        hostname,
    };
    // ケーブルが抜けたら早めに戻る
    let pause = |time: Duration| {
        let end = Instant::now() + time;
        while Instant::now() < end && interface.connected() {
            thread::sleep(Duration::from_secs(1));
        }
    };
    // 借りているアドレスと、その期限
    let mut current: Option<(Lease, Instant)> = None;
    loop {
        // ケーブルを挿し直した先は、別のネットワークかもしれない
        if !interface.connected() || current.is_some_and(|(_, end)| end <= Instant::now()) {
            if current.take().is_some() {
                println!("init: アドレスを手放す");
                interface.configure(None)?;
            }
            thread::sleep(Duration::from_secs(1));
            continue;
        }
        let reply = match &current {
            Some((lease, _)) => client.renew(lease)?,
            None => client.obtain()?,
        };
        match reply {
            // 返事がなければ、期限まで繰り返す
            None if let Some((_, end)) = current => {
                let rest = end.saturating_duration_since(Instant::now());
                pause(rest.min(Duration::from_secs(30)));
            }
            Some(Reply::Ack(lease)) => {
                if current.is_none_or(|(old, _)| old.address != lease.address) {
                    println!("init: アドレスは{}", lease.address.ip);
                    if let Err(error) = interface.configure(Some(lease.address)) {
                        println!("init: アドレスの設定: {error}");
                    }
                }
                let time = Duration::from_secs(lease.seconds.max(60).into());
                current = Some((lease, Instant::now() + time));
                pause(time / 2);
            }
            _ => {
                current = current.map(|(lease, _)| (lease, Instant::now()));
                pause(Duration::from_secs(1));
            }
        }
    }
}

struct Client<'a> {
    socket: &'a UdpSocket,
    mac: [u8; 6],
    hostname: &'a str,
}

impl Client<'_> {
    fn obtain(&self) -> io::Result<Option<Reply>> {
        let id = transaction()?;
        let offer = self.exchange(id, DISCOVER, Ipv4Addr::UNSPECIFIED, &[])?;
        let Some(Reply::Offer(offer)) = offer else {
            return Ok(None);
        };
        self.exchange(
            id,
            REQUEST,
            Ipv4Addr::UNSPECIFIED,
            &[
                (50, &offer.address.ip.octets()),
                (54, &offer.server.octets()),
            ],
        )
    }

    fn renew(&self, lease: &Lease) -> io::Result<Option<Reply>> {
        self.exchange(transaction()?, REQUEST, lease.address.ip, &[])
    }

    /// 返事があるまで4秒おきに4回送る。
    fn exchange(
        &self,
        id: [u8; 4],
        kind: u8,
        current: Ipv4Addr,
        options: &[(u8, &[u8])],
    ) -> io::Result<Option<Reply>> {
        let message = self.message(kind, id, current, options);
        for _ in 0..4 {
            // ケーブルが抜けている間は送れない
            let _ = self.socket.send_to(&message, (Ipv4Addr::BROADCAST, 67));
            let end = Instant::now() + Duration::from_secs(4);
            while let Some(time) = end.checked_duration_since(Instant::now()) {
                self.socket
                    .set_read_timeout(Some(time.max(Duration::from_millis(1))))?;
                let mut buffer = [0; 1500];
                let length = match self.socket.recv(&mut buffer) {
                    Ok(length) => length,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => {
                        thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                };
                let reply = parse(&buffer[..length], id, self.mac);
                if matches!(
                    (kind, &reply),
                    (DISCOVER, Some(Reply::Offer(_))) | (REQUEST, Some(Reply::Ack(_) | Reply::Nak))
                ) {
                    return Ok(reply);
                }
            }
        }
        Ok(None)
    }

    fn message(
        &self,
        kind: u8,
        id: [u8; 4],
        current: Ipv4Addr,
        options: &[(u8, &[u8])],
    ) -> Vec<u8> {
        let mut message = vec![0; 236];
        message[..3].copy_from_slice(&[1, 1, 6]); // 要求、イーサネット、アドレスは6バイト
        message[4..8].copy_from_slice(&id);
        message[10] = 0x80; // 返事を一斉送信で受け取る
        message[12..16].copy_from_slice(&current.octets());
        message[28..34].copy_from_slice(&self.mac);
        message.extend(COOKIE);
        let common: [(u8, &[u8]); 3] = [
            (53, &[kind]),
            (55, &[1, 3, 51, 54]), // ネットマスク、ルーター、期限、サーバー
            (12, self.hostname.as_bytes()),
        ];
        for (code, value) in common.iter().chain(options) {
            message.extend([*code, value.len() as u8]);
            message.extend(*value);
        }
        message.push(255);
        message.resize(message.len().max(300), 0); // 短いものを捨てるサーバーがある
        message
    }
}

/// DISCOVERからACKまで、同じ番号を使う。
fn transaction() -> io::Result<[u8; 4]> {
    let mut id = [0; 4];
    getrandom(&mut id, GetRandomFlags::empty())?;
    Ok(id)
}

fn parse(message: &[u8], id: [u8; 4], mac: [u8; 6]) -> Option<Reply> {
    let (header, mut options) = message.split_at_checked(240)?;
    if header[0] != 2 || header[4..8] != id || header[28..34] != mac || header[236..] != COOKIE {
        return None;
    }

    let mut kind = 0;
    let ip = Ipv4Addr::from(<[u8; 4]>::try_from(&header[16..20]).ok()?);
    let mut lease = Lease {
        address: Address {
            ip,
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            router: None,
        },
        server: Ipv4Addr::UNSPECIFIED,
        seconds: 3600,
    };
    while let [code, rest @ ..] = options {
        if *code == 0 {
            options = rest;
            continue;
        }
        if *code == 255 {
            break;
        }
        let (length, rest) = rest.split_first()?;
        let (value, rest) = rest.split_at_checked(usize::from(*length))?;
        options = rest;
        match (*code, value) {
            (53, &[value]) => kind = value,
            (1, &[a, b, c, d]) => lease.address.netmask = Ipv4Addr::new(a, b, c, d),
            (3, &[a, b, c, d, ..]) => lease.address.router = Some(Ipv4Addr::new(a, b, c, d)),
            (51, &[a, b, c, d]) => lease.seconds = u32::from_be_bytes([a, b, c, d]),
            (54, &[a, b, c, d]) => lease.server = Ipv4Addr::new(a, b, c, d),
            _ => {}
        }
    }

    let usable = !ip.is_unspecified() && !ip.is_broadcast() && !ip.is_multicast();
    match kind {
        OFFER if usable => Some(Reply::Offer(lease)),
        ACK if usable => Some(Reply::Ack(lease)),
        NAK => Some(Reply::Nak),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [u8; 4] = [1, 2, 3, 4];
    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

    fn reply(options: &[u8]) -> Vec<u8> {
        let mut message = vec![0; 236];
        message[0] = 2;
        message[4..8].copy_from_slice(&ID);
        message[16..20].copy_from_slice(&[192, 0, 2, 7]);
        message[28..34].copy_from_slice(&MAC);
        message.extend(COOKIE);
        message.extend(options);
        message
    }

    #[test]
    fn reads_a_lease() {
        let message = reply(&[
            53, 1, ACK, 0, 1, 4, 255, 255, 254, 0, 3, 8, 192, 0, 2, 1, 192, 0, 2, 2, 51, 4, 0, 0,
            2, 88, 54, 4, 192, 0, 2, 3, 255,
        ]);
        assert_eq!(
            parse(&message, ID, MAC),
            Some(Reply::Ack(Lease {
                address: Address {
                    ip: Ipv4Addr::new(192, 0, 2, 7),
                    netmask: Ipv4Addr::new(255, 255, 254, 0),
                    router: Some(Ipv4Addr::new(192, 0, 2, 1)),
                },
                server: Ipv4Addr::new(192, 0, 2, 3),
                seconds: 600,
            }))
        );
    }

    #[test]
    fn ignores_replies_to_others() {
        let message = reply(&[53, 1, NAK, 255]);
        assert_eq!(parse(&message, ID, MAC), Some(Reply::Nak));
        assert_eq!(parse(&message, [0; 4], MAC), None);
        assert_eq!(parse(&message, ID, [0; 6]), None);
    }

    #[test]
    fn survives_broken_messages() {
        let whole = reply(&[53, 1, ACK, 1, 4, 255, 255, 255, 0, 51, 4, 0, 0, 2, 88, 255]);
        for length in 0..whole.len() {
            let _ = parse(&whole[..length], ID, MAC);
        }
        assert_eq!(parse(&reply(&[53, 200, ACK]), ID, MAC), None);
        assert_eq!(parse(&reply(&[53]), ID, MAC), None);
    }

    #[test]
    fn asks_for_broadcast_replies() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client = Client {
            socket: &socket,
            mac: MAC,
            hostname: "kvm",
        };
        let message = client.message(REQUEST, ID, Ipv4Addr::new(192, 0, 2, 7), &[]);
        assert_eq!(message.len(), 300);
        assert_eq!(message[10], 0x80);
        assert_eq!(message[12..16], [192, 0, 2, 7]);
        assert_eq!(message[240..243], [53, 1, REQUEST]);
        assert_eq!(message[249..254], [12, 3, b'k', b'v', b'm']);
    }
}
