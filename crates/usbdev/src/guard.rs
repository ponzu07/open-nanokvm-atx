//! PCがUSBの機器を見つけ損ねたままになったら、つなぎ直す見張り。

use std::{
    fs, thread,
    time::{Duration, Instant},
};

use crate::{Root, gadget, lock};

const INTERVAL: Duration = Duration::from_secs(5);
/// PCが起動してUSBを使い始めるまでの時間より、長くする。
const PATIENCE: Duration = Duration::from_secs(90);
/// PCの側に原因があると直らないので、続けて行うのはこの回数まで。
const TRIES: u32 = 3;

pub fn run(root: &Root) -> ! {
    let mut guard = Guard::default();
    loop {
        thread::sleep(INTERVAL);
        let state = stuck(root);
        if guard.is_time(state.is_some(), Instant::now()) {
            root.note(&format!(
                "映像の信号があるのに、USBが{}秒前から「{}」のままなので、つなぎ直す({}/{TRIES}回目)",
                PATIENCE.as_secs(),
                state.unwrap_or_default(),
                guard.tries
            ));
            if let Err(error) = lock().and_then(|_lock| gadget::reconnect(root)) {
                root.note(&format!("つなぎ直せない: {error:#}"));
            }
        }
    }
}

/// PCが動いているのに、キーボードを使える状態でも、寝ている状態でも、抜けている状態でもなければ、その状態。
fn stuck(root: &Root) -> Option<String> {
    // 映像の信号がない間は0になる
    root.setting("/proc/lt6911_info/width")
        .filter(|width| width != "0")?;
    let controller = fs::read_dir(root.path("/sys/class/udc"))
        .ok()?
        .next()?
        .ok()?;
    let state = fs::read_to_string(controller.path().join("state")).ok()?;
    let state = state.trim();
    (!["configured", "suspended", "not attached"].contains(&state)).then(|| state.to_owned())
}

#[derive(Default)]
struct Guard {
    since: Option<Instant>,
    tries: u32,
}

impl Guard {
    fn is_time(&mut self, stuck: bool, now: Instant) -> bool {
        if !stuck {
            *self = Self::default();
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if self.tries == TRIES || now - since < PATIENCE {
            return false;
        }
        self.since = Some(now);
        self.tries += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 5秒ごとの状態を並べ、つなぎ直した時刻(秒)を返す。
    fn act(states: impl IntoIterator<Item = bool>) -> Vec<u64> {
        let start = Instant::now();
        let mut guard = Guard::default();
        (0..)
            .step_by(5)
            .zip(states)
            .filter(|&(time, stuck)| guard.is_time(stuck, start + Duration::from_secs(time)))
            .map(|(time, _)| time)
            .collect()
    }

    #[test]
    fn acts_three_times_after_90_seconds_each() {
        assert_eq!(act([true; 1000]), [90, 180, 270]);
    }

    #[test]
    fn starts_over_when_the_pc_has_answered() {
        // 85秒でいったん戻り、そのあとずっと止まる
        let states = [[true; 17].as_slice(), &[false], &[true; 100]].concat();
        assert_eq!(act(states), [180, 270, 360]);
        assert_eq!(act([false; 100]), []);
    }

    #[test]
    fn needs_a_picture_and_a_strange_state() {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::new(directory.path());
        fs::create_dir_all(root.path("/proc/lt6911_info")).unwrap();
        fs::create_dir_all(root.path("/sys/class/udc/8000000.usb")).unwrap();
        for (width, state, expected) in [
            ("2560", "default", Some("default")),
            ("2560", "addressed", Some("addressed")),
            ("2560", "configured", None),
            ("2560", "suspended", None),
            ("2560", "not attached", None),
            ("0", "default", None),
        ] {
            fs::write(root.path("/proc/lt6911_info/width"), format!("{width}\n")).unwrap();
            fs::write(
                root.path("/sys/class/udc/8000000.usb/state"),
                format!("{state}\n"),
            )
            .unwrap();
            assert_eq!(stuck(&root).as_deref(), expected, "{width} {state}");
        }
    }
}
