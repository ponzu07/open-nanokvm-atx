//! カーネルのログと同じ場所に、同じ形で続けて書く。次に起動したカーネルは、ここまでを前回のログとして残す。
//!
//! 形式はLinuxのfs/pstore/ram_core.cにある。

use crate::{read, write};

/// デバイスツリーで、ログのために空けてある64KiB。電源を切るまで残る。
const LOG: u32 = 0x480d_8000;
const SIGNATURE: u32 = 0x4347_4244;
const END: u32 = LOG + 4;
const SIZE: u32 = LOG + 8;
const DATA: u32 = LOG + 12;
const CAPACITY: u32 = 64 * 1024 - 12;

pub fn text(text: &str) {
    text.bytes().for_each(byte);
}

/// 空白に続けて、16進で書く。
pub fn number(value: u32) {
    byte(b' ');
    for shift in (0..32).step_by(4).rev() {
        byte(b"0123456789abcdef"[(value >> shift & 15) as usize]);
    }
}

#[inline(never)] // 文字ごとに展開されると、プログラムが2倍になる
fn byte(value: u8) {
    let (mut end, mut size) = (read(END), read(SIZE));
    if read(LOG) != SIGNATURE || size > CAPACITY || end > size || end == CAPACITY {
        (end, size) = (0, 0);
    }
    // SAFETY: ログのために空けてあるメモリーの中に書く
    unsafe { ((DATA + end) as usize as *mut u8).write_volatile(value) }
    write(END, (end + 1) % CAPACITY); // いっぱいになると、古いものから上書きする
    write(SIZE, CAPACITY.min(size + 1));
    write(LOG, SIGNATURE);
}
