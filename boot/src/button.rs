//! 本体のUSRボタン(GPIO3の2番)。純正のU-BootがSDカードからの起動で読むのと同じ手順で読む。

use crate::{delay, read, write};

const PAD: u32 = 0x0230_2024;
const GPIO: u32 = 0x0600_1000;
const DIRECTION: u32 = GPIO + 0x0c;
const INPUT: u32 = GPIO + 0x8c;

/// 押されているか。読めないときやつながっていないときは、押されていないとみなす。
pub fn pressed() -> bool {
    // 電源を入れたときから動いているはずだが、止まっている回路を読むと固まるので、
    // クロックを入れ、リセットを外す
    for (register, bits) in [
        (0x0487_00b0, 1 << 1),
        (0x0487_00b8, 1 << 7),
        (0x0487_00c0, 1 << 16),
        (0x0487_00dc, 0b11 << 16),
    ] {
        write(register, bits);
    }
    write(PAD, 0b11 << 6 | 3); // GPIOにして、プルアップする
    write(DIRECTION, read(DIRECTION) & !(1 << 1));
    is_held_for(50)
}

/// 離されるまで、10秒まで待つ。
pub fn wait_for_release() {
    is_held_for(10_000);
}

fn is_held_for(milliseconds: u32) -> bool {
    (0..milliseconds).all(|_| {
        delay(1000);
        read(INPUT) & 1 << 2 == 0
    })
}
