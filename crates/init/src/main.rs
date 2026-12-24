//! PID 1。基板の準備をして、映像プログラムとサーバーを見張る。
//!
//! 続けられなくなったら基板を再起動する。

mod dhcp;
mod media;
mod net;
mod slot;
mod usb;

use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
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

use anyhow::{Context, Result, ensure};
use common::{SETTINGS_HEADER, request, setting};
use gpiocdev::find_named_line;
use rustix::{
    mount::{MountFlags, mount},
    process::{Pid, Signal, kill_process_group},
    rand::{GetRandomFlags, getrandom},
    stdio::{dup2_stderr, dup2_stdout},
    system::{RebootCommand, reboot},
    thread::set_no_new_privs,
};

/// インストーラーは、B側のデバイスツリー用区画の後ろ半分に設定を書く。
const SETTINGS_DEVICE: &str = "/dev/mmcblk0";
const SETTINGS_OFFSET: u64 = (21248 + 512) * 1024;
const SETTINGS_SIZE: usize = 64 * 1024;

/// 起動からこの時間がたったとき、導入してから一度もログインがないか、
/// 起動してから一度もLANにつながっていなければ、純正に戻る。
/// 戻らなければ、このあとの再起動でも純正には移らない。
const TRIAL: Duration = Duration::from_secs(15 * 60);
/// サーバーの依頼と同じパイプで、TRIALがたったことを伝える。
const TRIAL_OVER: u8 = b't';

const NETWORK: &str = "eth0";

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
    // カーネルが止まりきれずに固まったら、ウォッチドッグに再起動させる。
    // 起動し直したサーバーも含めて、書き込み続けるものを残さない
    let _ = fs::remove_file("/dev/watchdog0");
    let _ = kill_process_group(Pid::INIT, Signal::KILL); // initのほかのすべて
    let _ = reboot(RebootCommand::Restart);
    loop {
        thread::park();
    }
}

/// 再起動するときに戻る。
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

    let slot = slot::Slot::current().context("起動した側が分からない")?;
    let (settings, mut confirmed) = read_settings().context("設定を読めない")?;
    let hostname = setting(&settings, "hostname").context("設定にhostnameがない")?;
    let mac = setting(&settings, "mac")
        .and_then(net::parse_mac)
        .context("設定にmacがない")?;

    // 映像やUSBが動かなくても、画面でログを見られるように先へ進む
    report("USB", usb::set_up());
    report("映像", give("/dev/video0", VIDEO_USER));
    report("映像", give("/dev/es_venc", VIDEO_USER));
    report("音声", give("/dev/snd/pcmC0D0c", AUDIO_USER));
    report("サーバー", give("/dev/watchdog0", SERVER_USER));
    // GPIOの番号は、ドライバーの並びで変わる
    for name in ["atx-power", "atx-reset", "atx-power-led"] {
        let line = find_named_line(name).context(name);
        report("ATX", line.and_then(|line| give(line.chip, SERVER_USER)));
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
    let interface = retry(|| net::Interface::open(NETWORK, mac)).context("eth0を使えない")?;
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

    let (requests, sender) = io::pipe()?;
    let mut timer = sender.try_clone()?;
    supervise("/video", VIDEO_USER, OwnedFd::from(video).into());
    supervise("/audio", AUDIO_USER, OwnedFd::from(audio).into());
    supervise("/server", SERVER_USER, sender.into());
    thread::spawn(move || media::run(&media));
    thread::spawn(move || {
        thread::sleep(TRIAL);
        timer.write_all(&[TRIAL_OVER])
    });

    for request in BufReader::new(requests).bytes() {
        match request? {
            request::LOGGED_IN if !confirmed => {
                report("ログインの記録", confirm());
                confirmed = true;
            }
            TRIAL_OVER if confirmed && net::has_connected(NETWORK) => slot.keep()?,
            TRIAL_OVER => {
                println!("init: ログインがないか、LANにつながらないので、純正に戻る");
                break;
            }
            request::RESTART => {
                println!("init: 頼まれて再起動する");
                slot.keep()?;
                break;
            }
            request::STOCK => {
                println!("init: 頼まれて純正に戻る");
                slot.leave()?;
                break;
            }
            _ => {}
        }
    }
    Ok(())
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

/// 設定と、導入してからログインがあったかを返す。
fn read_settings() -> Result<(String, bool)> {
    let mut data = vec![0; SETTINGS_SIZE + 1];
    retry(|| File::open(SETTINGS_DEVICE))?.read_exact_at(&mut data, SETTINGS_OFFSET)?;
    let confirmed = data.pop() == Some(1);
    data.truncate(data.iter().position(|&byte| byte == 0).unwrap_or(0));
    let settings = String::from_utf8(data)?;
    ensure!(
        settings.lines().next() == Some(SETTINGS_HEADER),
        "区画に設定がない"
    );
    Ok((settings, confirmed))
}

/// ログインがあったことを、設定のすぐ後ろに記録する。インストーラーが0に戻す。
fn confirm() -> Result<()> {
    let device = OpenOptions::new().write(true).open(SETTINGS_DEVICE)?;
    device.write_all_at(&[1], SETTINGS_OFFSET + SETTINGS_SIZE as u64)?;
    Ok(device.sync_all()?)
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

/// 別のユーザーで動かし続ける。終わったら1秒おいて起動し直す。
/// サーバーが止まり続けたら、ウォッチドッグが基板を再起動する。
fn supervise(path: &'static str, user: u32, input: Stdio) {
    let mut command = Command::new(path);
    command.uid(user).gid(user).env_clear().stdin(input);
    thread::spawn(move || {
        loop {
            match command.status() {
                Ok(status) => println!("init: {path}: {status}"),
                Err(error) => println!("init: {path}: {error}"),
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
}
