//! 本体の小さな画面とUSRボタン。公式のサーバーとPCのアプリに、画面のプログラムとして答える。
//!
//! 画面の並び、ボタンの押し方、PCのアプリとのやりとりはdocs/display.mdにある。

mod button;
mod deadline;
mod host;
mod http;
mod page;
mod panel;
mod settings;
mod status;
mod stream;

use std::{
    env,
    fs::{self, File},
    net::{TcpListener, UdpSocket},
    os::unix::fs::{MetadataExt, chown},
    path::Path,
    process,
    sync::{
        atomic::Ordering,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use button::{Button, Light};
use gpiocdev::find_named_line;
use panel::Display;
use settings::{Oled, Settings};
use status::Status;

/// サービスのユーザーが持つ場所。ここに`reset`を作ると、systemdが工場出荷時の設定に戻す。
const RUNTIME: &str = "/run/nanokvm-ui";

/// アドレスが複数あるときに、次へ移る間隔(秒)。
const TURN: u64 = 5;

enum Event {
    Button { pressed: bool, at: Instant },
    Settings(Oled),
}

fn main() -> Result<()> {
    match env::args().nth(1).as_deref() {
        None => run(),
        Some("grant") => grant(),
        Some("off") => panel::off().context(panel::DEVICE),
        Some("text") => {
            let frame = page::status(&Status::read(), stream::read().as_ref(), 0);
            print!("{}", page::print(&frame));
            Ok(())
        }
        Some(_) => bail!("使い方: nanokvm-ui [grant | off | text]"),
    }
}

fn run() -> Result<()> {
    let server = TcpListener::bind(http::ADDRESS).context("TCP 65501")?;
    let application = UdpSocket::bind(host::ADDRESS).context("UDP 65502")?;
    let settings = Settings::load(Path::new(settings::FILE));
    let mut oled = settings.oled();

    let (sender, events) = mpsc::channel();
    let buttons = sender.clone();
    thread::spawn(move || {
        http::serve(&server, settings, &sender);
        // systemdが動かし直すと、新しい方のファイルが見える
        eprintln!("{}: 別のファイルに替わったので、動き直す", settings::FILE);
        process::exit(1);
    });
    thread::spawn(move || {
        if let Err(error) = button::watch(&buttons) {
            eprintln!("{}: {error:#}", button::LINE);
        }
    });
    thread::spawn(move || {
        let watched = || stream::read().is_some_and(|stream| stream.watched);
        if let Err(error) = host::serve(&application, watched) {
            eprintln!("UDP 65502: {error}");
        }
    });

    let reset = Path::new(RUNTIME).join("reset");
    let mut display = Display::default();
    let mut failure = None;
    let mut button = Button::default();
    // 画面を点けた時刻。消えている間はNone
    let mut lit = Some(Instant::now());
    let mut wait = Duration::ZERO;
    loop {
        match events.recv_timeout(wait) {
            Ok(event) => {
                match event {
                    Event::Button { pressed, at } => match button.change(pressed, at) {
                        Some(Light::Toggle) if lit.is_some() => lit = None,
                        Some(_) => lit = Some(at),
                        None => {}
                    },
                    Event::Settings(new) => {
                        oled = new;
                        lit = Some(Instant::now());
                    }
                }
                // 描くのに手間取っても順番が狂わないように、溜まったものを先に片付ける
                wait = Duration::ZERO;
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(error) => bail!(error),
        }

        let now = Instant::now();
        if button.tick(now) {
            println!("{}: 工場出荷時の設定に戻す", button::LINE);
            if let Err(error) = File::create(&reset) {
                eprintln!("{}: {error}", reset.display());
            }
        }
        // 戻せなければ、nanokvm-reset.serviceが消す
        if button == Button::Resetting && !reset.exists() {
            button = Button::Failed(now);
        }
        lit = lit.filter(|&since| oled.sleep.is_zero() || now - since < oled.sleep);
        let status = || {
            let turn = (now - lit?).as_secs() / TURN;
            let stream = stream::read();
            Some(page::status(
                &Status::read(),
                stream.as_ref(),
                turn as usize,
            ))
        };
        let frame = button.page(now).or_else(status);
        http::DARK.store(frame.is_none(), Ordering::Relaxed);

        let result = display.show(frame.map(|frame| page::pages(&frame, oled.turned)));
        let error = result.err().map(|error| format!("{error:#}"));
        wait = if button != Button::Idle {
            Duration::from_millis(100)
        } else if lit.is_some() || error.is_some() {
            Duration::from_secs(1)
        } else {
            Duration::MAX
        };
        if error != failure
            && let Some(error) = &error
        {
            eprintln!("oled: {error}");
        }
        failure = error;
    }
}

/// rootで動かす。使う装置と設定のファイルだけを、サービスのユーザーに渡す。
fn grant() -> Result<()> {
    let user = fs::metadata(RUNTIME).context(RUNTIME)?.uid();
    // ユニットの中では/etc/kvmを隠しているので、systemdから見える場所に作る
    let settings = Path::new("/proc/1/root").join(settings::FILE.trim_start_matches('/'));
    if let Err(error) = File::options().append(true).create(true).open(&settings) {
        eprintln!("{}: {error}", settings.display());
    }
    let chips = [button::LINE, panel::RESET].map(|name| Some(find_named_line(name)?.chip));
    let files = [Some(settings), Some(panel::DEVICE.into())];
    for file in files.into_iter().chain(chips).flatten() {
        if let Err(error) = chown(&file, Some(user), None) {
            eprintln!("{}: {error}", file.display());
        }
    }
    Ok(())
}
