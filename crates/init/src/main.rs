//! PID 1。基板の準備をして、映像プログラムとサーバーを見張る。
//!
//! 続けられなくなったら基板を再起動する。再起動すると純正のシステムに戻る。

mod dhcp;
mod media;
mod net;
mod usb;

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::OwnedFd,
        unix::{
            fs::{FileExt, OpenOptionsExt, chown},
            net::UnixListener,
            process::CommandExt,
        },
    },
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use common::{EXIT_REBOOT, SETTINGS_HEADER, setting};
use rustix::{
    mount::{MountFlags, mount},
    rand::{GetRandomFlags, getrandom},
    stdio::{dup2_stderr, dup2_stdout},
    system::{RebootCommand, reboot},
    thread::set_no_new_privs,
};

/// インストーラーは、予備側のデバイスツリー用区画の後ろ半分に設定を書く。
const SETTINGS_DEVICE: &str = "/dev/mmcblk0p13";
const SETTINGS_OFFSET: u64 = 512 * 1024;
const SETTINGS_SIZE: usize = 64 * 1024;

const VIDEO_USER: u32 = 1;
const SERVER_USER: u32 = 2;
const AUDIO_USER: u32 = 3;

fn main() {
    // どのスレッドのパニックでも、理由を残して再起動する
    std::panic::set_hook(Box::new(|info| {
        println!("init: {info}");
        restart();
    }));
    if let Err(error) = run() {
        println!("init: {error:#}");
    }
    restart();
}

fn restart() -> ! {
    let _ = reboot(RebootCommand::Restart);
    loop {
        thread::park();
    }
}

/// サーバーが再起動を頼んだら戻る。
fn run() -> Result<()> {
    mount_filesystems()?;

    // カーネルは、待つ相手がいる間だけ乱数の種を急いで集める。
    // サーバーの暗号ライブラリーは待たずに何度も調べ直すので、ここで待っておく
    thread::spawn(|| getrandom(&mut [0; 1], GetRandomFlags::empty()));

    // 標準出力をカーネルのログにつなぐ。シリアルと、再起動後も残るメモリーに出る
    fs::write("/proc/sys/kernel/printk_devkmsg", "on\n")?;
    let log = OpenOptions::new().write(true).open("/dev/kmsg")?;
    dup2_stdout(&log)?;
    dup2_stderr(&log)?;

    set_no_new_privs(true)?;

    let settings = read_settings().context("設定を読めない")?;
    let hostname = setting(&settings, "hostname").context("設定にhostnameがない")?;
    let mac = setting(&settings, "mac")
        .and_then(net::parse_mac)
        .context("設定にmacがない")?;

    // 映像やUSBが動かなくても、画面でログを見られるように先へ進む
    report("USB", usb::set_up());
    report("映像", give("/dev/video0", VIDEO_USER));
    report("映像", give("/dev/es_venc", VIDEO_USER));
    report("音声", give("/dev/snd/pcmC0D0c", AUDIO_USER));
    for device in [
        "/dev/watchdog0",
        "/dev/gpiochip0",
        "/dev/gpiochip1",
        "/dev/gpiochip2",
    ] {
        report("サーバー", give(device, SERVER_USER));
    }

    let video = listen("/run/video")?;
    let audio = listen("/run/audio")?;
    let media = listen("/run/media")?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .open("/run/settings")?
        .write_all(settings.as_bytes())?;
    chown("/run/settings", Some(SERVER_USER), Some(SERVER_USER))?;

    fs::write("/proc/sys/net/ipv4/ip_unprivileged_port_start", "443")?;
    // 遅い回線で古い映像が溜まらないように、送信待ちを短く保つ
    fs::write("/proc/sys/net/ipv4/tcp_notsent_lowat", "32768")?;
    let interface = retry(|| net::Interface::open("eth0", mac)).context("eth0を使えない")?;
    if let Some(address) = setting(&settings, "address") {
        let address = net::parse_address(address).context("設定のaddressの形が違う")?;
        interface
            .configure(Some(address))
            .context("アドレスの設定")?;
        println!("init: アドレスは{}", address.ip);
    } else {
        let hostname = hostname.to_owned();
        thread::spawn(move || {
            let Err(error) = dhcp::run(interface, mac, &hostname);
            panic!("DHCP: {error:#}");
        });
    }

    thread::spawn(move || {
        let mut command = program("/video", VIDEO_USER);
        command.stdin(Stdio::from(OwnedFd::from(video)));
        report("映像", supervise(command));
    });
    thread::spawn(move || {
        let mut command = program("/audio", AUDIO_USER);
        command.stdin(Stdio::from(OwnedFd::from(audio)));
        report("音声", supervise(command));
    });
    thread::spawn(move || media::run(&media));
    supervise(program("/server", SERVER_USER))
}

fn mount_filesystems() -> Result<()> {
    for (kind, target, options) in [
        ("proc", "/proc", c"hidepid=2"),
        ("sysfs", "/sys", c""),
        ("devtmpfs", "/dev", c""),
        ("configfs", "/sys/kernel/config", c""),
        ("tmpfs", "/run", c"mode=755,size=1m"),
    ] {
        let flags = MountFlags::NOSUID | MountFlags::NOEXEC;
        mount(kind, target, kind, flags, options).with_context(|| format!("{target}のマウント"))?;
    }
    Ok(())
}

fn read_settings() -> Result<String> {
    let mut settings = vec![0; SETTINGS_SIZE];
    retry(|| File::open(SETTINGS_DEVICE))?.read_exact_at(&mut settings, SETTINGS_OFFSET)?;
    let end = settings.iter().position(|&byte| byte == 0).unwrap_or(0);
    settings.truncate(end);
    let settings = String::from_utf8(settings)?;
    if settings.lines().next() != Some(SETTINGS_HEADER) {
        bail!("区画に設定がない");
    }
    Ok(settings)
}

/// 機器の検出はinitの起動後も続くので、見つかるまで待つ。
fn retry<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match attempt() {
            Err(_) if start.elapsed() < Duration::from_secs(10) => {
                thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

/// サーバーだけがつなげるソケットを作る。
fn listen(path: &str) -> Result<UnixListener> {
    let listener = UnixListener::bind(path).context(path.to_owned())?;
    chown(path, Some(SERVER_USER), Some(SERVER_USER))?;
    Ok(listener)
}

fn give(device: impl AsRef<Path>, user: u32) -> Result<()> {
    let device = device.as_ref();
    chown(device, Some(user), Some(user)).with_context(|| device.display().to_string())
}

fn report(what: &str, result: Result<()>) {
    if let Err(error) = result {
        println!("init: {what}: {error:#}");
    }
}

fn program(path: &str, user: u32) -> Command {
    let mut command = Command::new(path);
    command.uid(user).gid(user).env_clear().stdin(Stdio::null());
    command
}

/// 終わったら1秒おいて起動し直す。サーバーが止まり続けたら、ウォッチドッグが基板を再起動する。
fn supervise(mut command: Command) -> Result<()> {
    loop {
        let status = command.status()?;
        println!("init: {}: {status}", command.get_program().display());
        if status.code() == Some(EXIT_REBOOT) {
            return Ok(());
        }
        thread::sleep(Duration::from_secs(1));
    }
}
