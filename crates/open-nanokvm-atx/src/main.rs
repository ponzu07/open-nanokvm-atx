//! 本体への導入、更新、取り外し。純正のシステムと、このリポジトリのシステムのどちらでも動く。

mod disk;
mod flags;
mod guard;
mod install;
mod machine;
mod memory;
mod package;
mod release;
mod status;
mod stock;
#[cfg(test)]
mod tests;

use std::{
    env,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, ExitCode},
};

use anyhow::{Result, bail, ensure};
use rustix::{fs::Mode, process};

use machine::Machine;

const USAGE: &str = "\
使い方: open-nanokvm-atx コマンド

純正のシステムで動かすもの
  try [パッケージ [ルート]]  試す。15分以内にログインがなければ、純正に戻る
  remove [--keep-files]      すべて取り除く

このリポジトリのシステムで動かすもの
  install                    試しているものを、電源を入れると起動するようにする
  back                       1つ前のリリースに戻す
  stock                      純正のシステムを起動する。電源を入れ直すか、純正でinstallを動かすと戻る

どちらでも動くもの
  update [パッケージ]        新しいリリースにする。15分以内にログインがなければ、前のリリースに戻る
  status                     動いているもの、入っているもの、電源を入れると起動するもの
  log                        前回の起動のログ
  inspect パッケージ         署名を確かめ、版と展開した大きさを出す

パッケージを省くと、新しいものをダウンロードする。
署名のないパッケージは、tryとupdateに--unsignedを付けたときだけ受け入れる。";

fn main() -> ExitCode {
    // 替われなければ、このまま動く
    let _ = hand_over();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// 純正の側に置いたプログラムから、更新で届いた新しいものに替わる。
fn hand_over() -> Result<()> {
    match Machine::open()?.newer_program(&env::current_exe()?)? {
        Some(program) => Err(Command::new(program)
            .args(env::args_os().skip(1))
            .exec()
            .into()),
        None => Ok(()),
    }
}

fn run() -> Result<()> {
    let arguments: Vec<String> = env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let (options, words): (Vec<&str>, Vec<&str>) = arguments
        .iter()
        .map(String::as_str)
        .partition(|argument| argument.starts_with("--"));
    let allowed: &[&str] = match words.first() {
        Some(&"try") => &["--unsigned"],
        Some(&"update") => &["--unsigned", "--no-restart"],
        Some(&"remove") => &["--keep-files"],
        Some(&"status") => &["--json"],
        _ => &[],
    };
    let is_known = options.iter().all(|option| allowed.contains(option));
    ensure!(is_known && !words.is_empty(), USAGE);
    let has = |option| options.contains(&option);
    let unsigned = has("--unsigned");
    ensure!(process::geteuid().is_root(), "rootで動かす");
    // 作るファイルは、ほかの利用者で動くプログラムも読む
    process::umask(Mode::from_raw_mode(0o022));

    let machine = Machine::open()?;
    match words[..] {
        ["try"] => machine.try_out(None, None, unsigned),
        ["try", package] => machine.try_out(Some(package.as_ref()), None, unsigned),
        ["try", package, root] => {
            machine.try_out(Some(package.as_ref()), Some(root.as_ref()), unsigned)
        }
        ["remove"] => machine.remove(has("--keep-files")),
        ["install"] => machine.install(),
        ["back"] => machine.back(),
        ["stock"] => machine.stock(),
        ["update"] => machine.update(None, unsigned, !has("--no-restart")),
        ["update", package] => {
            machine.update(Some(package.as_ref()), unsigned, !has("--no-restart"))
        }
        ["status"] => machine.print_status(has("--json")),
        ["log"] => machine.print_log(),
        ["inspect", package] => machine.inspect(Path::new(package)),
        ["guard"] => machine.guard(),
        ["guard", "stop"] => machine.guard_stop(),
        _ => bail!(USAGE),
    }
}
