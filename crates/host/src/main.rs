//! Debianと純正のシステムの間をつなぐ小さな仕事。どれもsystemdのユニットから呼ぶ。

mod network;
mod reset;
mod settings;

use std::{env, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["network"] => network::run(),
        ["reset"] => reset::run(false),
        ["reset", "--dry-run"] => reset::run(true),
        ["settings", "import"] => settings::import(),
        ["settings", "export"] => settings::export(),
        ["settings", "watch"] => settings::watch(),
        _ => {
            eprintln!(
                "使い方: nanokvm-host network | reset [--dry-run] | settings import|export|watch"
            );
            return ExitCode::from(2);
        }
    };
    if let Err(error) = result {
        eprintln!("{error:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
