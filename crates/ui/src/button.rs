//! USRボタン。短く押すと画面を点けたり消したりし、長く押して離すと工場出荷時の設定に戻す。
//!
//! 戻すと設定とパスワードが消えるので、画面に「RESET」と出てから離し、そのあと少しの間、
//! 押し直されなかったときだけにする。挟まって押されたままのボタンや、接触の悪いボタンでは戻らない。

use std::{
    sync::mpsc::Sender,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use gpiocdev::{
    Request, find_named_line,
    line::{EdgeDetection, Value},
};

use crate::{
    Event,
    page::{Frame, message},
};

pub const LINE: &str = "usr-button";

/// 秒読みを出すまでと、離すと戻すまでの長さ。純正のlptとllptの値と同じ。
const COUNTDOWN: Duration = Duration::from_secs(3);
const RESET: Duration = Duration::from_secs(8);
/// これより長ければ、挟まっているか、やめたいので、なかったことにする。
const STUCK: Duration = Duration::from_secs(20);
/// 離したあと、取り消せる長さ。
const GRACE: Duration = Duration::from_secs(3);
/// 戻せなかったことを、押されなくても出しておく長さ。
const NOTICE: Duration = Duration::from_secs(120);
/// 接点の跳ね返りが収まったとみなす長さ。カーネルに頼んでも、このSoCでは長さを選べず、短すぎる。
const SETTLE: Duration = Duration::from_millis(20);

/// 画面の明かりをどうするか。
#[derive(Debug, PartialEq)]
pub enum Light {
    On,
    Toggle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Button {
    #[default]
    Idle,
    Held(Instant),
    /// 戻すつもりで離された。
    Released(Instant),
    /// 戻している。終われば再起動する。
    Resetting,
    /// 戻せなかった。
    Failed(Instant),
}

impl Button {
    /// 押されたか、離された。動き始める前から押されていたボタンや、取り消しのために
    /// 押されたボタンは、離したことだけが届くので、何も起こさない。
    pub fn change(&mut self, pressed: bool, at: Instant) -> Option<Light> {
        let (next, light) = match (*self, pressed) {
            (Self::Idle, true) => (Self::Held(at), None),
            (Self::Held(since), false) => match at - since {
                held if held < COUNTDOWN => (Self::Idle, Some(Light::Toggle)),
                held if (RESET..STUCK).contains(&held) => (Self::Released(at), None),
                _ => (Self::Idle, Some(Light::On)),
            },
            (Self::Released(_) | Self::Failed(_), true) => (Self::Idle, Some(Light::On)),
            (state, _) => (state, None),
        };
        *self = next;
        light
    }

    /// 時間がたつだけで進む。戻すときにtrueを返す。
    pub fn tick(&mut self, now: Instant) -> bool {
        match *self {
            Self::Held(since) if now - since >= STUCK => *self = Self::Idle,
            Self::Released(since) if now - since >= GRACE => {
                *self = Self::Resetting;
                return true;
            }
            Self::Failed(since) if now - since >= NOTICE => *self = Self::Idle,
            _ => {}
        }
        false
    }

    /// ボタンについて出す画面。
    pub fn page(self, now: Instant) -> Option<Frame> {
        let left = |since: Instant, limit: Duration| {
            let left = limit.saturating_sub(now - since);
            left.as_millis().div_ceil(1000).to_string()
        };
        Some(match self {
            Self::Held(since) if now - since >= RESET => {
                message("RELEASE TO", "RESET", "keep holding: cancel")
            }
            Self::Held(since) if now - since >= COUNTDOWN => {
                message("FACTORY RESET IN", &left(since, RESET), "release: cancel")
            }
            Self::Released(since) => message("RESETTING IN", &left(since, GRACE), "press: cancel"),
            Self::Resetting => message("FACTORY RESET", "RESETTING", "keep the power on"),
            Self::Failed(_) => message("FACTORY RESET", "FAILED", "press: back"),
            _ => return None,
        })
    }
}

/// 押されるたびと、離されるたびに知らせる。
pub fn watch(events: &Sender<Event>) -> Result<()> {
    let line = find_named_line(LINE).context("GPIOの線がない")?;
    let request = Request::builder()
        .with_consumer("nanokvm-ui")
        .with_found_line(&line)
        .as_input()
        .as_active_low()
        .with_edge_detection(EdgeDetection::BothEdges)
        .request()?;
    let mut value = request.lone_value()?;
    loop {
        request.read_edge_event()?;
        let at = Instant::now();
        while request.wait_edge_event(SETTLE)? {
            request.read_edge_event()?;
        }
        let new = request.lone_value()?;
        if new != value {
            value = new;
            let pressed = value == Value::Active;
            events.send(Event::Button { pressed, at })?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::compare;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// 押す時刻と離す時刻を順に並べ、最後の時刻まで100ミリ秒ごとに進めて、戻した回数を数える。
    fn resets(changes: &[u64], end: u64) -> usize {
        let start = Instant::now();
        let mut button = Button::default();
        let mut resets = 0;
        let mut changes = changes.iter().peekable();
        let mut pressed = true;
        for now in (0..=end).step_by(100) {
            while let Some(at) = changes.next_if(|&&at| at <= now) {
                button.change(pressed, start + ms(*at));
                pressed = !pressed;
            }
            resets += usize::from(button.tick(start + ms(now)));
        }
        resets
    }

    #[test]
    fn short_press_switches_the_light() {
        let start = Instant::now();
        let mut button = Button::default();
        assert_eq!(button.change(true, start), None);
        assert!(button.page(start + ms(2900)).is_none());
        let light = button.change(false, start + ms(2900));
        assert_eq!((button, light), (Button::Idle, Some(Light::Toggle)));
    }

    #[test]
    fn release_during_the_countdown_cancels() {
        let start = Instant::now();
        let mut button = Button::default();
        button.change(true, start);
        compare("countdown", &button.page(start + ms(3000)).unwrap());
        let light = button.change(false, start + ms(7999));
        assert_eq!((button, light), (Button::Idle, Some(Light::On)));
        assert_eq!(resets(&[0, 7999], 60_000), 0);
    }

    #[test]
    fn release_after_the_countdown_resets_once() {
        let start = Instant::now();
        let mut button = Button::default();
        button.change(true, start);
        compare("release", &button.page(start + ms(8000)).unwrap());
        button.change(false, start + ms(9000));
        compare("released", &button.page(start + ms(9000)).unwrap());
        assert!(!button.tick(start + ms(11_999)));
        assert!(button.tick(start + ms(12_000)));
        compare("resetting", &button.page(start + ms(12_000)).unwrap());
        assert_eq!(resets(&[0, 9000], 300_000), 1);
    }

    #[test]
    fn press_after_the_release_cancels() {
        assert_eq!(resets(&[0, 9000, 11_900, 12_000], 60_000), 0);
    }

    #[test]
    fn buttons_during_the_reset_change_nothing() {
        assert_eq!(
            resets(&[0, 9000, 13_000, 22_000, 40_000, 50_000], 100_000),
            1
        );
    }

    #[test]
    fn failed_reset_is_shown_until_the_next_press() {
        let start = Instant::now();
        let mut button = Button::Failed(start);
        compare("failed", &button.page(start).unwrap());
        assert_eq!(button.change(true, start), Some(Light::On));
        assert_eq!(button.change(false, start + ms(100)), None);
        assert_eq!(button, Button::Idle);

        let mut ignored = Button::Failed(start);
        assert!(!ignored.tick(start + NOTICE - ms(1)));
        assert_ne!(ignored, Button::Idle);
        assert!(!ignored.tick(start + NOTICE));
        assert_eq!(ignored, Button::Idle);
    }

    #[test]
    fn stuck_button_does_nothing() {
        // 動き始める前から押されていて、あとで離れる
        let mut button = Button::default();
        assert_eq!(button.change(false, Instant::now()), None);
        assert_eq!(button, Button::Idle);
        // 押されたまま戻らない、または長くたってから戻る
        assert_eq!(resets(&[0], 3_600_000), 0);
        assert_eq!(resets(&[0, 20_000], 60_000), 0);
        assert_eq!(resets(&[0, 1_000_000], 1_100_000), 0);
    }

    #[test]
    fn loose_contact_does_nothing() {
        // 不規則に、押したことになったり離したことになったりし続ける
        let mut random = 1_u64;
        let mut at = 0;
        let changes: Vec<u64> = (0..20_000)
            .map(|_| {
                random = random
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                at += 20 + (random >> 33) % 2900;
                at
            })
            .collect();
        assert_eq!(resets(&changes, at), 0);
    }
}
