//! PCに見せるUSBのキーボードとマウスとドライブ。

use std::{
    fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

use crate::{SERVER_USER, give, retry};

const DRIVE: &str = "mass_storage.image";

/// HID 1.11の付録Bにあるブートキーボード。JISのキーを含む0xE7までのキーコードを受け付ける。
const KEYBOARD: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, // キーボード
    0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, //
    0x75, 0x01, 0x95, 0x08, 0x81, 0x02, // 修飾キー(1ビットずつ)
    0x75, 0x08, 0x95, 0x01, 0x81, 0x01, // 予約
    0x05, 0x08, 0x19, 0x01, 0x29, 0x05, //
    0x75, 0x01, 0x95, 0x05, 0x91, 0x02, 0x75, 0x03, 0x95, 0x01, 0x91, 0x01, // LED
    0x05, 0x07, 0x19, 0x00, 0x29, 0xe7, 0x15, 0x00, 0x26, 0xe7, 0x00, //
    0x75, 0x08, 0x95, 0x06, 0x81, 0x00, // 押しているキー(6個まで)
    0xc0,
];

/// 画面上の位置を0から32767で送るマウス。
const MOUSE: &[u8] = &[
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, // マウス
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01, //
    0x75, 0x01, 0x95, 0x05, 0x81, 0x02, 0x75, 0x03, 0x95, 0x01, 0x81, 0x01, // ボタン
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x00, 0x26, 0xff, 0x7f, //
    0x75, 0x10, 0x95, 0x02, 0x81, 0x02, // XとY
    0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, // ホイール
    0xc0, 0xc0,
];

/// 動いた量を送るマウス。先頭の3バイトは、HID 1.11の付録Bにあるブートマウスと同じ並び。
const RELATIVE_MOUSE: &[u8] = &[
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, // マウス
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01, //
    0x75, 0x01, 0x95, 0x05, 0x81, 0x02, 0x75, 0x03, 0x95, 0x01, 0x81, 0x01, // ボタン
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, //
    0x75, 0x08, 0x95, 0x03, 0x81, 0x06, // X、Y、ホイール
    0xc0, 0xc0,
];

pub fn set_up() -> Result<()> {
    create("")?;
    // Linuxのガジェットが広く使う番号
    write("idVendor", "0x1d6b")?;
    write("idProduct", "0x0104")?;
    // キーボードとマウスには十分で、基板の配線でも安定する
    write("max_speed", "full-speed")?;
    create("strings/0x409")?;
    write("strings/0x409/manufacturer", "open-nanokvm-atx")?;
    write("strings/0x409/product", "KVM")?;
    create("configs/c.1")?;
    // スリープ中のPCを起こせる機器だと伝える
    write("configs/c.1/bmAttributes", "0xa0")?;

    // BIOSは、ブート用のキーボード(1)と、ブート用の相対座標のマウス(2)だけを使える
    for (function, subclass, protocol, report, length) in [
        ("hid.keyboard", "1", "1", KEYBOARD, "8"),
        ("hid.mouse", "0", "0", MOUSE, "6"),
        ("hid.relative", "1", "2", RELATIVE_MOUSE, "4"),
    ] {
        let directory = format!("functions/{function}");
        create(&directory)?;
        write(&format!("{directory}/subclass"), subclass)?;
        write(&format!("{directory}/protocol"), protocol)?;
        write(&format!("{directory}/report_length"), length)?;
        write(&format!("{directory}/report_desc"), report)?;
        write(&format!("{directory}/interval"), "1")?;
        write(&format!("{directory}/no_out_endpoint"), "1")?;
        link(function)?;
    }

    create(&format!("functions/{DRIVE}"))?;
    write(&format!("functions/{DRIVE}/lun.0/removable"), "1")?;
    write(&format!("functions/{DRIVE}/lun.0/ro"), "1")?;

    bind()
}

/// ドライブを見せる。付け外しの間、PCからはキーボードとマウスも1秒ほど外れる。
pub fn insert(image: &str, cdrom: bool) -> Result<()> {
    let lun = format!("functions/{DRIVE}/lun.0");
    unbind()?;
    link(DRIVE)?;
    write(&format!("{lun}/cdrom"), if cdrom { "1" } else { "0" })?;
    // イメージの大きさは、カーネルが受け付けを始めてから決まる
    retry(|| fs::write(path(&format!("{lun}/file")), image)).context("イメージを開けない")?;
    bind()
}

/// insertが途中で失敗した後でも、元に戻す。
pub fn eject() -> Result<()> {
    let _ = unbind();
    let _ = fs::remove_file(path(&format!("configs/c.1/{DRIVE}")));
    write(&format!("functions/{DRIVE}/lun.0/forced_eject"), "1")?;
    bind()
}

fn bind() -> Result<()> {
    let controller = retry(|| {
        fs::read_dir("/sys/class/udc")?
            .next()
            .ok_or(io::ErrorKind::NotFound)?
    })
    .context("USBコントローラーがない")?;
    write("UDC", controller.file_name().as_encoded_bytes())?;
    for device in ["/dev/hidg0", "/dev/hidg1", "/dev/hidg2"] {
        give(device, SERVER_USER)?;
    }
    // PCを起こす信号を、サーバーが出せるようにする
    give(controller.path().join("srp"), SERVER_USER)
}

fn unbind() -> Result<()> {
    write("UDC", "\n")
}

fn link(function: &str) -> Result<()> {
    symlink(
        path(&format!("functions/{function}")),
        path(&format!("configs/c.1/{function}")),
    )
    .with_context(|| function.to_owned())
}

fn create(name: &str) -> Result<()> {
    fs::create_dir(path(name)).with_context(|| name.to_owned())
}

fn write(name: &str, value: impl AsRef<[u8]>) -> Result<()> {
    fs::write(path(name), value).with_context(|| name.to_owned())
}

fn path(name: &str) -> PathBuf {
    Path::new("/sys/kernel/config/usb_gadget/kvm").join(name)
}
