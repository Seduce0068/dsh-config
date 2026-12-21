//! web ゲート（oauth2-proxy-web + caddy）を起動し、ログを docs/start-web-gate.log に追記する。
//!
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。
//! `--dry-run` は docker/curl を実行せずログも書かず計画だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: start-web-gate.rs [options]

Options:
  --root DIR     passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --host HOST    web 入口の Host ヘッダ（既定: 環境変数 PASSKEY_GATEWAY_HOST、未設定は <host>.<tailnet>）
  --dry-run      docker/curl を実行せずログも書かず計画のみ表示
  -h, --help     このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT              --root の代替
  PASSKEY_GATEWAY_HOST              --host の代替
  PASSKEY_WEB_GATE_ATTEMPTS         起動試行回数（既定: 3）
  PASSKEY_WEB_GATE_PING_TRIES       /ping 待機試行回数（既定: 45）
  PASSKEY_WEB_GATE_ENTRY_TRIES      入口待機試行回数（既定: 30）
  PASSKEY_WEB_GATE_INTERVAL_MS      待機間隔 ms（既定: 1000）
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
    Ok(Cli::Run(Options { root, host, dry_run }))
}

fn resolve_root(cli_root: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = cli_root {
        return Ok(path);
    }
    if let Some(value) = env::var_os("PASSKEY_GATEWAY_ROOT").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(value));
    }
    match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(home) => Ok(PathBuf::from(home)
            .join("document/deepseek-harness/default-workspace/passkey-gateway")),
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

fn env_u64(name: &str, default: u64, allow_zero: bool) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| allow_zero || *v > 0)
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

struct Log {
    path: PathBuf,
    file: Option<File>,
}

impl Log {
    fn open(path: PathBuf, dry_run: bool) -> Result<Self, String> {
        if dry_run {
            return Ok(Self { path, file: None });
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("log directory create failed {}: {e}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("log open failed {}: {e}", path.display()))?;
        Ok(Self {
            path,
            file: Some(file),
        })
    }

    fn emit(&self, line: &str) {
        if self.file.is_none() {
            println!("[dry-run] {line}");
            return;
        }
        if let Some(mut file) = self.file.as_ref() {
            let mut text = line.to_string();
            text.push('\n');
            if let Err(e) = file.write_all(text.as_bytes()) {
                eprintln!("start-web-gate: log write failed {}: {e}", self.path.display());
            }
        }
    }
}

struct Ctx {
    root: PathBuf,
    host: String,
    attempts: u64,
    ping_tries: u64,
    entry_tries: u64,
    interval_ms: u64,
}

impl Ctx {
    fn trial_dir(&self) -> PathBuf {
        self.root.join("trial")
    }

    fn compose(&self, args: &[&str]) -> bool {
        let trial = self.trial_dir();
        let status = Command::new("docker")
            .args([
                "compose",
                "-p",
                "dsh-passkey-trial",
                "--project-directory",
            ])
            .arg(&trial)
            .args(["-f", "compose.trial.yaml", "-f", "compose.trial.override.yaml"])
            .args(args)
            .current_dir(&trial)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        status.map(|s| s.success()).unwrap_or(false)
    }

    fn sleep(&self) {
        if self.interval_ms > 0 {
            thread::sleep(Duration::from_millis(self.interval_ms));
        }
    }

    fn curl_code(&self, args: &[&str]) -> String {
        let out = Command::new("curl")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output();
        match out {
            Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            Err(_) => String::new(),
        }
    }

    fn ping_ok(&self) -> bool {
        let code = self.curl_code(&[
            "-q",
            "--noproxy",
            "*",
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "2",
            "http://127.0.0.1:14182/ping",
        ]);
        code == "200"
    }

    fn probe_code(&self, url: &str, host_header: Option<&str>, max_time: &str) -> String {
        let mut args: Vec<&str> = vec![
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
        ];
        if let Some(host) = host_header {
            args.push("-H");
            args.push(host);
        }
        args.push(url);
        self.curl_code(&args)
    }
}

fn print_dry_run(ctx: &Ctx, log_path: &Path) {
    println!("[dry-run] log: {}", log_path.display());
    println!("[dry-run] cd {}", ctx.trial_dir().display());
    println!(
        "[dry-run] docker compose -p dsh-passkey-trial --project-directory {} -f compose.trial.yaml -f compose.trial.override.yaml up -d oauth2-proxy-web (up to {} attempts, {} ping tries)",
        ctx.trial_dir().display(),
        ctx.attempts,
        ctx.ping_tries
    );
    println!("[dry-run] docker rm -f dsh-passkey-trial-oauth2-proxy-web-1 (on failed attempt)");
    println!("[dry-run] docker compose ... up -d --force-recreate caddy");
    println!("[dry-run] wait 302 on http://127.0.0.1:14445/ (up to {} tries)", ctx.entry_tries);
    println!("[dry-run] curl http://127.0.0.1:14445/ (agent entry)");
    println!(
        "[dry-run] curl -H 'Host: {}' http://127.0.0.1:18890/ (web entry)",
        ctx.host
    );
}

fn run_flow(ctx: &Ctx, log: &Log) -> i32 {
    log.emit(&format!("start-web-gate {}", now_iso()));
    for attempt in 1..=ctx.attempts {
        ctx.compose(&["up", "-d", "oauth2-proxy-web"]);
        for _ in 1..=ctx.ping_tries {
            if ctx.ping_ok() {
                break;
            }
            ctx.sleep();
        }
        if ctx.ping_ok() {
            log.emit(&format!("web gate OK attempt={attempt}"));
            break;
        }
        log.emit(&format!("attempt {attempt} failed"));
        let _ = Command::new("docker")
            .args(["rm", "-f", "dsh-passkey-trial-oauth2-proxy-web-1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if !ctx.ping_ok() {
        log.emit("web gate FINAL FAIL");
        return 1;
    }
    ctx.compose(&["up", "-d", "--force-recreate", "caddy"]);
    for _ in 1..=ctx.entry_tries {
        if ctx.probe_code("http://127.0.0.1:14445/", None, "2") == "302" {
            break;
        }
        ctx.sleep();
    }
    let agent = ctx.probe_code("http://127.0.0.1:14445/", None, "3");
    log.emit(&format!("agent entry {agent}"));
    let host_header = format!("Host: {}", ctx.host);
    let web = ctx.probe_code("http://127.0.0.1:18890/", Some(&host_header), "3");
    log.emit(&format!("web entry {web}"));
    log.emit(&format!("done {}", now_iso()));
    0
}

fn main() -> ExitCode {
    let options = match parse_cli() {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(options)) => options,
        Err(message) => {
            eprintln!("start-web-gate: {message}");
            return ExitCode::from(2);
        }
    };
    let root = match resolve_root(options.root) {
        Ok(root) => root,
        Err(message) => {
            eprintln!("start-web-gate: {message}");
            return ExitCode::from(1);
        }
    };
    let ctx = Ctx {
        root,
        host: resolve_host(options.host),
        attempts: env_u64("PASSKEY_WEB_GATE_ATTEMPTS", 3, false),
        ping_tries: env_u64("PASSKEY_WEB_GATE_PING_TRIES", 45, false),
        entry_tries: env_u64("PASSKEY_WEB_GATE_ENTRY_TRIES", 30, false),
        interval_ms: env_u64("PASSKEY_WEB_GATE_INTERVAL_MS", 1000, true),
    };
    let trial = ctx.trial_dir();
    if !trial.is_dir() {
        eprintln!("start-web-gate: trial directory missing: {}", trial.display());
        return ExitCode::from(1);
    }
    let log_path = ctx.root.join("docs/start-web-gate.log");
    if options.dry_run {
        print_dry_run(&ctx, &log_path);
        return ExitCode::SUCCESS;
    }
    let log = match Log::open(log_path, false) {
        Ok(log) => log,
        Err(message) => {
            eprintln!("start-web-gate: {message}");
            return ExitCode::from(1);
        }
    };
    let code = run_flow(&ctx, &log);
    ExitCode::from(code as u8)
}
