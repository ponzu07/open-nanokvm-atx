//! ネットワークインターフェースの設定。

#![allow(unsafe_code)]

use std::{
    fs, io, mem,
    net::{Ipv4Addr, UdpSocket},
    os::fd::AsRawFd,
};

pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let bytes: Vec<u8> = text
        .split(':')
        .map(|part| u8::from_str_radix(part, 16).ok())
        .collect::<Option<_>>()?;
    bytes.try_into().ok()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Address {
    pub ip: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub router: Option<Ipv4Addr>,
}

/// 「192.0.2.7/24 192.0.2.1」の形を読む。ルーターはなくてもよい。
pub fn parse_address(text: &str) -> Option<Address> {
    let mut parts = text.split_whitespace();
    let (ip, prefix) = parts.next()?.split_once('/')?;
    let host_bits = 32_u32.checked_sub(prefix.parse().ok()?)?;
    Some(Address {
        ip: ip.parse().ok()?,
        netmask: Ipv4Addr::from(u32::MAX.checked_shl(host_bits)?),
        router: parts.next().map(str::parse).transpose().ok()?,
    })
}

/// 起動してから一度でも、相手につながったか。
pub fn has_connected(name: &str) -> bool {
    fs::read(format!("/sys/class/net/{name}/carrier_up_count")).is_ok_and(|text| text != b"0\n")
}

pub struct Interface {
    name: &'static str,
    socket: UdpSocket,
}

impl Interface {
    /// MACアドレスを付けて有効にする。
    pub fn open(name: &'static str, mac: [u8; 6]) -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 68))?;
        socket.set_broadcast(true)?;
        let interface = Self { name, socket };

        let mut data = [0; 14];
        data[..6].copy_from_slice(&mac);
        interface.set(libc::SIOCSIFHWADDR, |request| {
            request.ifru_hwaddr = address(libc::ARPHRD_ETHER, data);
        })?;
        interface.set(libc::SIOCSIFFLAGS, |request| {
            request.ifru_flags = libc::IFF_UP as libc::c_short;
        })?;

        // SAFETY: nameの長さの範囲だけを読ませる
        let result = unsafe {
            libc::setsockopt(
                interface.socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr().cast(),
                name.len() as libc::socklen_t,
            )
        };
        check(result)?;
        Ok(interface)
    }

    /// このインターフェースだけで送受信する、DHCPクライアントのポートのソケット。
    pub fn socket(&self) -> &UdpSocket {
        &self.socket
    }

    pub fn connected(&self) -> bool {
        fs::read(format!("/sys/class/net/{}/carrier", self.name)).is_ok_and(|text| text == b"1\n")
    }

    /// アドレスを置き換える。Noneなら外すだけ。
    pub fn configure(&self, address: Option<Address>) -> io::Result<()> {
        // 0.0.0.0にすると、経路も一緒に消える
        self.set(libc::SIOCSIFADDR, |request| {
            request.ifru_addr = ipv4(Ipv4Addr::UNSPECIFIED);
        })?;
        let Some(address) = address else {
            return Ok(());
        };
        self.set(libc::SIOCSIFADDR, |request| {
            request.ifru_addr = ipv4(address.ip);
        })?;
        self.set(libc::SIOCSIFNETMASK, |request| {
            request.ifru_netmask = ipv4(address.netmask);
        })?;
        let Some(router) = address.router else {
            return Ok(());
        };
        // SAFETY: 整数とポインターだけの構造体なので、0で埋めた値も正しい
        let mut route: libc::rtentry = unsafe { mem::zeroed() };
        route.rt_dst = ipv4(Ipv4Addr::UNSPECIFIED);
        route.rt_genmask = ipv4(Ipv4Addr::UNSPECIFIED);
        route.rt_gateway = ipv4(router);
        route.rt_flags = libc::RTF_UP | libc::RTF_GATEWAY;
        // SAFETY: SIOCADDRTはrtentryを読むだけで、rt_devはNULLのまま
        check(unsafe { libc::ioctl(self.socket.as_raw_fd(), libc::SIOCADDRT as _, &route) })
    }

    fn set(
        &self,
        operation: libc::c_ulong,
        fill: impl FnOnce(&mut libc::__c_anonymous_ifr_ifru),
    ) -> io::Result<()> {
        // SAFETY: 整数だけを使う構造体なので、0で埋めた値も正しい
        let mut request: libc::ifreq = unsafe { mem::zeroed() };
        for (to, from) in request.ifr_name.iter_mut().zip(self.name.bytes()) {
            *to = from as libc::c_char;
        }
        fill(&mut request.ifr_ifru);
        // SAFETY: このファイルで使う要求は、どれもifreqを読むだけ
        check(unsafe { libc::ioctl(self.socket.as_raw_fd(), operation as _, &request) })
    }
}

fn ipv4(ip: Ipv4Addr) -> libc::sockaddr {
    let mut data = [0; 14];
    data[2..6].copy_from_slice(&ip.octets());
    address(libc::AF_INET as libc::sa_family_t, data)
}

fn address(family: libc::sa_family_t, data: [u8; 14]) -> libc::sockaddr {
    libc::sockaddr {
        sa_family: family,
        sa_data: data.map(|byte| byte as libc::c_char),
    }
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mac_addresses() {
        assert_eq!(
            parse_mac("02:00:5e:10:00:ff"),
            Some([2, 0, 0x5e, 0x10, 0, 0xff])
        );
        assert_eq!(parse_mac("02:00:5e:10:00"), None);
        assert_eq!(parse_mac("02:00:5e:10:00:zz"), None);
    }

    #[test]
    fn parses_addresses() {
        let address = Address {
            ip: Ipv4Addr::new(192, 0, 2, 7),
            netmask: Ipv4Addr::new(255, 255, 254, 0),
            router: Some(Ipv4Addr::new(192, 0, 2, 1)),
        };
        assert_eq!(parse_address("192.0.2.7/23 192.0.2.1"), Some(address));
        let alone = Address {
            router: None,
            ..address
        };
        assert_eq!(parse_address("192.0.2.7/23 "), Some(alone));
        for wrong in [
            "",
            "192.0.2.7",
            "192.0.2.7/33",
            "192.0.2.7/0",
            "192.0.2.7/23 x",
        ] {
            assert_eq!(parse_address(wrong), None, "{wrong}");
        }
    }
}
