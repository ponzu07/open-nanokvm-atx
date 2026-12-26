//! PCに見せるUSBの機器を、configfsに組み立てる。
//!
//! 名前と並びは純正に合わせる。サーバーはconfigfsの中を直接見て状態を知り、
//! PCは番号と並びで機器を覚えているため。もとにしたのは、Sipeedが姉妹機のために
//! 公開しているusbdev.sh(https://github.com/sipeed/NanoKVM-Go、GPL-3.0)。

use std::{fs, io, os::unix::fs::symlink, path::PathBuf, thread, time::Duration};

use anyhow::{Context, Result};

use crate::{
    Root, disk,
    hid::{DEVICES, Device},
    network::{self, Network},
};

const GADGET: &str = "/sys/kernel/config/usb_gadget/g0";
/// サーバーが、キーボードとマウスだけのモードかどうかを見るファイル。
const HID_ONLY: &str = "/dev/shm/tmp/hid_only";
/// 外しておく時間。Linuxは、ドライブを読んでいる途中で外されると、戻るのを0.8秒まで待ち、
/// 戻れば中身が替わっていても、CDやディスクなどの種類を見直さない(hub_port_wait_reset)。
const UNPLUGGED: Duration = Duration::from_secs(1);
const SERIAL: &str = "acm.usb0";

/// カーネルが組み合わせを断ったときに、外していく順。
/// 本体のUSBコントローラーには送信用のエンドポイントが7つあり、ページで選べるものを全部入れると、
/// ちょうど使い切る。だから、/bootにファイルを置いて足すもの(シリアルとRNDIS)から外す。
const DROP_ORDER: [&str; 6] = [
    SERIAL,
    "rndis.usb0",
    "uac2.usb0",
    "ncm.usb0",
    "mass_storage.disk1",
    "mass_storage.disk0",
];

/// 組み立てて、PCにつなぐ。サーバーはこのあとでイメージを入れるので、PCが見つけるのは待たない。
/// 一部の機能を外したら、falseを返す。
pub fn start(root: &Root, hid_only: bool) -> Result<bool> {
    // 時間がかかることがあるので、PCから外す前に行う
    if let Err(error) = disk::flush() {
        root.note(&format!("/dataを書き終えられない: {error:#}"));
    }
    clear(root)?;
    let gadget = Gadget(root);
    let networks = if hid_only {
        vec![]
    } else {
        network::requested(root)
    };
    let built = gadget.build(hid_only, &networks)?;
    let bound = gadget.bind()?;
    network::apply(root, &networks);
    if hid_only {
        fs::write(root.path(HID_ONLY), "").context(HID_ONLY)?;
    }
    Ok(built && bound)
}

pub fn stop(root: &Root) -> Result<()> {
    network::apply(root, &[]);
    clear(root)
}

/// PCから外して、機能を全部消す。
fn clear(root: &Root) -> Result<()> {
    let gadget = Gadget(root);
    let shared = gadget.path("configs/c.1/mass_storage.disk1").exists();
    gadget.take_apart()?;
    // 本体は、前に読んだ中身を覚えている。読み直さずに書くと、PCが書いたファイルを消してしまう
    if shared && let Err(error) = disk::run(root, "restart") {
        root.note(&format!("仮想ディスクを読み直せない: {error:#}"));
    }
    Ok(())
}

/// 見せている機能も、入れてあるイメージもそのままで、PCにつなぎ直す。
pub fn reconnect(root: &Root) -> Result<bool> {
    let gadget = Gadget(root);
    gadget.unbind()?;
    gadget.bind()
}

struct Gadget<'a>(&'a Root);

impl Gadget<'_> {
    fn build(&self, hid_only: bool, networks: &[Network]) -> Result<bool> {
        self.describe(hid_only, !networks.is_empty())?;
        let (speed, interval) = if self.0.exists("/etc/kvm/usb-highspeed") {
            ("high-speed", "4") // 125マイクロ秒の2の(4-1)乗倍で、1ミリ秒
        } else {
            ("full-speed", "1") // 1ミリ秒
        };
        self.write("max_speed", speed)?;

        let mut complete = true;
        for network in networks {
            complete &= self.add(network.function, || self.network(network));
        }
        for device in &DEVICES {
            self.input(device, interval)?;
            self.link(device.function)?;
        }
        if hid_only {
            return Ok(complete);
        }
        if self.0.exists("/boot/usb.acm") {
            complete &= self.add(SERIAL, || Ok(()));
        }
        if self.0.exists("/boot/usb.disk0") {
            complete &= self.add("mass_storage.disk0", || {
                self.drive("mass_storage.disk0")?;
                if self.0.exists("/boot/usb.disk0.ro") {
                    self.write("functions/mass_storage.disk0/lun.0/ro", "1")?;
                }
                Ok(())
            });
        } else if self.0.exists("/boot/usb.disk1.emmc") && self.0.exists("/exfat.img") {
            complete &= self.add("mass_storage.disk1", || {
                self.drive("mass_storage.disk1")?;
                self.write("functions/mass_storage.disk1/lun.0/file", "/exfat.img")
            });
        }
        if self.0.exists("/boot/usb.uac2") {
            complete &= self.add("uac2.usb0", || self.microphone());
        }
        Ok(complete)
    }

    fn describe(&self, hid_only: bool, network: bool) -> Result<()> {
        self.create("")?;
        self.write("bcdUSB", "0x0200")?;
        // 複数の機能を持つ機器
        self.write("bDeviceClass", "0xEF")?;
        self.write("bDeviceSubClass", "0x02")?;
        self.write("bDeviceProtocol", "0x01")?;
        self.create("strings/0x409")?;
        for (attribute, setting, default) in [
            ("idVendor", "usb.vid", "0x3346"),
            ("idProduct", "usb.pid", "0x1009"),
            ("bcdDevice", "usb.bcddevice", "0x0623"),
            (
                "strings/0x409/serialnumber",
                "usb.serialnumber",
                "0123456789ABCDEF",
            ),
            ("strings/0x409/manufacturer", "usb.manufacturer", "sipeed"),
            ("strings/0x409/product", "usb.product", "NanoKVMPro"),
        ] {
            self.write_setting(attribute, setting, default)?;
        }

        self.create("configs/c.1")?;
        // PCの電源から動き、スリープ中のPCを起こせる
        self.write("configs/c.1/bmAttributes", "0xA0")?;
        self.write("configs/c.1/MaxPower", "200")?;
        self.create("configs/c.1/strings/0x409")?;
        self.write(
            "configs/c.1/strings/0x409/configuration",
            if hid_only {
                "NanoKVMPro HID-only"
            } else {
                "NanoKVMPro"
            },
        )?;

        // Windowsに、ネットワークのドライバーを自分で選ばせる
        self.write("os_desc/use", if network { "1" } else { "0" })?;
        if network {
            self.write("os_desc/b_vendor_code", "0xCD")?;
            self.write("os_desc/qw_sign", "MSFT100")?;
            symlink(self.path("configs/c.1"), self.path("os_desc/c.1")).context("os_desc/c.1")?;
        }
        Ok(())
    }

    fn input(&self, device: &Device, interval: &str) -> Result<()> {
        let directory = format!("functions/{}", device.function);
        self.create(&directory)?;
        for (attribute, value) in [
            ("subclass", device.subclass),
            ("protocol", device.protocol),
            ("report_length", device.report_length),
            ("no_out_endpoint", "1"),
            ("interval", interval),
            ("wakeup_on_write", "1"),
        ] {
            self.write(&format!("{directory}/{attribute}"), value)?;
        }
        self.write(
            &format!("{directory}/report_desc"),
            device.report_descriptor,
        )
    }

    fn network(&self, network: &Network) -> Result<()> {
        let directory = format!("functions/{}", network.function);
        for (attribute, setting, default) in [
            ("dev_addr", "dev_mac", &network.device),
            ("host_addr", "host_mac", &network.host),
        ] {
            let setting = format!("{}.{setting}", network.mode);
            self.write_setting(&format!("{directory}/{attribute}"), &setting, default)?;
        }
        let windows = format!("{directory}/os_desc/interface.{}", network.mode);
        if network.mode == "rndis" {
            self.write(&format!("{directory}/class"), "e0")?;
            self.write(&format!("{directory}/subclass"), "01")?;
            self.write(&format!("{directory}/protocol"), "03")?;
            self.write(&format!("{windows}/compatible_id"), "RNDIS")?;
            self.write(&format!("{windows}/sub_compatible_id"), "5162001")
        } else {
            self.write(&format!("{windows}/compatible_id"), "WINNCM")
        }
    }

    fn drive(&self, function: &str) -> Result<()> {
        // 製造元8文字、製品名16文字、版4文字
        for (attribute, setting, default) in [
            (
                "inquiry_string",
                "disk.inquiry_string",
                "sipeed  Flash Drive     1.00",
            ),
            (
                "inquiry_string_cdrom",
                "disk.inquiry_string_cdrom",
                "sipeed  Optical Drive   1.00",
            ),
        ] {
            let attribute = format!("functions/{function}/lun.0/{attribute}");
            self.write_setting(&attribute, setting, default)?;
        }
        Ok(())
    }

    /// 書かない項目(48kHz、16bit、ステレオなど)は、カーネルの既定値が純正の値と同じ。
    fn microphone(&self) -> Result<()> {
        for (attribute, value) in [
            ("c_chmask", "0"), // PCから本体への音は受けない
            // 音量とミュートの操作は、エンドポイントを1つ余分に使う
            ("p_volume_present", "0"),
            ("p_mute_present", "0"),
        ] {
            self.write(&format!("functions/uac2.usb0/{attribute}"), value)?;
        }
        self.write_setting(
            "functions/uac2.usb0/function_name",
            "uac2.function_name",
            "NanoKVMPro Audio",
        )
    }

    /// なくてもキーボードとマウスは使える機能を足す。できなければ、記録して先へ進む。
    fn add(&self, function: &str, set_up: impl FnOnce() -> Result<()>) -> bool {
        let result = self
            .create(&format!("functions/{function}"))
            .and_then(|()| set_up())
            .and_then(|()| self.link(function));
        if let Err(error) = &result {
            self.0.note(&format!("{function}を外した: {error:#}"));
            self.remove(function);
        }
        result.is_ok()
    }

    /// PCにつなぐ。カーネルが断ったら、つなげるまで機能を外していく。
    fn bind(&self) -> Result<bool> {
        let controller = fs::read_dir(self.0.path("/sys/class/udc"))
            .and_then(|mut list| list.next().ok_or(io::ErrorKind::NotFound)?)
            .context("USBコントローラーがない")?;
        let mut linked = DROP_ORDER
            .into_iter()
            .filter(|function| self.path(&format!("configs/c.1/{function}")).exists());
        let mut complete = true;
        while let Err(error) = self.write("UDC", controller.file_name().as_encoded_bytes()) {
            let function = linked.next().ok_or(error)?;
            self.0.note(&format!(
                "カーネルがこの組み合わせを断ったので、{function}を外した"
            ));
            self.remove(function);
            complete = false;
        }
        Ok(complete)
    }

    fn unbind(&self) -> Result<()> {
        let bound = fs::read_to_string(self.path("UDC")).unwrap_or_default();
        if !bound.trim().is_empty() {
            self.write("UDC", "\n")?;
            thread::sleep(UNPLUGGED);
        }
        Ok(())
    }

    /// PCから外し、機能を全部消す。文字列などの残りは、次に組み立てるときに書き直す。
    fn take_apart(&self) -> Result<()> {
        self.unbind()?;
        let _ = fs::remove_file(self.0.path(HID_ONLY));
        let _ = fs::remove_file(self.path("os_desc/c.1"));
        let Ok(functions) = fs::read_dir(self.path("functions")) else {
            return Ok(()); // まだ一度も組み立てていない
        };
        for function in functions {
            self.remove(&function?.file_name().to_string_lossy());
        }
        Ok(())
    }

    fn remove(&self, function: &str) {
        let _ = fs::remove_file(self.path(&format!("configs/c.1/{function}")));
        // シリアルポートを開いたままのプログラムがあると、カーネルは消すのを終わらせずに待ち続ける。
        // 消さなければ、つながりが切れるだけで済む
        if function == SERIAL {
            return;
        }
        match fs::remove_dir(self.path(&format!("functions/{function}"))) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                self.0.note(&format!("{function}を消せない: {error}"));
            }
            _ => {}
        }
    }

    fn link(&self, function: &str) -> Result<()> {
        symlink(
            self.path(&format!("functions/{function}")),
            self.path(&format!("configs/c.1/{function}")),
        )
        .with_context(|| function.to_owned())
    }

    /// 前に作ったものが残っていれば、そのまま使う。
    fn create(&self, name: &str) -> Result<()> {
        match fs::create_dir(self.path(name)) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                Err(error).with_context(|| name.to_owned())
            }
            _ => Ok(()),
        }
    }

    fn write(&self, name: &str, value: impl AsRef<[u8]>) -> Result<()> {
        fs::write(self.path(name), value).with_context(|| name.to_owned())
    }

    /// /bootのファイルで変えられる値を書く。カーネルが受け付けない中身なら、元の値にする。
    fn write_setting(&self, name: &str, setting: &str, default: &str) -> Result<()> {
        let setting = format!("/boot/{setting}");
        if let Some(value) = self.0.setting(&setting) {
            match self.write(name, value) {
                Ok(()) => return Ok(()),
                Err(error) => self.0.note(&format!("{setting}を使えない: {error:#}")),
            }
        }
        self.write(name, default)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path(GADGET).join(name)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const INPUTS: [&str; 3] = ["hid.GS0", "hid.GS1", "hid.GS2"];

    /// 空のディレクトリーに、カーネルが自分で作る分だけを用意する。
    fn fake(files: &[(&str, &str)]) -> (TempDir, Root) {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::new(directory.path());
        for name in ["/boot", "/etc/kvm", "/sys/class/udc/8000000.usb"] {
            fs::create_dir_all(root.path(name)).unwrap();
        }
        for name in [
            "configs",
            "strings",
            "os_desc",
            "functions/rndis.usb0/os_desc/interface.rndis",
            "functions/ncm.usb0/os_desc/interface.ncm",
            "functions/mass_storage.disk0/lun.0",
            "functions/mass_storage.disk1/lun.0",
        ] {
            fs::create_dir_all(root.path(GADGET).join(name)).unwrap();
        }
        fs::create_dir_all(root.path("/sys/kernel/config/usb_gadget/g0/configs/c.1/strings"))
            .unwrap();
        for (name, content) in files {
            fs::write(root.path(name), content).unwrap();
        }
        (directory, root)
    }

    fn read(root: &Root, name: &str) -> String {
        fs::read_to_string(root.path(GADGET).join(name)).unwrap()
    }

    fn linked(root: &Root) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(root.path(GADGET).join("configs/c.1"))
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_symlink())
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn build(root: &Root, hid_only: bool) {
        assert!(
            Gadget(root)
                .build(hid_only, &network::requested(root))
                .unwrap()
        );
    }

    #[test]
    fn shows_only_keyboard_and_mice_by_default() {
        let (_directory, root) = fake(&[]);
        build(&root, false);
        assert_eq!(linked(&root), INPUTS);
        for (name, value) in [
            ("idVendor", "0x3346"),
            ("idProduct", "0x1009"),
            ("bcdDevice", "0x0623"),
            ("strings/0x409/manufacturer", "sipeed"),
            ("strings/0x409/product", "NanoKVMPro"),
            ("strings/0x409/serialnumber", "0123456789ABCDEF"),
            ("configs/c.1/strings/0x409/configuration", "NanoKVMPro"),
            ("max_speed", "full-speed"),
            ("functions/hid.GS0/interval", "1"),
            ("functions/hid.GS0/report_length", "8"),
            ("functions/hid.GS1/report_length", "4"),
            ("functions/hid.GS2/report_length", "6"),
            ("os_desc/use", "0"),
        ] {
            assert_eq!(read(&root, name), value, "{name}");
        }
        assert!(Gadget(&root).bind().unwrap());
        assert_eq!(read(&root, "UDC"), "8000000.usb");
    }

    #[test]
    fn takes_the_names_from_boot() {
        let (_directory, root) = fake(&[
            ("/boot/usb.vid", "0x046d\n"),
            ("/boot/usb.product", "USB Receiver\n"),
            ("/boot/usb.manufacturer", "\n"),
            ("/boot/usb.disk0", ""),
            ("/boot/usb.disk0.ro", ""),
            ("/boot/disk.inquiry_string", "ACME    Stick           2.00"),
            ("/etc/kvm/usb-highspeed", ""),
        ]);
        build(&root, false);
        for (name, value) in [
            ("idVendor", "0x046d"),
            ("strings/0x409/product", "USB Receiver"),
            ("strings/0x409/manufacturer", "sipeed"),
            ("max_speed", "high-speed"),
            ("functions/hid.GS0/interval", "4"),
            ("functions/mass_storage.disk0/lun.0/ro", "1"),
            (
                "functions/mass_storage.disk0/lun.0/inquiry_string",
                "ACME    Stick           2.00",
            ),
            (
                "functions/mass_storage.disk0/lun.0/inquiry_string_cdrom",
                "sipeed  Optical Drive   1.00",
            ),
        ] {
            assert_eq!(read(&root, name), value, "{name}");
        }
    }

    #[test]
    fn shows_what_boot_asks_for() {
        let (_directory, root) = fake(&[
            ("/device_key", "0123456789abcdef\n"),
            ("/boot/usb.ncm", ""),
            ("/boot/usb.rndis", ""),
            ("/boot/ncm.host_mac", "02:00:5e:10:00:01"),
            ("/boot/usb.uac2", ""),
            ("/boot/usb.acm", ""),
            ("/boot/usb.disk1.emmc", ""),
        ]);
        build(&root, false);
        // ディスクのイメージがまだない
        assert_eq!(
            linked(&root),
            [
                ["acm.usb0"].as_slice(),
                &INPUTS,
                &["ncm.usb0", "rndis.usb0", "uac2.usb0"]
            ]
            .concat()
        );
        assert_eq!(
            read(&root, "functions/ncm.usb0/host_addr"),
            "02:00:5e:10:00:01"
        );
        assert_eq!(
            read(&root, "functions/ncm.usb0/dev_addr"),
            "72:a3:f7:c9:4c:02"
        );
        assert_eq!(read(&root, "os_desc/use"), "1");

        fs::write(root.path("/exfat.img"), "").unwrap();
        for (flag, disk) in [
            ("", "mass_storage.disk1"),
            ("/boot/usb.disk0", "mass_storage.disk0"),
        ] {
            if !flag.is_empty() {
                fs::write(root.path(flag), "").unwrap();
            }
            let _ = Gadget(&root).take_apart();
            build(&root, false);
            let drives: Vec<_> = linked(&root)
                .into_iter()
                .filter(|name| name.starts_with("mass"))
                .collect();
            assert_eq!(drives, [disk]);
        }
        assert_eq!(
            read(&root, "functions/mass_storage.disk1/lun.0/file"),
            "/exfat.img"
        );

        let _ = Gadget(&root).take_apart();
        assert_eq!(linked(&root), [""; 0]);
        Gadget(&root).build(true, &[]).unwrap();
        assert_eq!(linked(&root), INPUTS);
        assert_eq!(
            read(&root, "configs/c.1/strings/0x409/configuration"),
            "NanoKVMPro HID-only"
        );
    }

    #[test]
    fn drops_everything_but_keyboard_and_mice_when_refused() {
        let (_directory, root) = fake(&[
            ("/boot/usb.ncm", ""),
            ("/boot/usb.uac2", ""),
            ("/boot/usb.disk0", ""),
        ]);
        build(&root, false);
        // 書き込みがいつも失敗する
        fs::create_dir(root.path(GADGET).join("UDC")).unwrap();
        assert!(Gadget(&root).bind().is_err());
        assert_eq!(linked(&root), INPUTS);
    }
}
