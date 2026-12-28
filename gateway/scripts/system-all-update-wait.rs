//! 起動直後の apt/dpkg ロック競合を避けてから system-all-update を実行する。
//!
//! systemd の `system-all-update-boot.service` の ExecStart をこれに差し替える想定。
//! `--dry-run` はロック待ち・更新コマンド実行を行わず計画だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

const USAGE: &str = "Usage: system-all-update-wait.rs [--dry-run] [ARGS...]

Options:
  --dry-run     ロック待ち・更新コマンド実行を行わず計画のみ表示
  -h, --help    このヘルプ

ARGS はそのまま system-all-update へ渡す。

環境変数:
  SYSTEM_ALL_UPDATE_BIN            更新コマンドのパス（既定: $HOME/.local/bin/system-all-update）
  SYSTEM_ALL_UPDATE_WAIT_TRIES     ロック確認の最大試行回数（既定: 120）
  SYSTEM_ALL_UPDATE_WAIT_INTERVAL_MS  確認間隔 ms（既定: 5000）
  SYSTEM_ALL_UPDATE_LOCKS          ロックファイル（colon 区切り。既定: /var/lib/apt/lists/lock:/var/lib/dpkg/lock-frontend）
";

const DEFAULT_LOCKS: &str = "/var/lib/apt/lists/lock:/var/lib/dpkg/lock-frontend";
const DEFAULT_BIN_REL: &str = ".local/bin/system-all-update";

enum Cli {
    Help,
    Run { dry_run: bool, forward: Vec<OsString> },
}

fn parse_cli() -> Result<Cli, String> {
    let mut args = env::args_os().skip(1).peekable();
    let mut dry_run = false;
    let mut forward: Vec<OsString> = Vec::new();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "-h" | "--help" if forward.is_empty() => return Ok(Cli::Help),
            "--dry-run" if forward.is_empty() && !dry_run => dry_run = true,
            _ => {
                forward.push(arg);
                forward.extend(args);
                break;
            }
        }
    }
    Ok(Cli::Run { dry_run, forward })
}

fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

fn resolve_bin() -> Result<PathBuf, String> {
    if let Some(value) = env::var_os("SYSTEM_ALL_UPDATE_BIN").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(value));
    }
    match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(home) => Ok(PathBuf::from(home).join(DEFAULT_BIN_REL)),
        None => Err("HOME is not set; set SYSTEM_ALL_UPDATE_BIN".to_string()),
    }
}

fn resolve_locks() -> Vec<String> {
    match env::var("SYSTEM_ALL_UPDATE_LOCKS") {
        Ok(value) if !value.trim().is_empty() => value
            .split(':')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => DEFAULT_LOCKS.split(':').map(str::to_string).collect(),
    }
}

fn lock_in_use(locks: &[String]) -> bool {
    if locks.is_empty() {
        return false;
    }
    match Command::new("fuser")
        .args(locks)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) => status.success(),
        Err(_) => false,
    }
}

fn main() -> ExitCode {
    let (dry_run, forward) = match parse_cli() {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run { dry_run, forward }) => (dry_run, forward),
        Err(message) => {
            eprintln!("system-all-update-wait: {message}");
            return ExitCode::from(2);
        }
    };
    let bin = match resolve_bin() {
        Ok(path) => path,
        Err(message) => {
            eprintln!("system-all-update-wait: {message}");
            return ExitCode::from(1);
        }
    };
    let locks = resolve_locks();
    let tries = env_u64("SYSTEM_ALL_UPDATE_WAIT_TRIES", 120);
    let interval_ms = env_u64("SYSTEM_ALL_UPDATE_WAIT_INTERVAL_MS", 5000);

    for attempt in 1..=tries {
        if dry_run {
            println!("[dry-run] fuser {}", locks.join(" "));
            println!(
                "[dry-run] exec {} (args: {:?})",
                bin.display(),
                forward
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            );
            return ExitCode::SUCCESS;
        }
        if !lock_in_use(&locks) {
            let err = Command::new(&bin).args(&forward).exec();
            eprintln!(
                "system-all-update-wait: exec {} failed: {err}",
                bin.display()
            );
            return ExitCode::from(127);
        }
        if attempt < tries {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    eprintln!("apt/dpkg lock not released; skipping boot update");
    ExitCode::SUCCESS
}
