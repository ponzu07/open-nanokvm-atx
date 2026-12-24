//! ブラウザーが持つディスクイメージを、USBのドライブとしてPCに見せる。
//!
//! サーバーとつながったソケットを、そのままカーネルに渡す。カーネルは、PCが読む部分を
//! NBD(Network Block Device)の形式でサーバーに頼む。

#![allow(unsafe_code)]

use std::{
    fs::File,
    io::Read,
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    thread,
};

use anyhow::{Context, Result};
use rustix::{
    io::Errno,
    ioctl::{IntegerSetter, NoArg, Opcode, ioctl, opcode},
};

use crate::usb;

const DEVICE: &str = "/dev/nbd0";

// Linuxのinclude/uapi/linux/nbd.hにある番号
const SET_SOCK: Opcode = opcode::none(0xab, 0);
const SET_BLKSIZE: Opcode = opcode::none(0xab, 1);
const SET_SIZE: Opcode = opcode::none(0xab, 2);
const DO_IT: Opcode = opcode::none(0xab, 3);
const SET_TIMEOUT: Opcode = opcode::none(0xab, 9);
const SET_FLAGS: Opcode = opcode::none(0xab, 10);
const READ_ONLY: usize = 0b11;

pub fn run(listener: &UnixListener) {
    for server in listener.incoming() {
        if let Err(error) = server.context("接続").and_then(show) {
            println!("init: ドライブ: {error:#}");
        }
    }
}

/// サーバーが切断するまで見せ続ける。
fn show(mut server: UnixStream) -> Result<()> {
    // 種類(1ならCD-ROM、0ならディスク)と、大きさ(u64、リトルエンディアン)
    let mut image = [0; 9];
    server.read_exact(&mut image)?;
    let [kind, size @ ..] = image;

    let device = File::open(DEVICE).context(DEVICE)?;
    set::<SET_BLKSIZE>(&device, 512)?;
    set::<SET_SIZE>(&device, u64::from_le_bytes(size) as usize)?;
    set::<SET_FLAGS>(&device, READ_ONLY)?;
    set::<SET_TIMEOUT>(&device, 30)?;
    set::<SET_SOCK>(&device, server.as_raw_fd() as usize)?;
    // SAFETY: 引数を取らない。接続が切れるまで戻らない
    let transfer = thread::spawn(move || unsafe { ioctl(device, NoArg::<DO_IT>::new()) });

    let shown = usb::insert(DEVICE, kind == 1);
    if shown.is_err() {
        server.shutdown(Shutdown::Both)?;
    }
    let ended = transfer.join();
    usb::eject()?;
    shown?;
    ended.expect("パニックは再起動になる").context("転送")
}

fn set<const NUMBER: Opcode>(device: &File, value: usize) -> Result<(), Errno> {
    // SAFETY: どの番号も、値を1つ受け取るだけで、メモリーを読み書きしない
    unsafe { ioctl(device, IntegerSetter::<NUMBER>::new_usize(value)) }
}
