//! 届いている映像の状態と、取り込みチップ(LT6911)の電源。ドライバーが/procに出している。

use std::{
    fmt, fs, io,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};

use crate::{LINGER, client::Trouble};

const DRIVER: &str = "/proc/lt6911_info";
/// 省電力の設定が入っている間だけある。kvm-sleep.serviceが作る。
const LOW_POWER: &str = "/run/kvm/low-power";
/// 省電力のために、このプログラムがチップの電源を切っている間だけある。起動し直しても残る。
/// 使う人がページで取り込みを切り替えると、サーバーが消すので、切った取り込みを入れてしまうことはない。
const ASLEEP: &str = "/run/nanokvm-video/asleep";
/// 誰も頼まなくなってから、省電力でチップの電源を切るまでの時間。
const SLEEP: Duration = Duration::from_secs(10);
/// 省電力で切っていた電源を入れてから、映像が分かるまで待つ時間。たいてい2、3秒で分かる。
/// サーバーは、AIが頼む1枚を5秒しか待たない。
const WAKE: Duration = Duration::from_millis(3500);
/// 状態が分からないまま、これだけ過ぎたら、電源を入れ直す。ドライバーは6秒ほどで諦める。
const LOST: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Mode {
    fn new(width: u32, height: u32, fps: u32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self {
            width,
            height,
            // 測れなかったときも、目安があれば圧縮できる
            fps: if (1..=240).contains(&fps) { fps } else { 60 },
        })
    }

    /// 測ったリフレッシュレートは、同じ映像でも1だけ揺れる。
    pub fn is_same(self, other: Self) -> bool {
        (self.width, self.height) == (other.width, other.height)
            && self.fps.abs_diff(other.fps) <= 1
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}x{} {}Hz", self.width, self.height, self.fps)
    }
}

#[derive(Default)]
pub struct Signal {
    /// 状態が分からなくなった時刻。
    lost: Option<Instant>,
    /// 電源を入れ直した。映像が届くか、誰も見なくなるまで、2度目はしない。
    restarted: bool,
    /// 省電力で切っていた電源を入れた時刻。
    woken: Option<Instant>,
}

impl Signal {
    /// 今届いている映像。
    pub fn read(&mut self) -> Result<Mode, Trouble> {
        let status = get("status")?;
        if status == "new res" {
            // 大きさを読む前に、知らせを受け取ったと伝える。後にすると、その間の変化に気付けない
            set("status", "ok")?;
        }
        if status != "unknown" {
            self.lost = None;
        } else if self.lost.get_or_insert_with(Instant::now).elapsed() > LOST
            && !self.restarted
            && get("power")? == "on"
        {
            println!("取り込みチップの様子が分からないので、電源を入れ直す");
            self.restarted = true;
            set("power", "off")?;
            set("power", "on")?;
        }
        let number = |name| get(name).map(|text| text.parse().unwrap_or(0));
        let mode = Mode::new(number("width")?, number("height")?, number("fps")?);
        self.restarted &= mode.is_none();
        mode.ok_or(match self.woken {
            Some(woken) if woken.elapsed() < WAKE => Trouble::Waking,
            _ => Trouble::NoSignal,
        })
    }

    /// 省電力なら、誰も頼まない間、チップの電源を切っておく。
    /// `idle`は、最後に頼まれてからの時間。
    pub fn rest(&mut self, wanted: bool, idle: Duration) -> Result<()> {
        if idle > LINGER {
            // 見ていない間に、状態は何度も変わる
            self.lost = None;
            self.restarted = false;
        }
        let asleep = Path::new(ASLEEP).exists();
        let low_power = Path::new(LOW_POWER).exists();
        if asleep && (wanted || !low_power) {
            self.woken = Some(Instant::now());
            set("power", "on")?;
            match fs::remove_file(ASLEEP) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(error).context(ASLEEP);
                }
                _ => {}
            }
        } else if !asleep && low_power && idle > SLEEP && get("power")? == "on" {
            // 先に書く。後にすると、間で止まったときに、切った電源を入れる人がいなくなる
            fs::write(ASLEEP, "").context(ASLEEP)?;
            set("power", "off")?;
        }
        Ok(())
    }
}

fn get(name: &str) -> Result<String> {
    let path = format!("{DRIVER}/{name}");
    let text = fs::read_to_string(&path).context(path)?;
    Ok(text.trim().to_owned())
}

fn set(name: &str, value: &str) -> Result<()> {
    let path = format!("{DRIVER}/{name}");
    fs::write(&path, value).context(path)
}

#[cfg(test)]
mod tests {
    use super::Mode;

    #[test]
    fn tells_modes_apart() {
        let mode = Mode::new(2560, 1440, 59).unwrap();
        assert_eq!(mode.to_string(), "2560x1440 59Hz");
        assert_eq!(Mode::new(2560, 1440, 0).unwrap().fps, 60);
        assert_eq!(Mode::new(0, 0, 0), None);
        assert!(mode.is_same(Mode { fps: 60, ..mode }));
        assert!(!mode.is_same(Mode { fps: 75, ..mode }));
        let small = Mode {
            width: 1920,
            ..mode
        };
        assert!(!mode.is_same(small));
    }
}
