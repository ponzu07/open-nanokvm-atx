//! 128x64のOLED(SSD1312)。

#![allow(unsafe_code)]

use std::{
    fs::File,
    io::{self, Write},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use gpiocdev::{Request, find_named_line, line::Value};
use rustix::ioctl::{IntegerSetter, ioctl};

pub const DEVICE: &str = "/dev/i2c-7";
pub const RESET: &str = "oled-reset";
const ADDRESS: usize = 0x3c;
/// 話す相手を決めるioctl(linux/i2c-dev.h)。
const I2C_SLAVE: rustix::ioctl::Opcode = 0x0703;

/// 1通の先頭に付ける、続きが命令か画面の中身かの区別。
const COMMAND: u8 = 0x00;
const DATA: u8 = 0x40;

const OFF: u8 = 0xae;
const ON: u8 = 0xaf;

/// U8g2(Copyright (c) 2016, olikraus@gmail.com、BSD-2-Clause)のSSD1312用の値。
/// 純正も、このパネルに同じ値を送る。番地の進め方だけは、データシートに合わせて0x02にする。
#[rustfmt::skip]
const SETUP: [u8; 26] = [
    COMMAND, OFF,
    0xd5, 0x80, // クロック
    0xa8, 0x3f, // 64行
    0xd3, 0x00, 0x40, // ずらさない
    0x8d, 0x14, // 昇圧
    0x20, 0x02, // 1段ずつ書く
    0xa1, 0xc0, // 左右と上下の走査の向き
    0xda, 0x12, // 端子の並び
    0x81, 0xcf, // 明るさ
    0xd9, 0xf1, 0xdb, 0x40, // 点灯の前の充電と、消灯の電圧
    0x2e, // 流し表示を止める
    0xa4, 0xa6, // 書いた中身を、反転せずに出す
];

/// リセットの長さと、終わってから待つ長さ。データシートでは3マイクロ秒で足りるが、
/// U8g2は、もっと待たないと動かないパネルがあるとして、この長さにしている。
const SETTLE: Duration = Duration::from_millis(100);

/// 静電気などで乱れた中身が残らないように、変わっていなくても書き直す間隔。
const RESTORE: Duration = Duration::from_secs(10);

/// 画面の中身。縦8点を1バイト(最下位が上)で表し、128バイトで1段になる。
pub type Pages = [[u8; 128]; 8];

#[derive(Default)]
pub struct Display {
    /// 手放すと線がどうなるか決まっていないので、持ち続ける。
    reset: Option<Request>,
    panel: Option<Panel<File>>,
    dark: bool,
}

impl Display {
    /// `None`なら消す。点けるときと、失敗した次のときは、リセットからやり直す。
    pub fn show(&mut self, pages: Option<Pages>) -> Result<()> {
        let panel = self.panel.take();
        let Some(pages) = pages else {
            if !self.dark {
                off().context(DEVICE)?;
            }
            self.dark = true;
            return Ok(());
        };
        self.dark = false;
        let mut panel = match panel {
            Some(panel) => panel,
            None => {
                self.reset()?;
                Panel::start(bus().context(DEVICE)?).context(DEVICE)?
            }
        };
        panel.show(&pages).context(DEVICE)?;
        self.panel = Some(panel);
        Ok(())
    }

    fn reset(&mut self) -> Result<()> {
        let line = match &self.reset {
            Some(line) => line,
            None => self.reset.insert(request().context(RESET)?),
        };
        for value in [Value::Active, Value::Inactive] {
            line.set_lone_value(value).context(RESET)?;
            sleep(SETTLE);
        }
        Ok(())
    }
}

fn request() -> Result<Request> {
    let line = find_named_line(RESET).context("GPIOの線がない")?;
    let request = Request::builder()
        .with_consumer("nanokvm-ui")
        .with_found_line(&line)
        .as_active_low()
        .as_output(Value::Inactive)
        .request()?;
    Ok(request)
}

pub fn off() -> io::Result<()> {
    bus()?.write_all(&[COMMAND, OFF])
}

fn bus() -> io::Result<File> {
    let bus = File::options().write(true).open(DEVICE)?;
    // SAFETY: 番地を整数で渡すだけで、カーネルはメモリーに触れない
    unsafe { ioctl(&bus, IntegerSetter::<I2C_SLAVE>::new_usize(ADDRESS))? };
    Ok(bus)
}

/// 設定を終えたパネル。`bus`への1回の書き込みが、I2Cの1通になる。
struct Panel<W> {
    bus: W,
    shown: Option<Pages>,
    restored: Instant,
}

impl<W: Write> Panel<W> {
    fn start(mut bus: W) -> io::Result<Self> {
        bus.write_all(&SETUP)?;
        Ok(Self {
            bus,
            shown: None,
            restored: Instant::now(),
        })
    }

    /// 変わった段だけを書く。
    fn show(&mut self, pages: &Pages) -> io::Result<()> {
        let restore = self.restored.elapsed() >= RESTORE;
        for (number, page) in (0..).zip(pages) {
            let same = |shown: Pages| shown[usize::from(number)] == *page;
            if restore || !self.shown.is_some_and(same) {
                self.write(number, page)?;
            }
        }
        // リセットの直後の中身は決まっていないので、書き終えてから点ける
        if self.shown.is_none() {
            self.bus.write_all(&[COMMAND, ON])?;
        }
        self.shown = Some(*pages);
        if restore {
            self.restored = Instant::now();
        }
        Ok(())
    }

    /// 純正のプログラムと同じ分け方で書く。
    fn write(&mut self, number: u8, page: &[u8; 128]) -> io::Result<()> {
        self.bus.write_all(&[COMMAND, 0x40])?;
        self.bus.write_all(&[COMMAND, 0x10, 0x00, 0xb0 | number])?;
        for part in page.chunks(24) {
            self.bus.write_all(&[&[DATA], part].concat())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use embedded_graphics::{pixelcolor::BinaryColor, prelude::Point};

    use super::*;
    use crate::page::{
        self, Frame, pages,
        tests::{compare, connected, stream},
    };

    /// バスに流れたものを、パネルと同じように解釈する。知らない命令や値では止まる。
    struct Simulated {
        ram: Pages,
        page: usize,
        column: usize,
        on: bool,
        columns_reversed: bool,
        rows_reversed: bool,
        messages: Vec<Vec<u8>>,
        /// あと何通で、答えなくなるか。
        left: usize,
    }

    impl Write for Simulated {
        fn write(&mut self, message: &[u8]) -> io::Result<usize> {
            self.left = self.left.checked_sub(1).ok_or(io::ErrorKind::TimedOut)?;
            self.messages.push(message.to_vec());
            let (kind, mut bytes) = message.split_first().unwrap();
            match *kind {
                COMMAND => {
                    while let Some((command, rest)) = bytes.split_first() {
                        bytes = &rest[self.command(*command, rest.first().copied())..];
                    }
                }
                DATA => {
                    for byte in bytes {
                        self.ram[self.page][self.column] = *byte;
                        self.column = (self.column + 1) % 128;
                    }
                }
                _ => panic!("{kind:02x}で始まる"),
            }
            Ok(message.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Simulated {
        /// 電源を入れた直後。中身は決まっていない。
        fn new() -> Self {
            Self {
                ram: [[0x5a; 128]; 8],
                page: 3,
                column: 77,
                on: false,
                columns_reversed: false,
                rows_reversed: false,
                messages: Vec::new(),
                left: usize::MAX,
            }
        }

        /// 命令に続く値の数を返す。
        fn command(&mut self, command: u8, value: Option<u8>) -> usize {
            match (command, value) {
                (0x00..=0x0f, _) => self.column = self.column & 0x70 | usize::from(command),
                (0x10..=0x17, _) => {
                    self.column = self.column & 0x0f | usize::from(command & 7) << 4;
                }
                (0x2e | 0x40 | 0xa4 | 0xa6, _) => {}
                (0xa0 | 0xa1, _) => self.columns_reversed = command == 0xa1,
                (0xae | 0xaf, _) => self.on = command == 0xaf,
                (0xb0..=0xb7, _) => self.page = usize::from(command & 7),
                (0xc0 | 0xc8, _) => self.rows_reversed = command == 0xc8,
                (0x20, Some(0x02))
                | (0x81, Some(1..))
                | (0x8d, Some(0x14))
                | (0xa8, Some(63))
                | (0xd3, Some(0))
                | (0xd5 | 0xd9 | 0xda | 0xdb, Some(_)) => return 1,
                _ => panic!("知らない命令: {command:02x} {value:02x?}"),
            }
            0
        }

        /// 本体に付いたパネルを、人が見たときの絵。
        fn seen(&self) -> Frame {
            assert!(self.on);
            let mut frame = Frame::new();
            for (y, x) in (0..64).flat_map(|y| (0..128).map(move |x| (y, x))) {
                let column = if self.columns_reversed { 127 - x } else { x };
                let row = if self.rows_reversed { 63 - y } else { y };
                let lit = self.ram[row / 8][column] >> (row % 8) & 1 == 1;
                let at = Point::new(x as i32, 63 - y as i32);
                frame.set_pixel(at, BinaryColor::from(lit));
            }
            frame
        }
    }

    fn frame(fps: u64) -> Frame {
        let stream = page::tests::stream();
        page::status(
            &connected(),
            Some(&crate::stream::Stream { fps, ..stream }),
            0,
        )
    }

    #[test]
    fn the_picture_arrives_upright() {
        let mut panel = Panel::start(Simulated::new()).unwrap();
        assert!(!panel.bus.on);
        panel.show(&pages(&frame(stream().fps), true)).unwrap();
        compare("connected", &panel.bus.seen());
    }

    #[test]
    fn a_full_picture_is_sent_like_the_stock_program_does() {
        let mut panel = Panel::start(Simulated::new()).unwrap();
        panel.bus.messages.clear();
        panel.show(&pages(&frame(60), true)).unwrap();
        let mut messages = panel.bus.messages.iter();
        for number in 0..8 {
            assert_eq!(messages.next().unwrap(), &[0x00, 0x40]);
            assert_eq!(messages.next().unwrap(), &[0x00, 0x10, 0x00, 0xb0 + number]);
            for length in [25, 25, 25, 25, 25, 9] {
                let data = messages.next().unwrap();
                assert_eq!((data[0], data.len()), (0x40, length));
            }
        }
        assert_eq!(messages.next().unwrap(), &[0x00, 0xaf]);
        assert_eq!(messages.next(), None);
    }

    #[test]
    fn only_changed_pages_are_sent() {
        let mut panel = Panel::start(Simulated::new()).unwrap();
        panel.show(&pages(&frame(60), true)).unwrap();
        panel.bus.messages.clear();
        panel.show(&pages(&frame(60), true)).unwrap();
        assert!(panel.bus.messages.is_empty());
        panel.show(&pages(&frame(30), true)).unwrap();
        // STREAMの行は、上下を逆にした2段目にある
        let written: Vec<_> = panel.bus.messages.iter().filter(|m| m.len() == 4).collect();
        assert_eq!(written, [&[0x00, 0x10, 0x00, 0xb1]]);
        assert_eq!(page::print(&panel.bus.seen()), page::print(&frame(30)));
    }

    #[test]
    fn a_damaged_picture_is_restored() {
        let mut panel = Panel::start(Simulated::new()).unwrap();
        panel.show(&pages(&frame(60), true)).unwrap();
        panel.bus.ram = [[0xff; 128]; 8];
        panel.restored -= RESTORE;
        panel.show(&pages(&frame(60), true)).unwrap();
        compare("connected", &panel.bus.seen());
    }

    #[test]
    fn starting_over_repairs_every_interruption() {
        for left in 1..=66 {
            let mut bus = Simulated::new();
            bus.left = left;
            let mut panel = Panel::start(bus).unwrap();
            let result = panel.show(&pages(&frame(60), true));
            assert_eq!(result.is_ok(), left == 66, "{left}");

            panel.bus.left = usize::MAX;
            let mut panel = Panel::start(panel.bus).unwrap();
            panel.show(&pages(&frame(60), true)).unwrap();
            compare("connected", &panel.bus.seen());
        }
    }
}
