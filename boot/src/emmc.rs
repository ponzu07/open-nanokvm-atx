//! eMMCの読み取り。レジスターはSDHCIの規格のもの。

use crate::{fail, read, write};

const BASE: u32 = 0x01b4_0200;
const DMA_ADDRESS: u32 = BASE;
const BLOCKS: u32 = BASE + 0x04;
const ARGUMENT: u32 = BASE + 0x08;
/// 上位の16bitがコマンド、下位がその転送の設定。分けて書くと、設定が効かない。
const COMMAND: u32 = BASE + 0x0c;
const STATE: u32 = BASE + 0x24;
const STATUS: u32 = BASE + 0x30;

const READ_MULTIPLE: u32 = 0x123a_0033;
const STOP: u32 = 0x0c1b_0000;

const COMMAND_DONE: u32 = 1 << 0;
const TRANSFER_DONE: u32 = 1 << 1;
const DMA_PAUSED: u32 = 1 << 3;
const ERROR: u32 = 1 << 15;

/// DMAは、アドレスがこの倍数に来るたびに止まり、続きのアドレスを待つ。
const DMA_BOUNDARY: u32 = 512 * 1024;

pub fn read_blocks(block: u32, count: u32, mut to: u32) {
    while read(STATE) & 0b11 != 0 {}
    write(DMA_ADDRESS, to);
    write(BLOCKS, count << 16 | 7 << 12 | 512);
    command(READ_MULTIPLE, block);
    while wait_for(TRANSFER_DONE | DMA_PAUSED) & TRANSFER_DONE == 0 {
        write(STATUS, DMA_PAUSED);
        to = to / DMA_BOUNDARY * DMA_BOUNDARY + DMA_BOUNDARY;
        write(DMA_ADDRESS, to);
    }
    command(STOP, 0);
}

fn command(command: u32, argument: u32) {
    write(STATUS, !0);
    write(ARGUMENT, argument);
    write(COMMAND, command);
    wait_for(COMMAND_DONE);
}

fn wait_for(events: u32) -> u32 {
    loop {
        let status = read(STATUS);
        if status & ERROR != 0 {
            fail("eMMCを読めない");
        }
        if status & events != 0 {
            return status;
        }
    }
}
