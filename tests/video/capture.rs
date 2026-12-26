//! 取り込みの代わり。lt6911_infoにある大きさと枚数のとおりに、フレームを届ける。
//! バッファーには、フレームの番号と届いた時刻(µs)だけを書く。

use std::{
    cell::RefCell,
    collections::VecDeque,
    fs, io,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::Path,
};

use rustix::{
    fs::{MemfdFlags, ftruncate, memfd_create},
    io::{Errno, pwrite, read},
    time::{
        ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec,
        clock_gettime, timerfd_create, timerfd_settime,
    },
};

pub struct Capture {
    buffers: Vec<OwnedFd>,
    timer: OwnedFd,
    state: RefCell<State>,
    pub stride: u32,
}

#[derive(Default)]
struct State {
    /// 次に書き込むバッファー。
    queued: VecDeque<usize>,
    /// 映像プログラムに渡していて、まだ返っていないバッファー。
    held: Vec<usize>,
    number: u64,
}

fn driver(name: &str) -> u32 {
    let text = fs::read_to_string(format!("lt6911_info/{name}")).unwrap_or_default();
    text.trim().parse().unwrap_or(0)
}

impl Capture {
    pub fn open(width: u32, height: u32) -> io::Result<Self> {
        assert_eq!((width, height), (driver("width"), driver("height")));
        let buffers = (0..5)
            .map(|_| {
                let buffer = memfd_create("frame", MemfdFlags::CLOEXEC)?;
                ftruncate(&buffer, 4096)?;
                Ok(buffer)
            })
            .collect::<io::Result<_>>()?;
        println!("capture: open");
        Ok(Self {
            buffers,
            timer: timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::NONBLOCK)?,
            state: RefCell::default(),
            stride: 2 * width,
        })
    }

    pub fn buffers(&self) -> &[OwnedFd] {
        &self.buffers
    }

    pub fn start(&self) -> io::Result<()> {
        self.state.borrow_mut().queued.extend(0..self.buffers.len());
        let period = Timespec {
            tv_sec: 0,
            tv_nsec: 1_000_000_000 / i64::from(driver("fps").max(1)),
        };
        let time = Itimerspec {
            it_interval: period,
            it_value: period,
        };
        timerfd_settime(&self.timer, TimerfdTimerFlags::empty(), &time)?;
        Ok(())
    }

    pub fn newest(&self) -> io::Result<Option<usize>> {
        let mut ticks = [0; 8];
        match read(&self.timer, &mut ticks) {
            Ok(_) => {}
            Err(Errno::AGAIN) => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let mut state = self.state.borrow_mut();
        state.number += u64::from_le_bytes(ticks);
        if Path::new("no-frames").exists() || driver("width") == 0 {
            return Ok(None);
        }
        let index = state.queued.pop_front().expect("no free buffer");
        let time = clock_gettime(ClockId::Monotonic);
        let time = time.tv_sec as u64 * 1_000_000 + time.tv_nsec as u64 / 1000;
        self.fill(index, state.number, time);
        state.held.push(index);
        Ok(Some(index))
    }

    pub fn give_back(&self, index: usize) -> io::Result<()> {
        let mut state = self.state.borrow_mut();
        let at = state.held.iter().position(|held| *held == index);
        state.held.remove(at.expect("this buffer is not held"));
        state.queued.push_back(index);
        // 返したバッファーは、いつ書き換わってもよい
        self.fill(index, 0, 0);
        Ok(())
    }

    fn fill(&self, index: usize, number: u64, time: u64) {
        let words = [number, time].map(u64::to_le_bytes);
        pwrite(&self.buffers[index], words.as_flattened(), 0).expect("memfd");
    }
}

impl AsFd for Capture {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.timer.as_fd()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        println!("capture: close");
    }
}
