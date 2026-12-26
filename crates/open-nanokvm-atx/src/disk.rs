//! 起動に使う区画の読み書き。

use std::{
    fs::{File, OpenOptions},
    os::unix::fs::{FileExt, OpenOptionsExt},
};

use anyhow::{Context, Result, ensure};
use layout::image::{self, HEADER, Kind};
use rustix::fs::OFlags;

use crate::{
    flags::{Next, Slot},
    machine::Machine,
};

/// O_DIRECTで書くときの単位。
const BLOCK: usize = 4096;
/// いちばん大きい、カーネルの区画。
const LARGEST: usize = 64 << 20;

/// 壊れていないイメージ。
#[derive(Debug, PartialEq)]
pub struct Image {
    pub kind: Kind,
    pub bytes: Vec<u8>,
}

impl Image {
    /// `bytes`の先頭にあるイメージ。後ろの余りは捨てる。
    pub fn parse(mut bytes: Vec<u8>) -> Option<Self> {
        let (kind, length) = image::describe(bytes.first_chunk()?)?;
        let end = HEADER.checked_add(length as usize)?;
        if bytes.len() < end {
            return None;
        }
        bytes.truncate(end);
        let (header, data) = bytes.split_first_chunk()?;
        image::data_is_whole(header, data).then_some(Self { kind, bytes })
    }
}

impl Slot {
    pub fn tf_a(self) -> u8 {
        match self {
            Self::A => 3,
            Self::B => 4,
        }
    }
}

impl Machine {
    pub fn read(&self, partition: u8, offset: u64, length: usize) -> Result<Vec<u8>> {
        let name = format!("/dev/mmcblk0p{partition}");
        let mut bytes = vec![0; length];
        File::open(self.path(&name))
            .and_then(|file| file.read_exact_at(&mut bytes, offset))
            .context(name)?;
        Ok(bytes)
    }

    /// 1回の要求で書き、読み直して確かめる。終わったときには、eMMCに書き終えている。
    pub fn write(&self, partition: u8, offset: u64, data: &[u8]) -> Result<()> {
        let name = format!("/dev/mmcblk0p{partition}");
        let size = data.len().next_multiple_of(BLOCK);
        let mut buffer = vec![0; size + BLOCK];
        let start = buffer.as_ptr().align_offset(BLOCK);
        buffer[start..start + data.len()].copy_from_slice(data);
        let data = &buffer[start..start + size];
        #[cfg(test)]
        crate::tests::unit::writing(&self.path(&name), offset, data);
        let flags = OFlags::DIRECT | OFlags::DSYNC;
        OpenOptions::new()
            .write(true)
            .custom_flags(flags.bits() as i32)
            .open(self.path(&name))
            .and_then(|file| file.write_all_at(data, offset))
            .context(name.clone())?;
        let written = self.read(partition, offset, size)?;
        ensure!(written == data, "{name}: 書いたとおりに読めない");
        Ok(())
    }

    /// 区画の先頭にあるイメージ。壊れていればない。
    pub fn image(&self, partition: u8) -> Result<Option<Image>> {
        let header = self.read(partition, 0, HEADER)?;
        let length = header.first_chunk().and_then(image::describe);
        let length = length.map_or(0, |(_, length)| length as usize);
        if length > LARGEST {
            return Ok(None);
        }
        // 長さが区画を超えていれば、読めない
        let bytes = self.read(partition, 0, HEADER + length);
        Ok(bytes.ok().and_then(Image::parse))
    }

    pub fn tf_a(&self, slot: Slot) -> Result<Option<Kind>> {
        Ok(self.image(slot.tf_a())?.map(|image| image.kind))
    }

    /// 同じものがあれば書かない。書いている間に落ちたら、もう一方の側が起動する。
    pub fn write_tf_a(&self, slot: Slot, image: &Image) -> Result<()> {
        if self.image(slot.tf_a())?.as_ref() == Some(image) {
            return Ok(());
        }
        self.set_next(Next {
            slot: slot.other(),
            trial: false,
        })?;
        let written = self.write(slot.tf_a(), 0, &image.bytes);
        written.context("起動に使う区画を書けない。電源を切らずに、もう一度動かす")
    }

    /// 純正を起動できる側。
    pub fn stock_slot(&self) -> Result<Slot> {
        self.slot_with(Kind::Stock)?.context("純正のTF-Aがない")
    }

    /// 動いているリリースを、次も起動できる側。TF-Aを書いている途中で止まったあとは、純正しかない。
    pub fn own_slot(&self) -> Result<Slot> {
        match self.slot_with(Kind::Ours)? {
            Some(slot) => Ok(slot),
            None => self.stock_slot(),
        }
    }

    fn slot_with(&self, kind: Kind) -> Result<Option<Slot>> {
        for slot in [Slot::A, Slot::B] {
            if self.tf_a(slot)? == Some(kind) {
                return Ok(Some(slot));
            }
        }
        Ok(None)
    }
}
