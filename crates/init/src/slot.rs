//! 次にどちらの側から起動するかを、SPLに伝える。決まりはdocs/boot.mdにある。

use anyhow::{Context, Result};
use gpiocdev::{Request, find_named_line, line::Value, request::Builder};

/// 今の側に付ける「起動してよい」の印。SPLは起動のたびに消す。
/// 付いていないときに再起動すると、もう一方の側から起動する。
pub struct Slot(Request);

impl Slot {
    pub fn current() -> Result<Self> {
        let is_b = line("boot-b")?.as_input().request()?.lone_value()? == Value::Active;
        let mark = if is_b { "boot-b-ok" } else { "boot-a-ok" };
        Ok(Self(line(mark)?.as_output(Value::Inactive).request()?))
    }

    /// 次も今の側から起動させる。
    pub fn keep(&self) -> Result<()> {
        Ok(self.0.set_lone_value(Value::Active)?)
    }

    /// 次はもう一方の側から起動させる。
    pub fn leave(&self) -> Result<()> {
        Ok(self.0.set_lone_value(Value::Inactive)?)
    }
}

fn line(name: &str) -> Result<Builder> {
    let line = find_named_line(name).with_context(|| format!("{name}の線がない"))?;
    let mut builder = Request::builder();
    builder.with_found_line(&line);
    Ok(builder)
}
