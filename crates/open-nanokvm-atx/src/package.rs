//! 配るパッケージ。tar.gzの後ろに、SSHの署名が付いている。

use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    os::{fd::AsRawFd, unix::fs::FileExt},
    path::Path,
    process::{self, Command, Stdio},
    thread,
};

use anyhow::{Context, Result, ensure};
use rustix::fs::{MemfdFlags, memfd_create};
use semver::Version;
use serde_json::Value;

use crate::machine::{HOME, Machine, Unfinished, output};

/// 受け入れる鍵。
const SIGNERS: &str = include_str!("../../../signers");
const SIGNATURE: &[u8] = b"-----BEGIN SSH SIGNATURE-----";
/// 署名は300バイトほどなので、ファイルの終わりのこの長さに入る。
const TAIL: u64 = 4096;

const STABLE: &str = "https://github.com/ponzu07/open-nanokvm-atx/releases/latest/download";
const PREVIEW: &str = "https://github.com/ponzu07/open-nanokvm-atx/releases/download/preview";

pub struct Package {
    file: File,
    /// 署名の手前までの長さ。確かめたあとは、必ずここまでだけを読む。
    length: u64,
    pub version: String,
}

impl Machine {
    /// 署名を確かめてから開く。
    pub fn open_package(&self, path: &Path, unsigned: bool) -> Result<Package> {
        let name = path.display().to_string();
        let file = File::open(path).context(name.clone())?;
        let size = file.metadata()?.len();
        let start = size.saturating_sub(TAIL);
        let mut tail = vec![0; (size - start) as usize];
        file.read_exact_at(&mut tail, start).context(name)?;
        let position = tail
            .windows(SIGNATURE.len())
            .rposition(|part| part == SIGNATURE);
        let mut package = Package {
            file,
            length: position.map_or(size, |position| start + position as u64),
            version: String::new(),
        };
        if !unsigned {
            let position = position.context("パッケージに署名がない")?;
            self.verify(&package, &tail[position..])?;
        }

        let version = package.member("version")?;
        let version = version.trim_end();
        let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte);
        ensure!(
            version.starts_with(|first: char| first.is_ascii_alphanumeric())
                && version.len() <= 64
                && version.bytes().all(allowed),
            "パッケージの版がおかしい"
        );
        package.version = version.into();
        Ok(package)
    }

    fn verify(&self, package: &Package, signature: &[u8]) -> Result<()> {
        // 自分でビルドする人は、このファイルに自分の鍵を足せる
        let own = fs::read_to_string(self.inner("/etc/open-nanokvm-atx/signers"));
        let signers = format!("{SIGNERS}\n{}", own.unwrap_or_default());
        let (_signers, signers) = memory_file(signers.as_bytes())?;
        let (_signature, signature) = memory_file(signature)?;
        let mut verify = self.command("ssh-keygen");
        // 名前空間は、ほかの用途の署名を受け入れないためのもの
        verify.args(["-Y", "verify", "-I", "release", "-n", "open-nanokvm-atx"]);
        verify.args(["-f", &signers, "-s", &signature]);
        let verified = package.feed(&mut verify, |_| {});
        verified
            .map(drop)
            .context("パッケージの署名が正しくないか、受け入れる鍵のものではない")
    }

    /// 配布元。更新のページと同じ設定を読む。
    fn channel(&self) -> Result<String> {
        let path = self.inner("/etc/open-nanokvm-atx/update-source.json");
        if let Ok(text) = fs::read(&path) {
            let source: Value =
                serde_json::from_slice(&text).with_context(|| path.display().to_string())?;
            if source["enabled"] == true {
                let url = source["url"].as_str().context("更新の配布元のURLがない")?;
                return Ok(url.trim_end_matches('/').into());
            }
        }
        let preview = self.inner("/etc/open-nanokvm-atx/preview_updates").exists();
        Ok(if preview { PREVIEW } else { STABLE }.into())
    }

    /// 配布元の、いちばん新しいパッケージ。
    pub fn download_package(&self, unsigned: bool) -> Result<Package> {
        let url = format!("{}/open-nanokvm-atx.json", self.channel()?);
        let text = output(self.curl("-fsSL").arg(&url))
            .with_context(|| format!("ダウンロードできない: {url}"))?;
        let manifest: Value = serde_json::from_str(&text).with_context(|| url.clone())?;
        let field = |name: &str| {
            manifest[name]
                .as_str()
                .with_context(|| format!("{url}: {name}がない"))
        };
        let version = field("version")?;
        if let Some((_, usual)) = self.usual()? {
            let usual = usual.version();
            ensure!(
                self.running.is_none() || usual != version,
                "いちばん新しい{version}が、もう動いている"
            );
            ensure!(
                !is_older(version, usual),
                "配布元の{version}は、入っている{usual}より古い。それでも入れるなら、ファイルを渡す"
            );
        }
        let directory = match self.running {
            Some(_) => "/var/lib/open-nanokvm-atx",
            None => HOME,
        };
        // 開いたあとは、消しても読める
        let file = Unfinished(self.path(directory).join("package.tar.gz"));
        self.download(field("name")?, &file.0)?;
        let package = self.open_package(&file.0, unsigned)?;
        ensure!(
            package.version == version,
            "{url}: 版は{version}のはずが、中身は{}",
            package.version
        );
        Ok(package)
    }

    /// 配布元のファイルを取ってくる。
    pub fn download(&self, name: &str, to: &Path) -> Result<()> {
        ensure!(
            !name.contains('/'),
            "配布元のファイルの名前がおかしい: {name}"
        );
        let url = format!("{}/{name}", self.channel()?);
        println!("{url}");
        let status = self.curl("-f#L").arg("-o").arg(to).arg(&url).status()?;
        ensure!(status.success(), "ダウンロードできない: {url}");
        Ok(())
    }

    fn curl(&self, options: &str) -> Command {
        let mut curl = self.command("curl");
        // インターネットに出られないLANでは、つながるのを何分も待つことがある
        curl.args([options, "--retry", "3", "--connect-timeout", "10"]);
        curl
    }
}

impl Package {
    /// 小さいファイルを1つ読む。先頭に入れてあるので、全体は展開しない。
    pub fn member(&self, name: &str) -> Result<String> {
        let mut tar = Command::new("tar");
        tar.args(["-xzOf", "-", "--occurrence=1", name]);
        let bytes = self.feed(tar.stderr(Stdio::null()), |_| {});
        let bytes = bytes.with_context(|| format!("パッケージに{name}がない"))?;
        String::from_utf8(bytes).with_context(|| name.to_owned())
    }

    pub fn unpack(&self, to: &Path, progress: impl Fn(u64)) -> Result<()> {
        let mut tar = Command::new("tar");
        // 時計用の電池がないので、起動してすぐは、ファイルの日時のほうが新しいことがある
        tar.args(["--warning=no-timestamp", "--numeric-owner"]);
        tar.args(["-xzf", "-", "-C"]).arg(to);
        let unpacked = self.feed(&mut tar, |read| progress(read * 100 / self.length));
        unpacked.map(drop).context("パッケージを展開できない")
    }

    /// 展開した大きさ。gzipの最後の4バイトにある。
    pub fn expanded(&self) -> Result<u64> {
        let mut size = [0; 4];
        self.file.read_exact_at(&mut size, self.length - 4)?;
        Ok(u32::from_le_bytes(size).into())
    }

    /// 中身を標準入力に渡し、終わったら標準出力を返す。
    fn feed(&self, command: &mut Command, progress: impl Fn(u64)) -> Result<Vec<u8>> {
        let program = command.get_program().to_string_lossy().into_owned();
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().context(program.clone())?;
        let mut input = child.stdin.take().context("標準入力がない")?;
        let mut output = child.stdout.take().context("標準出力がない")?;
        // 渡しながら読まないと、出力が多いときに、互いに待って止まる
        let output = thread::spawn(move || {
            let mut bytes = Vec::new();
            output.read_to_end(&mut bytes).map(|_| bytes)
        });
        let mut buffer = vec![0; 1 << 20];
        let mut read = 0;
        while read < self.length {
            let size = buffer.len().min((self.length - read) as usize);
            self.file.read_exact_at(&mut buffer[..size], read)?;
            match input.write_all(&buffer[..size]) {
                // 要るところまで読んだtarは、残りを待たずに終わる
                Err(error) if error.kind() == ErrorKind::BrokenPipe => break,
                result => result.context(program.clone())?,
            }
            read += size as u64;
            progress(read);
        }
        drop(input);
        ensure!(child.wait()?.success(), "{program}が失敗した");
        Ok(output.join().ok().context(program)??)
    }
}

/// 比べられない名前の版は、古いとはみなさない。プレビューの1.2.3-1は、1.2.3より古い。
fn is_older(version: &str, than: &str) -> bool {
    match (Version::parse(version), Version::parse(than)) {
        (Ok(version), Ok(than)) => version < than,
        _ => false,
    }
}

/// ほかのプログラムに名前で渡せる、メモリーの中のファイル。同時に動くコマンドと混ざらない。
fn memory_file(content: &[u8]) -> Result<(File, String)> {
    let mut file = File::from(memfd_create("open-nanokvm-atx", MemfdFlags::CLOEXEC)?);
    file.write_all(content)?;
    let name = format!("/proc/{}/fd/{}", process::id(), file.as_raw_fd());
    Ok((file, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_their_numbers() {
        for (older, newer) in [
            ("1.2.3-1", "1.2.3"),
            ("1.2.3", "1.2.4-1"),
            ("1.2.3-9", "1.2.3-10"),
            ("1.9.0", "1.10.0"),
            ("0.0.0+999", "0.0.0+1000"),
            ("0.0.0+1000", "0.0.1-1"),
        ] {
            assert!(is_older(older, newer), "{older} {newer}");
            assert!(!is_older(newer, older), "{newer} {older}");
        }
        assert!(!is_older("mine", "1.0.0") && !is_older("1.0.0", "mine"));
        assert!(!is_older("1.0.0", "1.0.0"));
    }
}
