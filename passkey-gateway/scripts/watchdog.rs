//! ゲートの死活監視。異常時のみ systemd unit で復旧する。正常時は何もしない。
//!
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。
//! `--dry-run` はサービス操作・ログ書き込みを行わず判定と計画だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: watchdog.rs [options]

Options:
  --root DIR     passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --host HOST    公開ホスト名（既定: 環境変数 PASSKEY_GATEWAY_HOST、未設定は <host>.<tailnet>）
  --log PATH     ログファイル（既定: $root/docs/watchdog.log）
  --dry-run      サービス操作・ログ書き込みを行わず判定と計画のみ表示
  -h, --help     このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT                  --root の代替
  PASSKEY_GATEWAY_HOST                  --host の代替
  PASSKEY_WATCHDOG_LOG                  --log の代替
  PASSKEY_WATCHDOG_RECOVERY_SECONDS     復旧確認秒数（既定: 30）
  PASSKEY_WATCHDOG_INTERVAL_MS          復旧確認間隔 ms（既定: 1000）
  PASSKEY_WATCHDOG_LOG_MAX_BYTES        ログローテーション閾値（既定: 524288）
  PASSKEY_WATCHDOG_LOG_KEEP_LINES       ローテーション後保持行数（既定: 200）
";

const ROOT_HELPER: &str = "/usr/local/sbin/dsh-root-helper";
const LOG_MAX_BYTES: u64 = 524_288;
const LOG_KEEP_LINES: usize = 200;
const RECOVERY_SECONDS: u64 = 30;
const RECOVERY_INTERVAL_MS: u64 = 1000;

struct Options {
    root: Option<PathBuf>,
    host: Option<String>,
    log: Option<PathBuf>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut host = None;
    let mut log = None;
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
            "--log" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--log requires PATH".to_string())?;
                if value.is_empty() {
                    return Err("--log requires a non-empty PATH".to_string());
                }
                log = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options {
        root,
        host,
        log,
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

fn resolve_log(cli_log: Option<PathBuf>, root: &Path) -> PathBuf {
    if let Some(path) = cli_log {
        return path;
    }
    if let Some(value) = env::var_os("PASSKEY_WATCHDOG_LOG").filter(|v| !v.is_empty()) {
        return PathBuf::from(value);
    }
    root.join("docs/watchdog.log")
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

#[derive(Debug)]
enum Json {
    Null,
    String(String),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(value) => Some(value),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn parse(input: &str) -> Result<Json, String> {
        let mut parser = JsonParser {
            bytes: input.as_bytes(),
            pos: 0,
        };
        parser.skip_ws();
        let value = parser.parse_value(0)?;
        parser.skip_ws();
        if parser.pos != parser.bytes.len() {
            return Err(format!("trailing data at byte {}", parser.pos));
        }
        Ok(value)
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > 64 {
            return Err("JSON nesting too deep".to_string());
        }
        self.skip_ws();
        let byte = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| "unexpected end of JSON".to_string())?;
        match byte {
            b'{' => self.parse_object(depth),
            b'[' => {
                self.parse_array(depth)?;
                Ok(Json::Null)
            }
            b'"' => Ok(Json::String(self.parse_string()?)),
            b't' => {
                self.expect_literal("true")?;
                Ok(Json::Null)
            }
            b'f' => {
                self.expect_literal("false")?;
                Ok(Json::Null)
            }
            b'n' => {
                self.expect_literal("null")?;
                Ok(Json::Null)
            }
            b'-' | b'0'..=b'9' => {
                self.parse_number()?;
                Ok(Json::Null)
            }
            _ => Err(format!("unexpected byte at {}", self.pos)),
        }
    }

    fn expect_literal(&mut self, literal: &str) -> Result<(), String> {
        let end = self.pos + literal.len();
        if end <= self.bytes.len() && &self.bytes[self.pos..end] == literal.as_bytes() {
            self.pos = end;
            Ok(())
        } else {
            Err(format!("invalid literal at {}", self.pos))
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Json, String> {
        self.pos += 1;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err(format!("expected object key at {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(format!("expected colon at {}", self.pos));
            }
            self.pos += 1;
            let value = self.parse_value(depth + 1)?;
            entries.push((key, value));
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(format!("expected , or }} at {}", self.pos)),
            }
        }
        Ok(Json::Object(entries))
    }

    fn parse_array(&mut self, depth: usize) -> Result<(), String> {
        self.pos += 1;
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            let _ = self.parse_value(depth + 1)?;
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(format!("expected , or ] at {}", self.pos)),
            }
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let byte = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| "unterminated string".to_string())?;
            self.pos += 1;
            match byte {
                b'"' => {
                    return String::from_utf8(out)
                        .map_err(|_| "invalid UTF-8 in string".to_string());
                }
                b'\\' => {
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| "unterminated escape".to_string())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.bytes.get(self.pos) != Some(&b'\\')
                                    || self.bytes.get(self.pos + 1) != Some(&b'u')
                                {
                                    return Err("unpaired high surrogate".to_string());
                                }
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err("invalid low surrogate".to_string());
                                }
                                let combined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                let ch = char::from_u32(combined)
                                    .ok_or_else(|| "invalid surrogate pair".to_string())?;
                                let mut buf = [0u8; 4];
                                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err("unexpected low surrogate".to_string());
                            } else {
                                let ch = char::from_u32(code)
                                    .ok_or_else(|| "invalid unicode escape".to_string())?;
                                let mut buf = [0u8; 4];
                                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                            }
                        }
                        _ => return Err(format!("invalid escape at {}", self.pos)),
                    }
                }
                byte if byte < 0x20 => {
                    return Err(format!("control character in string at {}", self.pos));
                }
                other => out.push(other),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("short unicode escape".to_string());
        }
        let mut value = 0u32;
        for _ in 0..4 {
            let byte = self.bytes[self.pos];
            self.pos += 1;
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u32,
                b'a'..=b'f' => (byte - b'a' + 10) as u32,
                b'A'..=b'F' => (byte - b'A' + 10) as u32,
                _ => return Err("invalid hex digit in unicode escape".to_string()),
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<(), String> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.bytes.get(self.pos) {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at {start}")),
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(format!("invalid number at {start}"));
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(format!("invalid number at {start}"));
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(())
    }
}

fn check_serve_json(text: &str, host: &str) -> Result<bool, String> {
    let document = JsonParser::parse(text)?;
    let web = match document.get("Web") {
        Some(value) => value,
        None => return Ok(false),
    };
    if !matches!(web, Json::Object(_)) {
        return Ok(false);
    }
    let expected = [
        (format!("{host}:443"), "http://127.0.0.1:18890"),
        (format!("{host}:8443"), "http://127.0.0.1:14443"),
        (format!("{host}:8445"), "http://127.0.0.1:14445"),
    ];
    for (key, want) in expected {
        let proxy = web
            .get(&key)
            .and_then(|v| v.get("Handlers"))
            .and_then(|v| v.get("/"))
            .and_then(|v| v.get("Proxy"))
            .and_then(Json::as_str);
        if proxy != Some(want) {
            return Ok(false);
        }
    }
    Ok(true)
}

struct Logger {
    path: PathBuf,
    dry_run: bool,
    max_bytes: u64,
    keep_lines: usize,
}

impl Logger {
    fn new(path: PathBuf, dry_run: bool, max_bytes: u64, keep_lines: usize) -> Result<Self, String> {
        if !dry_run {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("log directory create failed {}: {e}", parent.display())
                })?;
            }
        }
        Ok(Self {
            path,
            dry_run,
            max_bytes,
            keep_lines,
        })
    }

    fn log_line(&self, message: &str) {
        let line = format!("{} {message}\n", now_iso());
        if self.dry_run {
            print!("[dry-run] {line}");
            return;
        }
        self.rotate_if_needed();
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            Ok(mut file) => {
                if let Err(e) = file.write_all(line.as_bytes()) {
                    eprintln!("watchdog: log write failed {}: {e}", self.path.display());
                }
            }
            Err(e) => eprintln!("watchdog: log open failed {}: {e}", self.path.display()),
        }
    }

    fn rotate_if_needed(&self) {
        let metadata = match fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(_) => return,
        };
        if metadata.len() <= self.max_bytes {
            return;
        }
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(_) => return,
        };
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(self.keep_lines);
        let mut content = lines[start..].join("\n");
        if !lines.is_empty() {
            content.push('\n');
        }
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "watchdog.log".to_string());
        for attempt in 0..64u32 {
            let tmp = parent.join(format!("{name}.tmp.{}-{attempt}", std::process::id()));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).mode(0o600);
            match options.open(&tmp) {
                Ok(mut file) => {
                    let ok = file
                        .write_all(content.as_bytes())
                        .and_then(|_| file.sync_all())
                        .is_ok();
                    drop(file);
                    if ok && fs::rename(&tmp, &self.path).is_ok() {
                        return;
                    }
                    let _ = fs::remove_file(&tmp);
                    return;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return,
            }
        }
    }
}

fn curl_code(args: &[&str]) -> String {
    let output = Command::new("curl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(out) => {
            let code = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if code.is_empty() {
                "000".to_string()
            } else {
                code
            }
        }
        Err(_) => "000".to_string(),
    }
}

struct Watcher {
    host: String,
    dry_run: bool,
    recovery_seconds: u64,
    interval_ms: u64,
}

impl Watcher {
    fn code(&self, url: &str) -> String {
        curl_code(&[
            "-q",
            "--noproxy",
            "*",
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "3",
            url,
        ])
    }

    fn code_host(&self, url: &str, host: &str) -> String {
        let header = format!("Host: {host}");
        curl_code(&[
            "-q",
            "--noproxy",
            "*",
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "3",
            "-H",
            &header,
            url,
        ])
    }

    fn healthy(&self) -> bool {
        self.code("http://127.0.0.1:14180/ping") == "200"
            && self.code("http://127.0.0.1:14181/ping") == "200"
            && self.code("http://127.0.0.1:14182/ping") == "200"
            && self.code("http://127.0.0.1:14111/.well-known/openid-configuration") == "200"
            && self.code_host(
                "http://127.0.0.1:14445/",
                &format!("{}:8445", self.host),
            ) == "302"
            && self.code_host("http://127.0.0.1:18890/", &self.host) == "302"
    }

    fn serve_healthy(&self) -> bool {
        let output = Command::new("tailscale")
            .args(["serve", "status", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output();
        let output = match output {
            Ok(output) if output.status.success() => output,
            _ => return false,
        };
        let text = String::from_utf8_lossy(&output.stdout);
        check_serve_json(&text, &self.host).unwrap_or(false)
    }

    fn restore_serve(&self) {
        let targets = [
            ("443", "http://127.0.0.1:18890"),
            ("8443", "http://127.0.0.1:14443"),
            ("8445", "http://127.0.0.1:14445"),
        ];
        for (port, target) in targets {
            let https = format!("--https={port}");
            if self.dry_run {
                println!("[dry-run] tailscale serve --bg {https} {target}");
            } else {
                let _ = Command::new("tailscale")
                    .args(["serve", "--bg", &https, target])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
}

fn run_systemctl_restart(log_path: &Path, xdg: &str, dbus: &str) -> bool {
    let output = Command::new("systemctl")
        .args(["--user", "restart", "dsh-passkey-stack.service"])
        .env("XDG_RUNTIME_DIR", xdg)
        .env("DBUS_SESSION_BUS_ADDRESS", dbus)
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) => {
            if !output.stderr.is_empty() {
                if let Ok(mut file) = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(log_path)
                {
                    let _ = file.write_all(&output.stderr);
                }
            }
            if !output.stdout.is_empty() {
                let _ = std::io::stdout().write_all(&output.stdout);
            }
            output.status.success()
        }
        Err(_) => false,
    }
}

fn capture_user_id() -> String {
    match Command::new("id")
        .arg("-u")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        _ => String::new(),
    }
}

fn main() -> ExitCode {
    let options = match parse_cli() {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(options)) => options,
        Err(message) => {
            eprintln!("watchdog: {message}");
            return ExitCode::from(2);
        }
    };
    let root = match resolve_root(options.root) {
        Ok(root) => root,
        Err(message) => {
            eprintln!("watchdog: {message}");
            return ExitCode::from(1);
        }
    };
    let host = resolve_host(options.host);
    let log_path = resolve_log(options.log, &root);
    let max_bytes = env_u64("PASSKEY_WATCHDOG_LOG_MAX_BYTES", LOG_MAX_BYTES, false);
    let keep_lines = env_u64("PASSKEY_WATCHDOG_LOG_KEEP_LINES", LOG_KEEP_LINES as u64, false) as usize;
    let logger = match Logger::new(log_path, options.dry_run, max_bytes, keep_lines) {
        Ok(logger) => logger,
        Err(message) => {
            eprintln!("watchdog: {message}");
            return ExitCode::from(1);
        }
    };
    let watcher = Watcher {
        host,
        dry_run: options.dry_run,
        recovery_seconds: env_u64("PASSKEY_WATCHDOG_RECOVERY_SECONDS", RECOVERY_SECONDS, false),
        interval_ms: env_u64("PASSKEY_WATCHDOG_INTERVAL_MS", RECOVERY_INTERVAL_MS, true),
    };

    if !watcher.serve_healthy() {
        logger.log_line("SERVE MAPPING missing; restoring");
        watcher.restore_serve();
        if watcher.serve_healthy() {
            logger.log_line("serve mappings restored");
        } else {
            logger.log_line("serve restore FAILED");
        }
    }

    if watcher.healthy() && watcher.serve_healthy() {
        return ExitCode::SUCCESS;
    }

    let unhealthy = format!(
        "UNHEALTHY detected: pings={}/{}/{} idp={} agent={} web={}",
        watcher.code("http://127.0.0.1:14180/ping"),
        watcher.code("http://127.0.0.1:14181/ping"),
        watcher.code("http://127.0.0.1:14182/ping"),
        watcher.code("http://127.0.0.1:14111/.well-known/openid-configuration"),
        watcher.code_host(
            "http://127.0.0.1:14445/",
            &format!("{}:8445", watcher.host),
        ),
        watcher.code_host("http://127.0.0.1:18890/", &watcher.host),
    );
    logger.log_line(&unhealthy);

    if watcher.dry_run {
        logger.log_line("recovery: (dry-run) would run sudo -n /usr/local/sbin/dsh-root-helper restart-stack");
        logger.log_line("recovery: (dry-run) fallback systemctl --user restart dsh-passkey-stack.service");
        logger.log_line(&format!(
            "recovery: (dry-run) would wait up to {}s and re-check health",
            watcher.recovery_seconds
        ));
        return ExitCode::SUCCESS;
    }

    let uid = capture_user_id();
    let xdg = env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| format!("/run/user/{uid}"));
    let dbus = env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| format!("unix:path={xdg}/bus"));

    let helper_ok = Command::new("sudo")
        .args(["-n", ROOT_HELPER, "restart-stack"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if helper_ok {
        logger.log_line("recovery: system unit restart (helper)");
    } else if run_systemctl_restart(&logger.path, &xdg, &dbus) {
        logger.log_line("recovery: user unit restart");
    } else {
        logger.log_line("recovery: unit restart FAILED");
    }

    for i in 1..=watcher.recovery_seconds {
        if watcher.healthy() && watcher.serve_healthy() {
            logger.log_line(&format!("recovered in {i}s"));
            return ExitCode::SUCCESS;
        }
        if watcher.interval_ms > 0 {
            thread::sleep(Duration::from_millis(watcher.interval_ms));
        }
    }
    logger.log_line(&format!(
        "recovery FAILED after {}s",
        watcher.recovery_seconds
    ));
    ExitCode::from(1)
}
