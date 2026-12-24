//! PCに見せるUSBのキーボードとマウス。

use std::{fs, io, os::unix::fs::chown, path::Path};

use anyhow::{Context, Result};

use crate::SERVER_USER;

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

pub fn set_up() -> Result<()> {
    let gadget = Path::new("/sys/kernel/config/usb_gadget/kvm");
    let write = |name: &str, value: &[u8]| {
        fs::write(gadget.join(name), value).with_context(|| name.to_owned())
    };

    create(gadget)?;
    // Linuxのガジェットが広く使う番号
    write("idVendor", b"0x1d6b")?;
    write("idProduct", b"0x0104")?;
    // キーボードとマウスには十分で、基板の配線でも安定する
    write("max_speed", b"full-speed")?;
    create(&gadget.join("strings/0x409"))?;
    write("strings/0x409/manufacturer", b"open-nanokvm-atx")?;
    write("strings/0x409/product", b"KVM")?;
    create(&gadget.join("configs/c.1"))?;
    // スリープ中のPCを起こせる機器だと伝える
    write("configs/c.1/bmAttributes", b"0xa0")?;

    // BIOSに見分けさせるのはキーボードだけ。ブート用のマウス(2)は相対座標と決まっている
    for (function, boot, report, length) in [
        ("hid.keyboard", b"1", KEYBOARD, b"8"),
        ("hid.mouse", b"0", MOUSE, b"6"),
    ] {
        let directory = format!("functions/{function}");
        create(&gadget.join(&directory))?;
        write(&format!("{directory}/subclass"), boot)?;
        write(&format!("{directory}/protocol"), boot)?;
        write(&format!("{directory}/report_length"), length)?;
        write(&format!("{directory}/report_desc"), report)?;
        write(&format!("{directory}/interval"), b"1")?;
        write(&format!("{directory}/no_out_endpoint"), b"1")?;
        std::os::unix::fs::symlink(
            gadget.join(&directory),
            gadget.join("configs/c.1").join(function),
        )?;
    }

    let controller = crate::retry(|| {
        fs::read_dir("/sys/class/udc")?
            .next()
            .ok_or(io::ErrorKind::NotFound)?
    })
    .context("USBコントローラーがない")?;
    write("UDC", controller.file_name().as_encoded_bytes())?;
    // PCを起こす信号を、サーバーが出せるようにする
    chown(controller.path().join("srp"), Some(SERVER_USER), None).context("srp")
}

fn create(directory: &Path) -> Result<()> {
    fs::create_dir(directory).with_context(|| directory.display().to_string())
}
