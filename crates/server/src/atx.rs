//! PCの電源ボタン、リセットボタン、ランプ。

use std::{io, time::Duration};

use anyhow::{Context, Result};
use gpiocdev::{Request, find_named_line, line::Value};
use tokio::{sync::Mutex, time::sleep};

pub struct Atx {
    power: Request,
    reset: Request,
    power_led: Request,
    disk_led: Request,
    turn: Mutex<()>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Power,
    /// 強制的に電源を切る。
    PowerLong,
    Reset,
}

impl Atx {
    /// 線はデバイスツリーに書いた名前で探す。
    pub fn open() -> Result<Self> {
        Ok(Self {
            power: request("atx-power", true)?,
            reset: request("atx-reset", true)?,
            power_led: request("atx-power-led", false)?,
            disk_led: request("atx-hdd-led", false)?,
            turn: Mutex::default(),
        })
    }

    pub async fn press(&self, button: Button) -> Result<()> {
        let _turn = self.turn.lock().await;
        let (line, time) = match button {
            Button::Power => (&self.power, Duration::from_millis(500)),
            Button::PowerLong => (&self.power, Duration::from_secs(6)),
            Button::Reset => (&self.reset, Duration::from_millis(500)),
        };
        line.set_lone_value(Value::Active)?;
        sleep(time).await;
        line.set_lone_value(Value::Inactive)?;
        // 続けて頼まれても、いったん離したことがPCに伝わるようにする
        sleep(Duration::from_millis(500)).await;
        Ok(())
    }

    /// 電源とディスクのランプがついているか。
    pub fn leds(&self) -> Result<[bool; 2]> {
        Ok([
            self.power_led.lone_value()? == Value::Active,
            self.disk_led.lone_value()? == Value::Active,
        ])
    }
}

fn request(name: &str, output: bool) -> Result<Request> {
    let line = find_named_line(name)
        .ok_or(io::ErrorKind::NotFound)
        .map_err(io::Error::from)
        .context(name.to_owned())?;
    let mut builder = Request::builder();
    builder
        .with_consumer("open-nanokvm-atx")
        .with_found_line(&line);
    if output {
        builder.as_output(Value::Inactive);
    } else {
        builder.as_input().as_active_low();
    }
    builder.request().context(name.to_owned())
}
