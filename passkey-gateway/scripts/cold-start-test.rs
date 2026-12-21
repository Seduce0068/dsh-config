//! ゲート一式を完全停止し、systemd unit で復旧できるか検証する。
//! 失敗時は compose で直接フォールバック起動する。
//!
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。
//! `--root` または `PASSKEY_GATEWAY_ROOT` で上書きできる。`--dry-run` はコマンドを
//! 実行せず計画だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: cold-start-test.rs [options]

Options:
  --root DIR    passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --host HOST   入口ホスト名（既定: 環境変数 PASSKEY_GATEWAY_HOST、未設定は <host>.<tailnet>）
  --dry-run     停止・起動・ログ出力を行わず計画のみ表示
  -h, --help    このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT          --root の代替
  PASSKEY_GATEWAY_HOST          --host の代替
  PASSKEY_WAIT_TRIES            復旧待機の試行回数（既定: 60）
  PASSKEY_WAIT_INTERVAL_MS      待機間隔 ms（既定: 1000）
  PASSKEY_INITIAL_SLEEP_MS      停止後の待機 ms（既定: 2000）
";

struct Options {
    root: Option<PathBuf>,
    host: Option<String>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut host = None;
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
            "--host" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--host requires HOST".to_string())?;
                if value.is_empty() {
                    return Err("--host requires a non-empty HOST".to_string());
                }
                host = Some(value);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options {
        root,
        host,
        dry_run,
    }))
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

fn resolve_host(cli_host: Option<String>) -> String {
    if let Some(host) = cli_host {
        return host;
    }
    env::var("PASSKEY_GATEWAY_HOST")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "<host>.<tailnet>".to_string())
}

fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default)
}

fn env_tries(name: &str, default: u64) -> u64 {
    env_u64(name, default).max(1)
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

fn base_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env("XDG_RUNTIME_DIR", "/run/user/1000")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus")
        .stdin(Stdio::null());
    cmd
}

fn sleep_ms(ms: u64) {
    if ms > 0 {
        thread::sleep(Duration::from_millis(ms));
    }
}

fn compose_all(root: &Path, args: &[&str]) {
    let projects: [(&str, PathBuf, Vec<&str>); 3] = [
        (
            "dsh-passkey-register",
            root.join("register"),
            vec!["compose.register.yaml"],
        ),
        (
            "dsh-passkey-login",
            root.join("login-entry"),
            vec!["compose.login.yaml"],
        ),
        (
            "dsh-passkey-trial",
            root.join("trial"),
            vec!["compose.trial.yaml", "compose.trial.override.yaml"],
        ),
    ];
    for (project, dir, files) in projects {
        let mut cmd = base_command("docker");
        cmd.arg("compose")
            .args(["-p", project, "--project-directory"])
            .arg(&dir);
        for file in &files {
            cmd.arg("-f").arg(dir.join(file));
        }
        cmd.args(args).stdout(Stdio::null()).stderr(Stdio::null());
        let _ = cmd.status();
    }
}

fn curl_code_plain(url: &str, max_time: &str) -> String {
    let out = base_command("curl")
        .args([
            "-q",
            "--noproxy",
            "*",
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            max_time,
        ])
        .arg(url)
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .trim_end_matches(['\n', '\r'])
            .to_string(),
        Err(_) => String::new(),
    }
}

fn curl_code_with_000(url: &str, max_time: &str, host: Option<&str>) -> String {
    let mut cmd = base_command("curl");
    cmd.args([
        "-q",
        "--noproxy",
        "*",
        "-s",
        "-o",
        "/dev/null",
        "-w",
        "%{http_code}",
        "--max-time",
        max_time,
    ]);
    if let Some(host) = host {
        cmd.arg("-H").arg(format!("Host: {host}"));
    }
    cmd.arg(url).stderr(Stdio::null());
    match cmd.output() {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            if !o.status.success() {
                text.push_str("000");
            }
            text.trim_end_matches(['\n', '\r']).to_string()
        }
        Err(_) => "000".to_string(),
    }
}

fn host_code(url: &str, host: &str) -> String {
    curl_code_with_000(url, "3", Some(host))
}

fn healthy(host: &str) -> bool {
    curl_code_plain("http://127.0.0.1:14180/ping", "2") == "200"
        && curl_code_plain("http://127.0.0.1:14181/ping", "2") == "200"
        && curl_code_plain("http://127.0.0.1:14182/ping", "2") == "200"
        && curl_code_plain(
            "http://127.0.0.1:14111/.well-known/openid-configuration",
            "3",
        ) == "200"
        && host_code("http://127.0.0.1:14445/", &format!("{host}:8445")) == "302"
        && host_code("http://127.0.0.1:18890/", host) == "302"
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
    let host = resolve_host(options.host);
    let log_path = root.join("docs/cold-start-test.log");
    let out = Output::new(log_path, options.dry_run);

    if options.dry_run {
        out.emit("cold-start-test dry-run");
        out.emit("compose stop (register, login-entry, trial)");
        out.emit("check healthy (expect UNHEALTHY after stop)");
        out.emit("systemctl --user restart dsh-passkey-stack.service");
        out.emit("wait for healthy (unit)");
        out.emit("fallback compose up -d if unit failed");
        out.emit(format!("host={host}").as_str());
        out.emit("dry-run: no commands or logs changed");
        return ExitCode::SUCCESS;
    }

    let tries = env_tries("PASSKEY_WAIT_TRIES", 60);
    let interval_ms = env_u64("PASSKEY_WAIT_INTERVAL_MS", 1000);
    let initial_sleep_ms = env_u64("PASSKEY_INITIAL_SLEEP_MS", 2000);

    out.stamp("cold-start-test start");
    out.emit("--- stop all gate projects ---");
    compose_all(&root, &["stop"]);
    sleep_ms(initial_sleep_ms);
    if healthy(&host) {
        out.emit("UNEXPECTED: still healthy after stop");
    }
    out.emit("--- start via systemd unit ---");

    let mut restart_cmd = base_command("systemctl");
    restart_cmd.args(["--user", "restart", "dsh-passkey-stack.service"]);
    match restart_cmd.output() {
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            for line in stdout.lines() {
                out.emit(line);
            }
            let stderr = String::from_utf8_lossy(&o.stderr);
            for line in stderr.lines() {
                out.emit(line);
            }
        }
        Err(e) => out.emit(&format!("systemctl spawn failed: {e}")),
    }

    let mut ok = 0u8;
    for i in 1..=tries {
        if healthy(&host) {
            ok = 1;
            out.emit(&format!("unit recovered in {i}s"));
            break;
        }
        sleep_ms(interval_ms);
    }
    if ok == 0 {
        out.emit("UNIT FAILED; fallback compose up");
        compose_all(&root, &["up", "-d"]);
        for i in 1..=tries {
            if healthy(&host) {
                ok = 2;
                out.emit(&format!("fallback recovered in {i}s"));
                break;
            }
            sleep_ms(interval_ms);
        }
    }
    out.emit(&format!("result={ok} (1=unit,2=fallback,0=failed)"));
    if healthy(&host) {
        out.emit("final: HEALTHY");
    } else {
        out.emit("final: UNHEALTHY");
    }
    out.stamp("cold-start-test done");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_date() {
        let (y, m, d) = civil_from_days(0);
        assert_eq!((y, m, d), (1970, 1, 1));
        assert!(!now_iso().is_empty());
    }
}
