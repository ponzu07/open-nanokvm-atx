//! リリースの置き場所と記録、ディレクトリ。並びと決まりはcrates/layoutにある。

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use layout::{AREA_SIZE, AREA_START, DTB, ERASED, KERNEL, Record, Sector, image::Kind};
use rustix::fs::statvfs;

use crate::{
    disk::Image,
    machine::{Machine, Unfinished, delete, output, publish},
    package::Package,
};

pub const RELEASES: &str = "/var/lib/open-nanokvm-atx/releases";
/// 展開している途中のもの。書き終えてから、版の名前にする。
const NEW: &str = ".new";
/// 置き場所の、区画の先頭からの位置。
pub const AREA: u64 = AREA_START as u64 * 512;

/// 置き場所のある区画。
pub fn partition(area: usize) -> u8 {
    [14, 15][area]
}

impl Machine {
    pub fn releases(&self) -> PathBuf {
        self.inner(RELEASES)
    }

    pub fn records(&self) -> Result<[Option<Record>; 2]> {
        let record = |area| {
            let sector = self.read(partition(area), AREA, 512)?;
            anyhow::Ok(Record::read(sector.as_chunks().0.try_into()?))
        };
        Ok([record(0)?, record(1)?])
    }

    fn write_record(&self, area: usize, sector: &Sector) -> Result<()> {
        self.write(partition(area), AREA, sector.as_flattened())
    }

    /// ログインのあったリリースか。
    fn is_proven(&self, record: &Record) -> bool {
        record.number > 0 && self.releases().join(record.version()).is_dir()
    }

    /// 電源を入れると起動するリリースの、置き場所と記録。
    pub fn usual(&self) -> Result<Option<(usize, Record)>> {
        let mut records = self.records()?;
        let area = layout::choose(&records, false);
        let usual = area.and_then(|area| Some((area, records[area].take()?)));
        Ok(usual.filter(|(_, record)| self.is_proven(record)))
    }

    /// 動いているリリースの、置き場所と記録。
    pub fn current(&self) -> Result<(usize, Record)> {
        let running = self.running.as_deref().unwrap_or_default();
        let records = self.records()?.into_iter().enumerate();
        let mut records = records.filter_map(|(area, record)| Some((area, record?)));
        let current = records.find(|(_, record)| record.version() == running);
        current.context("動いているリリースの記録がない")
    }

    /// 動いているリリースに、ログインがあったか。
    pub fn is_confirmed(&self) -> Result<bool> {
        Ok(self.usual()? == Some(self.current()?))
    }

    /// 誰も使えていないリリースを、使えるものとして残さない。
    pub fn need_login(&self) -> Result<()> {
        ensure!(
            self.running.is_none() || self.is_confirmed()?,
            "動いているリリースに、まだログインがない。ページにログインするか、backかstockで離れてからやり直す"
        );
        Ok(())
    }

    /// 動いているリリースを、これから電源を入れると起動するものにする。ログインのあったときだけ動かす。
    pub fn confirm(&self) -> Result<()> {
        if self.is_confirmed()? {
            return Ok(());
        }
        let (area, mut record) = self.current()?;
        let numbers = self
            .records()?
            .into_iter()
            .flatten()
            .map(|record| record.number);
        record.number = numbers.max().unwrap_or(0) + 1;
        self.write_record(area, &record.write())
    }

    /// `keep`のほかの記録を消す。
    pub fn erase_records(&self, keep: Option<usize>) -> Result<()> {
        for area in (0..2).filter(|&area| Some(area) != keep) {
            self.write_record(area, &ERASED)?;
        }
        Ok(())
    }

    /// 使った置き場所を、前の空に戻す。
    pub fn clear_areas(&self) -> Result<()> {
        for area in 0..2 {
            if self.is_area_ours(area)? {
                // 中身を消しかけたリリースを、起動できるものと取り違えない
                self.write_record(area, &ERASED)?;
                let zeros = vec![0; AREA_SIZE as usize * 512 - 4096];
                self.write(partition(area), AREA + 4096, &zeros)?;
                self.write(partition(area), AREA, &zeros[..512])?;
            }
        }
        Ok(())
    }

    pub fn is_area_ours(&self, area: usize) -> Result<bool> {
        Ok(self.read(partition(area), AREA, 4)? == ERASED[0])
    }

    pub fn unpack(&self, package: &Package, progress: impl Fn(u64)) -> Result<Unfinished> {
        let new = Unfinished(self.releases().join(NEW));
        delete(&new.0)?;
        fs::create_dir_all(&new.0).with_context(|| new.0.display().to_string())?;
        self.need_space(package.expanded()?)?;
        package.unpack(&new.0, progress)?;
        Ok(new)
    }

    pub fn need_space(&self, bytes: u64) -> Result<()> {
        const SPARE: u64 = 256 << 20;
        let disk = statvfs(self.path("/"))?;
        let free = disk.f_bavail * disk.f_frsize;
        ensure!(
            free >= bytes + SPARE,
            "空きが足りない: {}MiB要るが、{}MiBしかない",
            (bytes + SPARE) >> 20,
            free >> 20
        );
        Ok(())
    }

    /// 展開したリリースが頼るDebianのパッケージのうち、まだないものを入れる。足すだけなので、
    /// 前のリリースもそのまま動く。
    pub fn install_packages(&self) -> Result<()> {
        // 前に途中で止まっていると、設定の済んでいないものが残り、それに頼るものが入らない
        if let Err(error) = self.dpkg("--configure", &["-a"]) {
            // 利用者が自分で入れたものの不具合では、止めない
            eprintln!("設定の済んでいないパッケージがある: {error:#}");
        }
        let release = format!("{RELEASES}/{NEW}");
        let mut files = vec![format!("{release}/base.deb")];
        for entry in fs::read_dir(self.inner(&format!("{release}/debs")))
            .into_iter()
            .flatten()
        {
            let name = entry?.file_name();
            files.push(format!("{release}/debs/{}", name.to_string_lossy()));
        }
        let mut missing = Vec::new();
        for file in files {
            let format = "--showformat=${Package} ${Version}";
            let shown = output(self.inside("dpkg-deb").args(["--show", format, &file]))?;
            let (package, version) = shown.split_once(' ').context(file.clone())?;
            if !self.has_package(package, version)? {
                missing.push(file);
            }
        }
        if !missing.is_empty() {
            #[cfg(test)]
            crate::tests::unit::installing(&self.inner("/"));
            self.dpkg("--install", &missing)?;
        }
        Ok(())
    }

    fn dpkg(&self, action: &str, what: &[impl AsRef<OsStr>]) -> Result<()> {
        let mut dpkg = self.inside("dpkg");
        // 利用者が変えた設定は、聞かずに残す
        dpkg.args(["--force-confdef", "--force-confold", action]);
        dpkg.args(what).env("DEBIAN_FRONTEND", "noninteractive");
        output(&mut dpkg).map(drop)
    }

    fn has_package(&self, package: &str, version: &str) -> Result<bool> {
        let format = "--showformat=${db:Status-Status} ${Version}";
        // 一度も入れていないパッケージは、失敗になる
        let shown = output(self.inside("dpkg-query").args(["--show", format, package]));
        let shown = shown.unwrap_or_default();
        let Some(installed) = shown.strip_prefix("installed ") else {
            return Ok(false);
        };
        let mut compare = self.inside("dpkg");
        compare.args(["--compare-versions", installed, "ge", version]);
        Ok(compare.status()?.success())
    }

    /// 展開したリリースを、次に一度だけ起動するものにする。ログインのあったリリースを、1つ残す。
    pub fn write_release(&self, version: &str) -> Result<()> {
        let new = self.releases().join(NEW);
        let dtb = read_image(&new, "dtb", KERNEL - DTB)?;
        let kernel = read_image(&new, "kernel", AREA_SIZE - KERNEL)?;
        let record = Record::new(0, version).context("版が長すぎる")?;

        // 記録があるのに中身がない、ということが起きない順に書く
        let records = self.records()?;
        let proven = records.iter().enumerate().filter_map(|(area, record)| {
            let record = record.as_ref()?;
            let stays = self.is_proven(record) && record.version() != version;
            stays.then_some((record.number, area))
        });
        let keep = proven.max().map(|(_, area)| area);
        self.erase_records(keep)?;
        let kept = keep
            .and_then(|area| records[area].as_ref())
            .map(Record::version);
        for entry in fs::read_dir(self.releases())? {
            let name = entry?.file_name();
            if name != NEW && Some(&*name.to_string_lossy()) != kept {
                delete(&self.releases().join(name))?;
            }
        }
        publish(&new, &self.releases().join(version))?;

        let area = keep.map_or(0, |keep| 1 - keep);
        self.write(partition(area), AREA + u64::from(DTB) * 512, &dtb.bytes)?;
        self.write(
            partition(area),
            AREA + u64::from(KERNEL) * 512,
            &kernel.bytes,
        )?;
        self.write_record(area, &record.write())
    }

    /// リリースに入っているTF-A。
    pub fn release_tf_a(&self, version: &str) -> Result<Image> {
        read_image(&self.releases().join(version), "tf-a", 512)
    }
}

/// リリースに入っているイメージ。`blocks`は、書く場所の大きさ。
fn read_image(release: &Path, name: &str, blocks: u32) -> Result<Image> {
    let path = release.join(format!("boot/{name}.img"));
    let bytes = fs::read(&path).with_context(|| path.display().to_string())?;
    let fits =
        |image: &Image| image.kind == Kind::Ours && image.bytes.len() <= blocks as usize * 512;
    let image = Image::parse(bytes).filter(fits);
    image.with_context(|| format!("{}: 使えない", path.display()))
}
