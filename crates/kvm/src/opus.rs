//! libopusでの圧縮。番号はopus_defines.hに従う。

use std::{
    ffi::{c_int, c_void},
    io,
    ptr::{self, NonNull},
};

const APPLICATION_AUDIO: c_int = 2049;
const SET_BITRATE: c_int = 4002;
const SET_COMPLEXITY: c_int = 4010;

/// 1つのパケットの、規格での大きさの上限。
const LARGEST: usize = 1276;

// 公式のサーバーがマイクの音のために-lopusを付けてリンクするので、ここでは指定しない
unsafe extern "C" {
    fn opus_encoder_create(
        rate: i32,
        channels: c_int,
        application: c_int,
        error: *mut c_int,
    ) -> *mut c_void;
    fn opus_encoder_ctl(encoder: *mut c_void, request: c_int, ...) -> c_int;
    fn opus_encode(
        encoder: *mut c_void,
        samples: *const i16,
        frames: c_int,
        packet: *mut u8,
        size: i32,
    ) -> i32;
}

/// 48kHz、2チャンネルのエンコーダー。サーバーが終わるまで使い続けるので、片付けない。
pub struct Encoder(NonNull<c_void>);

// SAFETY: 中身はこの値だけが指していて、使うスレッドが変わってもよい
unsafe impl Send for Encoder {}

impl Encoder {
    /// ビットレートと複雑さは、Sipeedが公開しているNanoKVM-Goのlibkvmと同じ。
    pub fn new() -> io::Result<Self> {
        // SAFETY: errorは省ける。失敗するとNULLが返る
        let encoder = unsafe { opus_encoder_create(48_000, 2, APPLICATION_AUDIO, ptr::null_mut()) };
        let encoder = NonNull::new(encoder).ok_or(io::ErrorKind::OutOfMemory)?;
        for (request, value) in [(SET_BITRATE, 128_000), (SET_COMPLEXITY, 4)] {
            // SAFETY: どちらの要求も、c_intを1つ取る
            check(unsafe { opus_encoder_ctl(encoder.as_ptr(), request, value as c_int) })?;
        }
        Ok(Self(encoder))
    }

    /// 1つのパケットに圧縮する。`frames`は、2.5、5、10、20、40、60msのどれかの長さ。
    pub fn encode(&mut self, frames: &[[i16; 2]], packet: &mut Vec<u8>) -> io::Result<()> {
        packet.resize(LARGEST, 0);
        // SAFETY: どちらの大きさも、渡す配列の長さに合っている
        let size = check(unsafe {
            opus_encode(
                self.0.as_ptr(),
                frames.as_flattened().as_ptr(),
                frames.len() as c_int,
                packet.as_mut_ptr(),
                LARGEST as i32,
            )
        })?;
        packet.truncate(size as usize);
        Ok(())
    }
}

fn check(result: c_int) -> io::Result<c_int> {
    if result < 0 {
        return Err(io::Error::other(format!("opus: {result}")));
    }
    Ok(result)
}
