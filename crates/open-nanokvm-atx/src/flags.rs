//! 起動に使う側を決めるレジスター。決まりはdocs/boot.mdにある。

use std::{thread, time::Duration};

use anyhow::{Context, Result, ensure};
use gpiocdev::{Request, find_named_line, line::Value};
use layout::{A_OK, B_OK, SLOT_A, SLOT_B, TRIAL};

use crate::machine::Machine;

pub trait Flags {
    fn read(&self) -> Result<u32>;
    /// `clear`のビットを落としてから、`set`のビットを立てる。
    fn change(&self, clear: u32, set: u32) -> Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

/// 次に起動するもの。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Next {
    pub slot: Slot,
    /// ふだん起動するものではないほうのリリースを、一度だけ起動する。
    pub trial: bool,
}

impl Machine {
    /// いま動いている側。
    pub fn slot(&self) -> Result<Slot> {
        let is_b = self.flags.read()? & SLOT_B != 0;
        Ok(if is_b { Slot::B } else { Slot::A })
    }

    /// 次に起動するものを決める。電源を切ると消え、A側に戻る。
    pub fn set_next(&self, next: Next) -> Result<()> {
        let (here, there) = match next.slot {
            Slot::A => (SLOT_A | A_OK, SLOT_B | B_OK),
            Slot::B => (SLOT_B | B_OK, SLOT_A | A_OK),
        };
        let trial = if next.trial { TRIAL } else { 0 };
        self.flags.change(there | TRIAL, here | trial)?;
        let flags = self.flags.read()? & (here | there | TRIAL);
        ensure!(
            flags == here | trial,
            "起動する側を変えられない: {flags:#x}"
        );
        Ok(())
    }
}

/// このリポジトリのカーネルでは、レジスターのビットがGPIOの線として見える。
pub struct Lines;

const LINES: [(u32, &str); 5] = [
    (SLOT_A, "boot-a"),
    (SLOT_B, "boot-b"),
    (A_OK, "boot-a-ok"),
    (B_OK, "boot-b-ok"),
    (TRIAL, "trial"),
];

impl Flags for Lines {
    fn read(&self) -> Result<u32> {
        let mut flags = 0;
        for (bit, name) in LINES {
            if request(name, None)?.lone_value()? == Value::Active {
                flags |= bit;
            }
        }
        Ok(flags)
    }

    fn change(&self, clear: u32, set: u32) -> Result<()> {
        for (bits, value) in [(clear, Value::Inactive), (set, Value::Active)] {
            for (_, name) in LINES.iter().filter(|(bit, _)| bits & bit != 0) {
                request(name, Some(value))?;
            }
        }
        Ok(())
    }
}

/// 線を1本、入力か、`output`の出力にする。使い終わっても、出力した値は残る。
fn request(name: &str, output: Option<Value>) -> Result<Request> {
    let line = find_named_line(name).with_context(|| format!("GPIOの{name}がない"))?;
    let mut builder = Request::builder();
    builder.with_found_line(&line);
    match output {
        None => builder.as_input(),
        Some(value) => builder.as_output(value),
    };
    // 1本の線は、同時に1つのプログラムしか使えない。ほかのコマンドなら、すぐに使い終わる
    for _ in 0..50 {
        if let Ok(request) = builder.request() {
            return Ok(request);
        }
        thread::sleep(Duration::from_millis(10));
    }
    builder.request().with_context(|| format!("GPIOの{name}"))
}
