//! crates/kvmの、音声の取り込みの代わり。左に1000Hz、右に500Hzの音を、時計に合わせて届ける。
//! soundというファイルに、サンプリング周波数を書く。0なら送り手が音声を止めたことになり、なければカードがない。

use std::{f64::consts::TAU, fs, io, time::Instant};

pub struct Capture {
    read: Instant,
    /// 届いたフレームの数。端数は、次に届く分に回る。
    sent: f64,
    given: u64,
}

impl Capture {
    pub fn open() -> io::Result<Self> {
        rate()?;
        println!("sound: open");
        Ok(Self {
            read: Instant::now(),
            sent: 0.0,
            given: 0,
        })
    }

    pub fn read(&mut self) -> io::Result<Option<Vec<[i16; 2]>>> {
        let time = self.read.elapsed().as_secs_f64();
        self.read = Instant::now();
        // 本物のバッファーは8192フレーム
        if time > 0.17 {
            println!("sound: overrun");
            return Ok(None);
        }
        self.sent += time * rate()?;
        let numbers = self.given..self.sent as u64;
        self.given = numbers.end;
        Ok(Some(numbers.map(frame).collect()))
    }
}

fn rate() -> io::Result<f64> {
    let text = fs::read_to_string("/run/kvm/sound")?;
    Ok(text.trim().parse().unwrap_or(0.0))
}

fn frame(number: u64) -> [i16; 2] {
    [1000.0, 500.0].map(|tone| {
        let phase = TAU * tone * (number % 48_000) as f64 / 48_000.0;
        (8000.0 * phase.sin()) as i16
    })
}
