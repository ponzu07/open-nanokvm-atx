//! 利用者とLANから届いた値の確認。

use std::net::IpAddr;

/// 機器のアドレスとして使えるもの。
pub fn address(text: &str) -> Option<IpAddr> {
    let address: IpAddr = text.trim().parse().ok()?;
    let address = address.to_canonical();
    let usable = match address {
        IpAddr::V4(address) => !address.is_broadcast(),
        // どのLANのものかが、アドレスだけでは決まらない
        IpAddr::V6(address) => !address.is_unicast_link_local(),
    };
    (usable && !address.is_unspecified() && !address.is_loopback() && !address.is_multicast())
        .then_some(address)
}

/// ページがリンクにするので、ホスト名に使う文字だけを通す。空でもよい。
pub fn host_name(text: &str) -> Option<String> {
    let name = text.trim().trim_end_matches('.').to_lowercase();
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    };
    (name.is_empty() || name.len() <= 253 && name.split('.').all(is_label)).then_some(name)
}

/// 区切りが-でも、区切りがなくても、aa:bb:cc:dd:ee:ffの形にする。空でもよい。
pub fn mac(text: &str) -> Option<String> {
    let digits = text.trim().replace([':', '-'], "").to_lowercase();
    let is_mac = digits.len() == 12 && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !is_mac {
        return digits.is_empty().then_some(digits);
    }
    let pairs: Vec<_> = digits
        .as_bytes()
        .chunks(2)
        .map(String::from_utf8_lossy)
        .collect();
    Some(pairs.join(":"))
}

/// 名前や備考。
pub fn text(text: &str, max: usize) -> Option<String> {
    let text = text.trim();
    (text.chars().count() <= max && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_addresses_of_devices() {
        for (text, expected) in [
            ("192.0.2.10", Some("192.0.2.10")),
            (" 100.64.0.1 ", Some("100.64.0.1")),
            ("::ffff:192.0.2.10", Some("192.0.2.10")),
            ("2001:DB8::1", Some("2001:db8::1")),
            ("fd00::1", Some("fd00::1")),
            ("", None),
            ("192.0.2", None),
            ("192.0.2.010", None),
            ("192.0.2.10:80", None),
            ("kvm.local", None),
            ("0.0.0.0", None),
            ("127.0.0.1", None),
            ("::ffff:127.0.0.1", None),
            ("::1", None),
            ("224.0.0.251", None),
            ("255.255.255.255", None),
            ("fe80::1", None),
            ("fe80::1%eth0", None),
        ] {
            let address = address(text).map(|address| address.to_string());
            assert_eq!(address.as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn accepts_host_names() {
        assert_eq!(host_name("KVM-1a2b.local.").unwrap(), "kvm-1a2b.local");
        assert_eq!(host_name(" ").unwrap(), "");
        for text in [
            "a b",
            "a..b",
            "a/b",
            "a:80",
            "<b>",
            "user@host",
            "日本",
            &"a".repeat(64),
        ] {
            assert_eq!(host_name(text), None, "{text}");
        }
        assert_eq!(host_name(&["a".repeat(63).as_str(); 4].join(".")), None);
    }

    #[test]
    fn normalizes_mac_addresses() {
        for text in ["02:00:5E:00:53:01", "02-00-5e-00-53-01", "02005e005301"] {
            assert_eq!(mac(text).unwrap(), "02:00:5e:00:53:01");
        }
        assert_eq!(mac("").unwrap(), "");
        for text in [
            "02:00:5e:00:53",
            "02:00:5e:00:53:0g",
            "02:00:5e:00:53:01:02",
            "x",
        ] {
            assert_eq!(mac(text), None, "{text}");
        }
    }

    #[test]
    fn limits_text() {
        assert_eq!(text(" 棚1 ", 2).unwrap(), "棚1");
        assert_eq!(text("棚10", 2), None);
        assert_eq!(text("a\nb", 9), None);
    }
}
