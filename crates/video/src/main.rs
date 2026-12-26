//! HDMIの映像を取り込み、頼まれた形に圧縮して渡す。
//!
//! 公式のサーバーとPiKVMが、同じものを使う。回路は、渡した番地のメモリーをそのまま読み書きするので、
//! 使うのはこのプログラムだけにする。
//! 全部を1つのループで動かし、頼む相手がいない間は回路も止めておく。

mod capture;
mod client;
mod signal;
mod snapshot;
mod source;

use std::{
    env, io,
    os::{
        fd::FromRawFd,
        unix::net::{UnixDatagram, UnixListener, UnixStream},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use client::{Client, Trouble};
use common::video::Status;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use signal::Signal;
use source::Source;

/// 誰も頼まなくなってから、回路を止めるまでの時間。ページを開き直す間は続ける。
const LINGER: Duration = Duration::from_secs(3);
/// 映像の状態を調べる間隔。
const CHECK: Duration = Duration::from_millis(250);
/// これより多い接続は、すぐに切る。開けるファイルがなくなるまで受けると、全員の映像が止まる。
const CLIENTS: usize = 32;

fn main() -> Result<()> {
    let listeners = listeners()?;
    let [streams, snapshots] = &listeners;
    let systemd = env::var_os("NOTIFY_SOCKET").zip(UnixDatagram::unbound().ok());
    let mut clients: Vec<Client> = Vec::new();
    let mut signal = Signal::default();
    let mut source = Err(Trouble::NoSignal);
    let mut status = Status::default();
    let mut shown = String::new();
    let mut used = Instant::now();
    let mut check = used;
    let mut reported = used;
    loop {
        wait(&listeners, &clients, source.as_ref().ok())?;
        // これが途絶えると、止まったとみなしてsystemdが起動し直す
        if let Some((path, socket)) = &systemd
            && reported.elapsed() >= Duration::from_secs(1)
        {
            socket.send_to(b"WATCHDOG=1", path)?;
            reported = Instant::now();
        }
        accept(streams, Client::stream, &mut clients)?;
        accept(snapshots, Client::snapshot, &mut clients)?;
        status = summarize(&clients, status);
        clients.retain_mut(|client| client.update(status).is_ok());

        let wanted = clients.iter().any(Client::is_waiting);
        if wanted {
            used = Instant::now();
        }
        signal.rest(wanted, used.elapsed())?;
        if !wanted && (source.is_err() || used.elapsed() > LINGER) {
            source = Err(Trouble::NoSignal);
            check = Instant::now();
            continue;
        }

        if Instant::now() >= check {
            source = follow(source, &mut signal);
            check = Instant::now() + CHECK;
        }
        if let Ok(open) = &mut source
            && let Err(error) = open.serve(&mut clients)
        {
            let kind = error.downcast_ref().map(io::Error::kind);
            if kind == Some(io::ErrorKind::TimedOut) {
                // 装置を閉じると、ドライバーが回路をリセットする。systemdが起動し直す
                return Err(error).context("回路が応答しない");
            }
            source = Err(error.into());
            check = Instant::now() + CHECK;
        }
        if let Err(trouble) = &source {
            for client in &mut clients {
                client.refuse(Some(trouble));
            }
        }

        let state = match &source {
            Ok(open) => open.state(),
            Err(trouble) => Some(trouble.to_string()),
        };
        if let Some(text) = state
            && text != shown
        {
            println!("{text}");
            shown = text;
        }
    }
}

/// systemdが開いたソケット。nanokvm-video.socketに書いた順に並ぶ。
#[allow(unsafe_code)]
fn listeners() -> Result<[UnixListener; 2]> {
    ensure!(
        env::var("LISTEN_FDS").as_deref() == Ok("2"),
        "nanokvm-video.socketから起動する"
    );
    // SAFETY: systemdがこのプログラムのために開いたもので、ほかに持ち主はいない
    let sockets = [3, 4].map(|fd| unsafe { UnixListener::from_raw_fd(fd) });
    for socket in &sockets {
        socket.set_nonblocking(true)?;
    }
    Ok(sockets)
}

/// フレーム、指示、接続のどれかが届くまで待つ。
fn wait(listeners: &[UnixListener], clients: &[Client], source: Option<&Source>) -> Result<()> {
    let mut fds: Vec<PollFd> = Vec::new();
    fds.extend(
        listeners
            .iter()
            .map(|listener| PollFd::new(listener, PollFlags::IN)),
    );
    fds.extend(
        clients
            .iter()
            .map(|client| PollFd::new(client, client.events())),
    );
    fds.extend(source.map(|source| PollFd::new(source, PollFlags::IN)));
    // 待たせている相手がいれば、諦める時刻も見る
    let busy = source.is_some() || clients.iter().any(Client::is_waiting);
    let (tv_sec, tv_nsec) = if busy { (0, 50_000_000) } else { (1, 0) };
    poll(&mut fds, Some(&Timespec { tv_sec, tv_nsec }))?;
    Ok(())
}

fn accept(
    listener: &UnixListener,
    client: fn(UnixStream) -> io::Result<Client>,
    clients: &mut Vec<Client>,
) -> io::Result<()> {
    loop {
        match listener.accept() {
            Ok(_) if clients.len() == CLIENTS => {}
            Ok((socket, _)) => {
                clients.push(client(socket)?);
                if clients.len() == CLIENTS {
                    println!("接続が{CLIENTS}本ある。これより多くは受けない");
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

/// いちばん多く受け取っている相手の様子。見ている人がいなくなっても、最後の設定は残す。
fn summarize(clients: &[Client], last: Status) -> Status {
    let viewers: Vec<Status> = clients.iter().filter_map(Client::status).collect();
    let best = viewers.iter().max_by_key(|status| status.fps).copied();
    Status {
        viewers: viewers.len().min(255) as u8,
        ..best.unwrap_or(Status { fps: 0, ..last })
    }
}

/// 届いている映像に合わせて、取り込みを開き直す。
fn follow(mut source: Result<Source, Trouble>, signal: &mut Signal) -> Result<Source, Trouble> {
    let mode = signal.read()?;
    if let Ok(open) = &mut source
        && open.mode.is_same(mode)
        && open.is_alive()?
    {
        return source;
    }
    // 先に閉じて、メモリーを空ける
    drop(source);
    Ok(Source::open(mode)?)
}
