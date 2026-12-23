//! 純正のシステムの上でインストーラーから呼ばれ、設定を標準出力に書く。
//!
//! 使い方: setup ホスト名 MACアドレス [証明書に入れる名前やIPアドレス]... < パスワード

use std::{env, io};

use anyhow::{Context, Result, ensure};
use argon2::{Argon2, PasswordHasher};
use common::SETTINGS_HEADER;
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, KeyPair,
    PKCS_ECDSA_P256_SHA256,
};
use time::{Duration, OffsetDateTime};

fn main() -> Result<()> {
    let mut arguments = env::args().skip(1);
    let hostname = arguments.next().context("ホスト名がない")?;
    let mac = arguments.next().context("MACアドレスがない")?;
    ensure!(is_hostname(&hostname), "ホスト名に使えない文字がある");
    ensure!(mac.len() == 17, "MACアドレスの形が違う");

    let mut password = String::new();
    io::stdin().read_line(&mut password)?;
    let password = password.trim_end_matches(['\r', '\n']);
    ensure!(
        (8..=256).contains(&password.chars().count()),
        "パスワードは8文字以上256文字以下にする"
    );
    let password = Argon2::default().hash_password(password.as_bytes())?;

    let mut names = vec![hostname.clone()];
    names.extend(arguments);
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let mut certificate = CertificateParams::new(names)?;
    certificate.distinguished_name = DistinguishedName::new();
    certificate
        .distinguished_name
        .push(DnType::CommonName, hostname.as_str());
    certificate.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    // これより長い証明書を受け付けないブラウザーがある
    let start = OffsetDateTime::now_utc() - Duration::DAY;
    certificate.not_before = start;
    certificate.not_after = start + 825 * Duration::DAY;
    let certificate = certificate.self_signed(&key)?;

    println!("{SETTINGS_HEADER}");
    println!("hostname {hostname}");
    println!("mac {mac}");
    println!("password {password}");
    print!("{}{}", key.serialize_pem(), certificate.pem());
    Ok(())
}

fn is_hostname(text: &str) -> bool {
    (1..=63).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}
