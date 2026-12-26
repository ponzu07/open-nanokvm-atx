//! 公式のサーバーが使うlibkvm。映像は映像プログラムから受け取り、音声はここで取り込んで圧縮する。
//!
//! 関数の約束は、公式のserver/include/kvm_vision.hと、それを呼ぶserver/service/stream/による。
//! サーバーが使わない関数は作らない。使うようになれば、リンクに失敗して分かる。

#![allow(unsafe_code)]

mod capture;
mod opus;
mod sound;
mod video;

use std::{
    ffi::c_int,
    io::{self, Write},
    ptr,
    sync::{Mutex, MutexGuard, PoisonError},
};

use common::video::{VIDEO, codec, command};
use sound::Sound;
use video::Video;

// 映像と音声は、別のスレッドから同時に呼ばれる
static PICTURE: Mutex<Video> = Mutex::new(Video::new(VIDEO));
static SOUND: Mutex<Sound> = Mutex::new(Sound::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// サーバーの記録に最後に残した問題。続けて起きている間は、1度だけ残す。
struct Trouble(String);

impl Trouble {
    const NONE: Self = Self(String::new());

    fn report(&mut self, text: String) {
        if text != self.0 {
            // eprintln!は、書けないとサーバーごと終わらせてしまう
            let _ = writeln!(io::stderr(), "libkvm: {text}");
            self.0 = text;
        }
    }
}

/// サーバーに渡す。空なら、ないことを表す。
///
/// # Safety
/// `data`と`size`は、書き込める場所でなければならない。
unsafe fn give(bytes: &[u8], data: *mut *const u8, size: *mut u32) {
    let start = if bytes.is_empty() {
        ptr::null()
    } else {
        bytes.as_ptr()
    };
    // SAFETY: 呼び出し元が保証する
    unsafe {
        data.write(start);
        size.write(bytes.len() as u32);
    }
}

/// 設定できる値なら覚える。映像プログラムは、間違った値を送る相手を切断する。
fn set(name: u8, value: u16, valid: bool) -> c_int {
    if !valid {
        return -1;
    }
    lock(&PICTURE).set(name, value);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_init(_debug: u8) {}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_deinit() {
    lock(&PICTURE).close();
}

/// 次のフレームを待って渡す。大きさは、入力のままになる。
///
/// # Safety
/// `data`と`size`は、書き込める場所でなければならない。
/// 受け取ったフレームは、次のフレームを受け取るまで読める。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kvmv_read_img(
    _width: u16,
    _height: u16,
    kind: u8,
    quality: u16,
    data: *mut *const u8,
    size: *mut u32,
) -> c_int {
    // キーフレームとほかのフレームの、返す番号
    let (codec, setting, [key, delta]) = match kind {
        0 => (codec::JPEG, command::QUALITY, [0, 0]),
        1..=4 => (codec::H264, command::BITRATE, [3, 4]),
        _ => (codec::H265, command::BITRATE, [7, 8]),
    };
    let mut video = lock(&PICTURE);
    if quality > 0 {
        video.set(setting, quality);
    }
    let (result, frame) = match video.read(codec) {
        Ok((true, frame)) => (key, frame),
        Ok((false, frame)) => (delta, frame),
        Err(error) => (error, &[][..]),
    };
    // SAFETY: 呼び出し元が保証する
    unsafe { give(frame, data, size) };
    result
}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_close_video_stream() {
    lock(&PICTURE).close();
}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_request_idr() -> c_int {
    lock(&PICTURE).request_key();
    0
}

/// 0ならCBR、1ならVBR。
#[unsafe(no_mangle)]
pub extern "C" fn kvmv_set_rate_control(mode: u8) -> c_int {
    set(command::RATE_CONTROL, mode.into(), mode <= 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_set_bitrate(kilobits: u16) -> c_int {
    let valid = (100..=20_000).contains(&kilobits);
    set(command::BITRATE, kilobits, valid)
}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_set_mjpeg_quality(quality: u16) -> c_int {
    set(command::QUALITY, quality, (1..=100).contains(&quality))
}

/// 1秒あたりの枚数の上限。0なら入力のまま。
#[unsafe(no_mangle)]
pub extern "C" fn kvmv_set_fps(fps: u8) -> c_int {
    set(command::FPS, fps.into(), true)
}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_get_fps() -> c_int {
    lock(&PICTURE).setting(command::FPS).into()
}

#[unsafe(no_mangle)]
pub extern "C" fn kvmv_set_gop(frames: u8) -> c_int {
    set(command::GOP, frames.into(), true)
}

/// 取り込みチップの電源は、ドライバーと映像プログラムが扱うので、ここでは変えられない。
#[unsafe(no_mangle)]
pub extern "C" fn kvmv_hdmi_control(_enable: u8) -> c_int {
    -1
}

/// 20ms分の音声が溜まっていれば、1つのOpusのパケットにして渡す。待たない。
/// 一度鳴ってから途切れている間は、無音のパケットを渡す。
///
/// # Safety
/// `data`と`size`は、書き込める場所でなければならない。
/// 受け取ったパケットは、次に呼ぶまで読める。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kvmv_read_audio(data: *mut *const u8, size: *mut u32) -> c_int {
    let mut sound = lock(&SOUND);
    let (result, packet) = sound.read().map_or((-1, &[][..]), |packet| (0, packet));
    // SAFETY: 呼び出し元が保証する
    unsafe { give(packet, data, size) };
    result
}
