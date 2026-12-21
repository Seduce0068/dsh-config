//! 内部 Caddy の待受をループバック限定にし、失敗時は自動で戻す。
//!
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。
//! `--root` または `PASSKEY_GATEWAY_ROOT` で上書きできる。`--dry-run` はファイル・
//! コンテナ・ログを一切変更せず計画だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: bind-loopback.rs [options]

Options:
  --root DIR    passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --dry-run     ファイル・docker・ログを変更せず計画のみ表示
  -h, --help    このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT        --root の代替
  PASSKEY_WAIT_TRIES          待機試行回数（既定: 30）
  PASSKEY_WAIT_INTERVAL_MS    待機間隔 ms（既定: 1000）
";

const CADDY_IMAGE: &str = "docker.io/library/caddy:2.11.9@sha256:0c2243efcf437ab7f7a978f1027fcf0d4f9be8a75df27b1b3fbc5dbe0ffa8cf0";

struct Options {
    root: Option<PathBuf>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut dry_run = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Cli::Help),
            "--dry-run" => dry_run = true,
            "--root" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--root requires DIR".to_string())?;
                if value.is_empty() {
                    return Err("--root requires a non-empty DIR".to_string());
                }
                root = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options { root, dry_run }))
}

fn resolve_root(cli_root: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = cli_root {
        return Ok(path);
    }
    if let Some(value) = env::var_os("PASSKEY_GATEWAY_ROOT").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(value));
    }
    match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(home) => {
            Ok(PathBuf::from(home)
                .join("document/deepseek-harness/default-workspace/passkey-gateway"))
        }
        None => Err("HOME is not set; specify --root".to_string()),
    }
}

fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn now_iso() -> String {
    if let Ok(out) = Command::new("date").arg("-Is").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

struct Output {
    log_path: PathBuf,
    dry_run: bool,
}

impl Output {
    fn new(log_path: PathBuf, dry_run: bool) -> Self {
        if !dry_run {
            if let Some(parent) = log_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
        }
        Self { log_path, dry_run }
    }

    fn emit(&self, line: &str) {
        if self.dry_run {
            println!("[dry-run] {line}");
            return;
        }
        let mut text = line.to_string();
        text.push('\n');
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
        {
            Ok(mut file) => {
                if let Err(e) = file.write_all(text.as_bytes()) {
                    eprintln!("log write failed {}: {e}", self.log_path.display());
                }
            }
            Err(e) => eprintln!("log open failed {}: {e}", self.log_path.display()),
        }
    }

    fn stamp(&self, message: &str) {
        self.emit(&format!("{} {message}", now_iso()));
    }
}

fn latest_match(dir: &Path, prefix: &str) -> Option<PathBuf> {
    let mut names: Vec<(String, PathBuf)> = Vec::new();
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) {
            continue;
        }
        let path = entry.path();
        if path.is_file() {
            names.push((name, path));
        }
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for (_, path) in names {
        let modified = fs::metadata(&path).and_then(|m| m.modified()).ok()?;
        match &newest {
            Some((best_time, _)) if modified <= *best_time => {}
            _ => newest = Some((modified, path)),
        }
    }
    newest.map(|(_, path)| path)
}

fn curl_code(url: &str) -> String {
    let out = Command::new("curl")
        .args([
            "-q",
            "--noproxy",
            "*",
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--connect-timeout",
            "2",
            "--max-time",
            "2",
        ])
        .arg(url)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .trim_end_matches(['\n', '\r'])
            .to_string(),
        Err(_) => String::new(),
    }
}

fn compose_recreate_caddy(trial: &Path) {
    let _ = Command::new("docker")
        .arg("compose")
        .args(["-p", "dsh-passkey-trial", "--project-directory"])
        .arg(trial)
        .args([
            "-f",
            "compose.trial.yaml",
            "-f",
            "compose.trial.override.yaml",
        ])
        .args(["up", "-d", "--force-recreate", "caddy"])
        .current_dir(trial)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn validate_caddy(caddy_dir: &Path) -> bool {
    Command::new("docker")
        .args(["run", "--rm", "--network", "none", "-v"])
        .arg(format!("{}:/etc/caddy:ro", caddy_dir.display()))
        .args([
            "-e",
            "DSH_WEB_UPSTREAM=http://127.0.0.1:3080",
            "-e",
            "DSH_AGENT_UPSTREAM=http://127.0.0.1:3081",
            CADDY_IMAGE,
            "caddy",
            "validate",
            "--config",
            "/etc/caddy/Caddyfile.staging",
            "--adapter",
            "caddyfile",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn copy_restore(source: &Path, target: &Path) {
    let _ = Command::new("cp")
        .arg("-a")
        .arg(source)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn replace_unprefixed(content: &str, needle: &str, replacement: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut i = 0usize;
    while i < content.len() {
        if content[i..].starts_with(needle) && !content[..i].ends_with(prefix) {
            out.push_str(replacement);
            i += needle.len();
        } else {
            let ch = content[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn rewrite_loopback(content: &str) -> (String, bool) {
    let mut updated = replace_unprefixed(content, ":18888 {", "127.0.0.1:18888 {", "127.0.0.1");
    updated = replace_unprefixed(&updated, ":18889 {", "127.0.0.1:18889 {", "127.0.0.1");
    let changed = updated != content;
    (updated, changed)
}

fn listener_lines(out: &Output, ss_path: &str) {
    let result = Command::new(ss_path)
        .arg("-lntH")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let output = match result {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => return,
    };
    for line in output.lines() {
        let local = line.split_whitespace().nth(3).unwrap_or("");
        if local.ends_with(":18888") || local.ends_with(":18889") {
            out.emit(&format!("  {local}"));
        }
    }
}

fn main() -> ExitCode {
    let options = match parse_cli() {
        Ok(Cli::Help) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(options)) => options,
        Err(err) => {
            eprintln!("{err}");
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let root = match resolve_root(options.root) {
        Ok(root) => root,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let trial = root.join("trial");
    let caddy_dir = trial.join("caddy");
    let target = caddy_dir.join("Caddyfile.staging");
    let log_path = root.join("docs/bind-loopback.log");
    let out = Output::new(log_path, options.dry_run);

    if !trial.is_dir() {
        eprintln!("trial directory not found: {}", trial.display());
        return ExitCode::FAILURE;
    }
    let backup = match latest_match(&caddy_dir, "Caddyfile.staging.bak-") {
        Some(path) => path,
        None => {
            eprintln!("FAIL: backup caddy/Caddyfile.staging.bak-* not found");
            return ExitCode::FAILURE;
        }
    };

    if options.dry_run {
        out.emit("bind-loopback dry-run");
        out.emit(&format!("backup: {}", backup.display()));
        match fs::read_to_string(&target) {
            Ok(content) => {
                let (_, changed) = rewrite_loopback(&content);
                out.emit(&format!("rewrite {} (changes={changed})", target.display()));
            }
            Err(e) => out.emit(&format!("read {} failed: {e}", target.display())),
        }
        out.emit("docker run caddy validate --config /etc/caddy/Caddyfile.staging");
        out.emit("docker compose up -d --force-recreate caddy");
        out.emit("wait http://127.0.0.1:14445/ == 302");
        out.emit("dry-run: no files, containers, or logs changed");
        return ExitCode::SUCCESS;
    }

    let tries = env_u64("PASSKEY_WAIT_TRIES", 30);
    let interval_ms = env_u64("PASSKEY_WAIT_INTERVAL_MS", 1000);

    out.stamp("bind-loopback start");
    let content = match fs::read_to_string(&target) {
        Ok(content) => content,
        Err(e) => {
            out.emit(&format!("FAIL read {}: {e}", target.display()));
            return ExitCode::FAILURE;
        }
    };
    let (updated, _) = rewrite_loopback(&content);
    if let Err(e) = fs::write(&target, updated) {
        out.emit(&format!("FAIL write {}: {e}", target.display()));
        return ExitCode::FAILURE;
    }
    out.emit("caddyfile rewritten");

    if !validate_caddy(&caddy_dir) {
        out.emit("FAIL validate; restoring");
        copy_restore(&backup, &target);
        return ExitCode::FAILURE;
    }
    compose_recreate_caddy(&trial);

    let mut ok = false;
    for _ in 0..tries {
        if curl_code("http://127.0.0.1:14445/") == "302" {
            ok = true;
            break;
        }
        if interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    if !ok {
        out.emit("FAIL entry after recreate; restoring");
        copy_restore(&backup, &target);
        compose_recreate_caddy(&trial);
        return ExitCode::FAILURE;
    }
    out.emit("entry OK; listeners:");
    listener_lines(&out, "ss");
    out.stamp("bind-loopback done");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_loopback_addresses() {
        let input = ":18888 {\n}\n:18889 {\n}\n";
        let (out, changed) = rewrite_loopback(input);
        assert!(changed);
        assert!(out.contains("127.0.0.1:18888 {"));
        assert!(out.contains("127.0.0.1:18889 {"));
        assert!(!rewrite_loopback(&out).1);
    }
}
