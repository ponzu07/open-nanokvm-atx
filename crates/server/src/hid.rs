//! PCへ送るキーボードとマウスの操作。

use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::OFlags,
};

pub struct Hid {
    keyboard: Mutex<Keyboard>,
    keyboard_reports: Sender<Vec<u8>>,
    pointer_reports: Sender<Vec<u8>>,
    motion_reports: Sender<Vec<u8>>,
    controllers: PathBuf,
}

impl Hid {
    pub fn new(root: &Path) -> Self {
        let hid = Self {
            keyboard: Mutex::default(),
            keyboard_reports: writer(&root.join("dev/hidg0")),
            pointer_reports: writer(&root.join("dev/hidg1")),
            motion_reports: writer(&root.join("dev/hidg2")),
            controllers: root.join("sys/class/udc"),
        };
        hid.key(0, false); // 前のサーバーが異常終了していたら、押したままのキーが残っている
        hid
    }

    fn key(&self, key: u8, down: bool) {
        if down {
            let _ = self.wake();
        }
        let mut keyboard = self.keyboard.lock().unwrap_or_else(PoisonError::into_inner);
        keyboard.set(key, down);
        let _ = self.keyboard_reports.send(keyboard.report());
    }

    /// PCがスリープしていたら起こす。
    fn wake(&self) -> io::Result<()> {
        let controller = fs::read_dir(&self.controllers)?
            .next()
            .ok_or(io::ErrorKind::NotFound)??
            .path();
        if fs::read(controller.join("device/gadget.0/suspended"))? == b"1\n" {
            fs::write(controller.join("srp"), "1")?;
        }
        Ok(())
    }
}

/// 1つの接続からの操作。接続が終わると、押したままのキーとボタンを離す。
pub struct Operator<'a> {
    hid: &'a Hid,
    keys: BTreeSet<u8>,
    pointer: [u8; 6],
    motion: [u8; 4],
}

impl<'a> Operator<'a> {
    pub fn new(hid: &'a Hid) -> Self {
        Self {
            hid,
            keys: BTreeSet::new(),
            pointer: [0; 6],
            motion: [0; 4],
        }
    }

    /// キーはHIDのキーコードで表す。
    pub fn key(&mut self, key: u8, down: bool) {
        if down {
            self.keys.insert(key);
        } else {
            self.keys.remove(&key);
        }
        self.hid.key(key, down);
    }

    /// ボタン、XとY(0から32767、リトルエンディアン)、ホイールの順。
    pub fn pointer(&mut self, report: [u8; 6]) {
        self.pointer = report;
        let _ = self.hid.pointer_reports.send(report.into());
    }

    /// ボタン、右と下に動いた量、ホイールの順。
    pub fn motion(&mut self, report: [u8; 4]) {
        self.motion = report;
        let _ = self.hid.motion_reports.send(report.into());
    }

    pub fn release(&mut self) {
        for key in mem::take(&mut self.keys) {
            self.hid.key(key, false);
        }
        let [buttons, x0, x1, y0, y1, _] = self.pointer;
        if buttons != 0 {
            self.pointer([0, x0, x1, y0, y1, 0]);
        }
        if self.motion[0] != 0 {
            self.motion([0; 4]);
        }
    }
}

impl Drop for Operator<'_> {
    fn drop(&mut self) {
        self.release();
    }
}

#[derive(Default)]
struct Keyboard {
    modifiers: u8,
    keys: [u8; 6],
}

impl Keyboard {
    fn set(&mut self, key: u8, down: bool) {
        match key {
            0xe0..=0xe7 => {
                let bit = 1 << (key - 0xe0);
                self.modifiers = self.modifiers & !bit | if down { bit } else { 0 };
            }
            0x04..=0xdf => {
                for slot in &mut self.keys {
                    if *slot == key {
                        *slot = 0;
                    }
                }
                if down && let Some(slot) = self.keys.iter_mut().find(|slot| **slot == 0) {
                    *slot = key;
                }
            }
            _ => {}
        }
    }

    fn report(&self) -> Vec<u8> {
        [&[self.modifiers, 0], &self.keys[..]].concat()
    }
}

fn writer(path: &Path) -> Sender<Vec<u8>> {
    let (sender, receiver) = channel();
    let path = path.to_owned();
    thread::spawn(move || write_all(&path, &receiver));
    sender
}

fn write_all(path: &Path, reports: &Receiver<Vec<u8>>) {
    let mut device = None;
    while let Ok(mut report) = reports.recv() {
        while !write(&mut device, path, &report) {
            // PCが読まない間に溜まった操作は捨てて、最後の状態だけを送る
            if let Some(last) = reports.try_iter().last() {
                report = last;
            }
        }
    }
}

/// PCが前の1件を読むまで1秒待つ。送れなければfalseを返す。
fn write(device: &mut Option<File>, path: &Path, report: &[u8]) -> bool {
    let mut attempt = || -> io::Result<bool> {
        if device.is_none() {
            *device = Some(
                OpenOptions::new()
                    .write(true)
                    .custom_flags(OFlags::NONBLOCK.bits() as i32)
                    .open(path)?,
            );
        }
        let Some(file) = device else { return Ok(false) };
        let limit = Timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        if poll(&mut [PollFd::new(file, PollFlags::OUT)], Some(&limit))? == 0 {
            return Ok(false);
        }
        file.write_all(report)?;
        Ok(true)
    };
    attempt().unwrap_or_else(|_| {
        *device = None;
        thread::sleep(Duration::from_millis(100));
        false
    })
}

#[cfg(test)]
mod tests {
    use super::Keyboard;

    #[test]
    fn reports_modifiers_and_keys() {
        let mut keyboard = Keyboard::default();
        keyboard.set(0xe1, true);
        keyboard.set(0x04, true);
        keyboard.set(0x04, true);
        assert_eq!(keyboard.report(), [2, 0, 4, 0, 0, 0, 0, 0]);
        keyboard.set(0x89, true);
        keyboard.set(0x04, false);
        keyboard.set(0xe1, false);
        assert_eq!(keyboard.report(), [0, 0, 0, 0x89, 0, 0, 0, 0]);
    }

    #[test]
    fn ignores_the_seventh_key_and_reserved_codes() {
        let mut keyboard = Keyboard::default();
        for key in 0x04..=0x0a {
            keyboard.set(key, true);
        }
        keyboard.set(0x01, true);
        keyboard.set(0xff, true);
        assert_eq!(keyboard.report(), [0, 0, 4, 5, 6, 7, 8, 9]);
    }
}
