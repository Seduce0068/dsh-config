//! ローカル検証用の認証情報生成ラッパー。
//! 実処理は同じディレクトリの `staging_env.py` に委譲する（秘密・ローカル状態を扱う
//! ため、このサニタイズ済みバックアップには `.py` 本体を収録していない）。
//!
//! `staging_env.py` が無い場合は python3 が失敗し、非ゼロ終了する。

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
    let target = dir.join("staging_env.py");
    let err = Command::new("python3")
        .arg(&target)
        .args(env::args_os().skip(1))
        .exec();
    eprintln!("gen-staging-env: exec python3 failed: {err}");
    ExitCode::from(127)
}
