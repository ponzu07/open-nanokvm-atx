//! 純正のカーネルで、起動に使う側を決めるレジスターを/dev/memから読み書きする。
#![allow(unsafe_code)]

use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt, path::Path, ptr};

use anyhow::{Context, Result};
use rustix::{
    fs::OFlags,
    mm::{MapFlags, ProtFlags, mmap},
};

use crate::flags::Flags;

const PAGE: usize = 4096;

/// レジスターのある1ページ。プログラムが終わるまで、割り当てたままにする。
pub struct Memory(*mut u32);

impl Memory {
    pub fn open(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(OFlags::SYNC.bits() as i32)
            .open(path)
            .with_context(|| path.display().to_string())?;
        let page = u64::from(layout::FLAGS) & !(PAGE as u64 - 1);
        let protection = ProtFlags::READ | ProtFlags::WRITE;
        // SAFETY: 場所はカーネルが選ぶので、ほかの割り当てに重ならない
        let page = unsafe {
            mmap(
                ptr::null_mut(),
                PAGE,
                protection,
                MapFlags::SHARED,
                &file,
                page,
            )
        };
        Ok(Self(page.context("mmap")?.cast()))
    }

    fn register(&self, address: u32) -> *mut u32 {
        self.0.wrapping_byte_add(address as usize % PAGE)
    }

    fn write(&self, address: u32, value: u32) {
        // SAFETY: 割り当てたページの中の、書き込みだけに使うレジスター
        unsafe { self.register(address).write_volatile(value) }
    }
}

impl Flags for Memory {
    fn read(&self) -> Result<u32> {
        // SAFETY: 割り当てたページの中の、読んでも変わらないレジスター
        Ok(unsafe { self.register(layout::FLAGS).read_volatile() })
    }

    fn change(&self, clear: u32, set: u32) -> Result<()> {
        self.write(layout::FLAGS_CLEAR, clear);
        self.write(layout::FLAGS_SET, set);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs::File, os::unix::fs::FileExt, process};

    use super::*;

    #[test]
    fn registers_are_reached_at_their_addresses() {
        let path = env::temp_dir().join(format!("open-nanokvm-atx-memory-{}", process::id()));
        let file = File::options()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.set_len(0x0239_1000).unwrap();
        file.write_all_at(&0x28_u32.to_le_bytes(), 0x0239_0024)
            .unwrap();

        let memory = Memory::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(memory.read().unwrap(), 0x28);
        memory.change(0x1234, 0x5678).unwrap();
        let mut words = [[0; 4]; 3];
        file.read_exact_at(words.as_flattened_mut(), 0x0239_0024)
            .unwrap();
        assert_eq!(words.map(u32::from_le_bytes), [0x28, 0x5678, 0x1234]);
    }
}
