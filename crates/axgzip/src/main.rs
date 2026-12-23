//! ファイルをaxgzip形式に圧縮する。

use std::{env, ffi::OsStr, fmt::Display, fs, process::ExitCode};

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    let [input, output] = arguments.as_slice() else {
        eprintln!("使い方: axgzip <入力> <出力>");
        return ExitCode::FAILURE;
    };
    let data = match fs::read(input) {
        Ok(data) if data.is_empty() => return fail(input, "空のファイル"),
        Ok(data) => data,
        Err(error) => return fail(input, error),
    };
    match fs::write(output, axgzip::compress(&data)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(output, error),
    }
}

fn fail(path: &OsStr, reason: impl Display) -> ExitCode {
    eprintln!("{}: {reason}", path.display());
    ExitCode::FAILURE
}
