//! ステージング検証ラッパー。
//! 実処理は同じディレクトリの `verify_staging.py` に委譲する（ローカル mock と
//! 使い捨て DB を扱うため、このサニタイズ済みバックアップには `.py` 本体を収録していない）。
//!
//! `verify_staging.py` が無い場合は python3 が失敗し、非ゼロ終了する。
//! `--keep` は意図的に未対応（検証は自身が作ったコンテナだけを削除する）。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn script_dir() -> PathBuf {
    if let Some(value) = env::var_os("PASSKEY_STAGING_SCRIPT_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(value);
    }
    if let Some(arg0) = env::args_os().next() {
        let path = PathBuf::from(arg0);
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            return parent.to_path_buf();
        }
    }
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn main() -> ExitCode {
    let dir = script_dir();
    let target = dir.join("verify_staging.py");
    let err = Command::new("python3")
        .arg(&target)
        .args(env::args_os().skip(1))
        .exec();
    eprintln!("verify-staging: exec python3 failed: {err}");
    ExitCode::from(127)
}
