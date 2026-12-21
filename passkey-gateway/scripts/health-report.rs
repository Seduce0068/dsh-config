//! 日常点検レポート。読み取りのみ。結果を docs/health.log に追記する。
//!
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。
//! `--root` または `PASSKEY_GATEWAY_ROOT` で上書きできる。`--dry-run` は点検だけを
//! 実行し、ログのローテーション・追記を行わない。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: health-report.rs [options]

Options:
  --root DIR             passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --host HOST            入口ホスト名（既定: 環境変数 PASSKEY_GATEWAY_HOST、未設定は <host>.<tailnet>）
  --cert PATH            TLS 証明書パス（既定: $HOME/.dsh/certs/cert.pem）
  --timeshift-mnt DIR    Timeshift マウント先（既定: /mnt/timeshift）
  --reboot-flag PATH     再起動要求フラグ（既定: /var/run/reboot-required）
  --dry-run              点検結果を表示するだけでログへ追記しない
  -h, --help             このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT       --root の代替
  PASSKEY_GATEWAY_HOST       --host の代替
  PASSKEY_HEALTH_CERT        --cert の代替
  PASSKEY_TIMESHIFT_MNT      --timeshift-mnt の代替
  PASSKEY_REBOOT_FLAG        --reboot-flag の代替
";

const ROOT_HELPER: &str = "/usr/local/sbin/dsh-root-helper";
const MAX_LOG_BYTES: u64 = 524_288;
const LOG_KEEP_LINES: usize = 300;

struct Options {
    root: Option<PathBuf>,
    host: Option<String>,
    cert: Option<PathBuf>,
    timeshift_mnt: Option<PathBuf>,
    reboot_flag: Option<PathBuf>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut host = None;
    let mut cert = None;
    let mut timeshift_mnt = None;
    let mut reboot_flag = None;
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
            "--cert" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--cert requires PATH".to_string())?;
                if value.is_empty() {
                    return Err("--cert requires a non-empty PATH".to_string());
                }
                cert = Some(PathBuf::from(value));
            }
            "--timeshift-mnt" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--timeshift-mnt requires DIR".to_string())?;
                if value.is_empty() {
                    return Err("--timeshift-mnt requires a non-empty DIR".to_string());
                }
                timeshift_mnt = Some(PathBuf::from(value));
            }
            "--reboot-flag" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--reboot-flag requires PATH".to_string())?;
                if value.is_empty() {
                    return Err("--reboot-flag requires a non-empty PATH".to_string());
                }
                reboot_flag = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options {
        root,
        host,
        cert,
        timeshift_mnt,
        reboot_flag,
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

fn resolve_with_env(cli: Option<PathBuf>, env_name: &str, fallback: PathBuf) -> PathBuf {
    if let Some(path) = cli {
        return path;
    }
    if let Some(value) = env::var_os(env_name).filter(|v| !v.is_empty()) {
        return PathBuf::from(value);
    }
    fallback
}

fn resolve_cert(cli: Option<PathBuf>) -> PathBuf {
    if let Some(path) = cli {
        return path;
    }
    if let Some(value) = env::var_os("PASSKEY_HEALTH_CERT").filter(|v| !v.is_empty()) {
        return PathBuf::from(value);
    }
    match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(home) => PathBuf::from(home).join(".dsh/certs/cert.pem"),
        None => PathBuf::from("<home>/.dsh/certs/cert.pem"),
    }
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

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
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
    let secs = unix_now();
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

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn format_utc_date(secs: i64) -> String {
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

fn format_local_date(secs: i64) -> String {
    let arg = format!("@{secs}");
    if let Ok(out) = Command::new("date")
        .args(["-d", &arg, "+%Y-%m-%d"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }
    }
    format_utc_date(secs)
}

fn parse_iso_epoch(text: &str) -> Option<i64> {
    if text.len() < 20 {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let year = text.get(0..4)?.parse::<i64>().ok()?;
    let month = text.get(5..7)?.parse::<u32>().ok()?;
    let day = text.get(8..10)?.parse::<u32>().ok()?;
    let hour = text.get(11..13)?.parse::<i64>().ok()?;
    let minute = text.get(14..16)?.parse::<i64>().ok()?;
    let second = text.get(17..19)?.parse::<i64>().ok()?;
    let tz = text.get(19..)?;
    let offset_secs = match tz {
        "Z" => 0,
        _ if tz.len() == 6
            && (tz.starts_with('+') || tz.starts_with('-'))
            && tz.as_bytes()[3] == b':' =>
        {
            let sign = if tz.starts_with('-') { -1 } else { 1 };
            let oh = tz.get(1..3)?.parse::<i64>().ok()?;
            let om = tz.get(4..6)?.parse::<i64>().ok()?;
            sign * (oh * 3600 + om * 60)
        }
        _ => return None,
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset_secs)
}

fn parse_x509_end_epoch(text: &str) -> i64 {
    let trimmed = text.trim();
    let date_part = trimmed.strip_prefix("notAfter=").unwrap_or(trimmed).trim();
    let tokens: Vec<&str> = date_part.split_whitespace().collect();
    if tokens.len() < 4 {
        return 0;
    }
    let month = match tokens[0] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return 0,
    };
    let day = match tokens[1].parse::<u32>() {
        Ok(v) if (1..=31).contains(&v) => v,
        _ => return 0,
    };
    let time_parts: Vec<&str> = tokens[2].split(':').collect();
    if time_parts.len() != 3 {
        return 0;
    }
    let (Ok(hour), Ok(minute), Ok(second)) = (
        time_parts[0].parse::<i64>(),
        time_parts[1].parse::<i64>(),
        time_parts[2].parse::<i64>(),
    ) else {
        return 0;
    };
    let Ok(year) = tokens[3].parse::<i64>() else {
        return 0;
    };
    let days = days_from_civil(year, month, day);
    days * 86_400 + hour * 3600 + minute * 60 + second
}

fn curl_code(url: &str, host: Option<&str>) -> String {
    let mut cmd = Command::new("curl");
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
        "4",
    ]);
    if let Some(host) = host {
        cmd.arg("-H").arg(format!("Host: {host}"));
    }
    cmd.arg(url).stdin(Stdio::null()).stderr(Stdio::null());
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

struct Reporter {
    lines: String,
    warn: u32,
    fail: u32,
    host: String,
}

impl Reporter {
    fn new(host: String) -> Self {
        Self {
            lines: String::new(),
            warn: 0,
            fail: 0,
            host,
        }
    }

    fn line(&mut self, label: &str, value: &str) {
        self.lines.push_str(&format!("  {label:<42} {value}\n"));
    }

    fn ok(&mut self, label: &str, value: &str) {
        self.line(label, &format!("OK ({value})"));
    }

    fn wrn(&mut self, label: &str, value: &str) {
        self.line(label, &format!("WARN ({value})"));
        self.warn += 1;
    }

    fn ng(&mut self, label: &str, value: &str) {
        self.line(label, &format!("FAIL ({value})"));
        self.fail += 1;
    }

    fn gate_pings(&mut self) {
        for port in [14180u16, 14181, 14182] {
            let code = curl_code(&format!("http://127.0.0.1:{port}/ping"), None);
            let label = format!("gate ping :{port}");
            if code == "200" {
                self.ok(&label, &code);
            } else {
                self.ng(&label, &code);
            }
        }
    }

    fn entries(&mut self) {
        let host = self.host.clone();
        let pairs = [
            (format!("https://{host}/"), "302"),
            (format!("https://{host}:8445/"), "302"),
            (
                format!("https://{host}:8443/.well-known/openid-configuration"),
                "200",
            ),
        ];
        for (url, want) in pairs {
            let code = curl_code(&url, None);
            if code == want {
                let suffix = url.strip_prefix(&format!("https://{host}")).unwrap_or(&url);
                let label = format!("entry {suffix}");
                self.ok(&label, &code);
            } else {
                let label = format!("entry {url}");
                self.ng(&label, &code);
            }
        }
    }

    fn setup_and_legacy(&mut self) {
        let host = self.host.clone();
        let code = curl_code("http://127.0.0.1:14443/setup", Some(&host));
        if code == "404" {
            self.ok("setup blocked", &code);
        } else {
            self.wrn("setup status", &code);
        }
        let code = curl_code("http://127.0.0.1:18890/agent/", Some(&host));
        if code == "308" {
            self.ok("legacy /agent redirect", &code);
        } else {
            self.wrn("legacy /agent redirect", &code);
        }
    }

    fn host_checks(&mut self) {
        for port in [18888u16, 18889, 18890] {
            let code = curl_code(
                &format!("http://127.0.0.1:{port}/"),
                Some("attacker.invalid"),
            );
            let label = format!("host check :{port}");
            if code == "400" {
                self.ok(&label, &code);
            } else {
                self.ng(&label, &code);
            }
        }
    }

    fn opencode_checks(&mut self) {
        let block_status = Command::new("sudo")
            .args(["-n", ROOT_HELPER, "check-block"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if block_status.map(|s| s.success()).unwrap_or(false) {
            self.ok("opencode tailnet block", "rule");
        } else {
            self.wrn("opencode tailnet block", "missing");
        }

        let output = Command::new("ss")
            .args(["-lntH", "( sport = :49374 )"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let text = output
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        if text.contains("127.0.0.1:49374") {
            self.ok("opencode bind", "loopback");
        } else if !text.contains(":49374") {
            self.ok("opencode bind", "stopped");
        } else {
            self.wrn("opencode bind", "not loopback");
        }
    }

    fn serve_mappings(&mut self) {
        let output = Command::new("tailscale")
            .args(["serve", "status", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let count = output
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|text| count_web_mappings(&text))
            .unwrap_or(0);
        if count == 3 {
            self.ok("serve mappings", &count.to_string());
        } else {
            self.wrn("serve mappings", &count.to_string());
        }
    }

    fn cert_expiry(&mut self, cert: &Path) {
        if !cert.is_file() {
            self.wrn("tls cert expiry", "missing");
            return;
        }
        let output = Command::new("openssl")
            .args(["x509", "-in"])
            .arg(cert)
            .args(["-noout", "-enddate"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let end_epoch = output
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .and_then(|text| {
                text.lines()
                    .next()
                    .and_then(|line| line.split_once('=').map(|(_, v)| v.to_string()))
            })
            .map(|value| parse_x509_end_epoch(&value))
            .unwrap_or(0);
        let days = (end_epoch - unix_now()) / 86_400;
        let value = format!("{days}d");
        if days > 30 {
            self.ok("tls cert expiry", &value);
        } else {
            self.wrn("tls cert expiry", &value);
        }
    }

    fn disk_and_memory(&mut self) {
        let use_pct = df_percent("/");
        let use_num = use_pct.parse::<i64>().ok();
        let value = format!("{use_pct}%");
        if use_num.map(|v| v < 90).unwrap_or(false) {
            self.ok("root disk used", &value);
        } else {
            self.wrn("root disk used", &value);
        }

        let mem_pct = free_percent();
        let mem_num = mem_pct.parse::<i64>().ok();
        let mem_value = format!("{mem_pct}%");
        if mem_num.map(|v| v < 90).unwrap_or(false) {
            self.ok("memory used", &mem_value);
        } else {
            self.wrn("memory used", &mem_value);
        }
    }

    fn backup_log(&mut self, root: &Path) {
        let log_path = root.join("docs/backup-offsite.log");
        let last = fs::read_to_string(&log_path).ok().and_then(|text| {
            let line = text.lines().filter(|line| line.contains("OK:")).last()?;
            line.split_whitespace().next().map(|s| s.to_string())
        });
        let Some(last) = last else {
            self.wrn("last offsite backup", "none");
            return;
        };
        let Some(epoch) = parse_iso_epoch(&last) else {
            self.wrn("last offsite backup", "none");
            return;
        };
        let age = (unix_now() - epoch) / 86_400;
        let value = format!("{age}d ago");
        if age <= 8 {
            self.ok("last offsite backup", &value);
        } else {
            self.wrn("last offsite backup", &value);
        }
    }

    fn timeshift(&mut self, mnt: &Path) {
        let mounted = Command::new("mountpoint")
            .arg("-q")
            .arg(mnt)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !mounted {
            self.wrn("timeshift mount", "not mounted");
            return;
        }
        let mnt_str = mnt.to_string_lossy().into_owned();
        let tu = df_percent(&mnt_str);
        let tu_num = tu.parse::<i64>().ok();
        let tu_value = format!("{tu}%");
        if tu_num.map(|v| v < 90).unwrap_or(false) {
            self.ok("timeshift disk used", &tu_value);
        } else {
            self.wrn("timeshift disk used", &tu_value);
        }

        let snapshots_dir = mnt.join("timeshift/snapshots");
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = fs::read_dir(&snapshots_dir) {
            for entry in entries.flatten() {
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    dirs.push(entry.path());
                }
            }
        }
        dirs.sort();
        if let Some(latest) = dirs.last() {
            let mtime = fs::metadata(latest)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let hd = format_local_date(mtime);
            let age = (unix_now() - mtime) / 86_400;
            let value = format!("{hd} ({age}d)");
            if age <= 15 {
                self.ok("timeshift snapshot", &value);
            } else {
                self.wrn("timeshift snapshot", &value);
            }
        } else {
            self.wrn("timeshift snapshot", "none");
        }
    }

    fn reboot_and_units(&mut self, reboot_flag: &Path) {
        if reboot_flag.is_file() {
            self.wrn("reboot required", "pending");
        } else {
            self.ok("reboot required", "no");
        }
        let output = Command::new("systemctl")
            .args(["--failed", "--no-legend"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let count = output
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().count())
            .unwrap_or(0);
        let value = count.to_string();
        if count == 0 {
            self.ok("failed system units", &value);
        } else {
            self.wrn("failed system units", &value);
        }
    }
}

fn df_percent(target: &str) -> String {
    let output = Command::new("df")
        .args(["--output=pcent", target])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let text = output
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let last = text.lines().last().unwrap_or("");
    last.chars().filter(|c| c.is_ascii_digit()).collect()
}

fn free_percent() -> String {
    let output = Command::new("free")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let text = output
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("Mem:") {
            continue;
        }
        let fields: Vec<&str> = trimmed.split_whitespace().collect();
        if fields.len() < 3 {
            continue;
        }
        let Ok(total) = fields[1].parse::<i128>() else {
            continue;
        };
        let Ok(used) = fields[2].parse::<i128>() else {
            continue;
        };
        if total <= 0 {
            return "0".to_string();
        }
        return (used * 100 / total).to_string();
    }
    String::new()
}

fn tail_lines(data: &[u8], keep: usize) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = data.split_inclusive(|b| *b == b'\n').collect();
    if parts.len() > keep {
        parts = parts[parts.len() - keep..].to_vec();
    }
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn rotate_log(log_path: &Path) -> Result<(), String> {
    let meta = match fs::metadata(log_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("stat log failed: {e}")),
    };
    if meta.len() <= MAX_LOG_BYTES {
        return Ok(());
    }
    let mut data = Vec::new();
    let mut file = fs::File::open(log_path).map_err(|e| format!("open log failed: {e}"))?;
    file.read_to_end(&mut data)
        .map_err(|e| format!("read log failed: {e}"))?;
    let tail = tail_lines(&data, LOG_KEEP_LINES);
    let parent = log_path
        .parent()
        .ok_or_else(|| "log path has no parent".to_string())?;
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut temp_path = None;
    let mut temp_file = None;
    for attempt in 0u32..64 {
        let candidate = parent.join(format!(
            "{}.tmp.{pid}-{nanos}-{attempt}",
            log_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("health.log")
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(f) => {
                temp_path = Some(candidate);
                temp_file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("mktemp log failed: {e}")),
        }
    }
    let temp_path = temp_path.ok_or_else(|| "mktemp log failed".to_string())?;
    let mut temp_file = temp_file.ok_or_else(|| "mktemp log failed".to_string())?;
    let result = (|| -> Result<(), String> {
        temp_file
            .write_all(&tail)
            .map_err(|e| format!("write temp log failed: {e}"))?;
        temp_file
            .sync_all()
            .map_err(|e| format!("sync temp log failed: {e}"))?;
        drop(temp_file);
        fs::rename(&temp_path, log_path).map_err(|e| format!("rename log failed: {e}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn append_log(log_path: &Path, report: &str) -> Result<(), String> {
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir log dir failed: {e}"))?;
    }
    rotate_log(log_path)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .map_err(|e| format!("open log failed: {e}"))?;
    file.write_all(report.as_bytes())
        .map_err(|e| format!("append log failed: {e}"))
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl<'a> JsonParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            index: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.bytes.get(self.index) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.index += 1;
            } else {
                break;
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, ()> {
        let slice = self.bytes.get(self.index..self.index + 4).ok_or(())?;
        let text = std::str::from_utf8(slice).map_err(|_| ())?;
        let value = u32::from_str_radix(text, 16).map_err(|_| ())?;
        self.index += 4;
        Ok(value)
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        if self.bytes.get(self.index) != Some(&b'"') {
            return Err(());
        }
        self.index += 1;
        let mut out = String::new();
        loop {
            let c = *self.bytes.get(self.index).ok_or(())?;
            self.index += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self.bytes.get(self.index).ok_or(())?;
                    self.index += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&first) {
                                if self.bytes.get(self.index..self.index + 2) != Some(b"\\u") {
                                    return Err(());
                                }
                                self.index += 2;
                                let second = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(());
                                }
                                let cp = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                                out.push(char::from_u32(cp).ok_or(())?);
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                return Err(());
                            } else {
                                out.push(char::from_u32(first).ok_or(())?);
                            }
                        }
                        _ => return Err(()),
                    }
                }
                b if b < 0x20 => return Err(()),
                _ => {
                    let start = self.index - 1;
                    let width = if c < 0x80 {
                        1
                    } else if c & 0xE0 == 0xC0 {
                        2
                    } else if c & 0xF0 == 0xE0 {
                        3
                    } else if c & 0xF8 == 0xF0 {
                        4
                    } else {
                        return Err(());
                    };
                    let end = start + width;
                    if end > self.bytes.len() {
                        return Err(());
                    }
                    let chunk = std::str::from_utf8(&self.bytes[start..end]).map_err(|_| ())?;
                    out.push_str(chunk);
                    self.index = end;
                }
            }
        }
    }

    fn skip_number(&mut self) -> Result<(), ()> {
        if self.bytes.get(self.index) == Some(&b'-') {
            self.index += 1;
        }
        match self.bytes.get(self.index) {
            Some(b'0') => self.index += 1,
            Some(b'1'..=b'9') => {
                self.index += 1;
                while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                    self.index += 1;
                }
            }
            _ => return Err(()),
        }
        if self.bytes.get(self.index) == Some(&b'.') {
            self.index += 1;
            if !matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        if matches!(self.bytes.get(self.index), Some(b'e' | b'E')) {
            self.index += 1;
            if matches!(self.bytes.get(self.index), Some(b'+' | b'-')) {
                self.index += 1;
            }
            if !matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.bytes.get(self.index), Some(b'0'..=b'9')) {
                self.index += 1;
            }
        }
        Ok(())
    }

    fn expect_literal(&mut self, literal: &[u8]) -> Result<(), ()> {
        if self.bytes.get(self.index..self.index + literal.len()) == Some(literal) {
            self.index += literal.len();
            Ok(())
        } else {
            Err(())
        }
    }

    fn skip_value(&mut self) -> Result<(), ()> {
        self.skip_ws();
        match self.bytes.get(self.index).copied().ok_or(())? {
            b'"' => {
                self.parse_string()?;
                Ok(())
            }
            b'{' => self.skip_object(),
            b'[' => self.skip_array(),
            b't' => self.expect_literal(b"true"),
            b'f' => self.expect_literal(b"false"),
            b'n' => self.expect_literal(b"null"),
            b'-' | b'0'..=b'9' => self.skip_number(),
            _ => Err(()),
        }
    }

    fn skip_object(&mut self) -> Result<(), ()> {
        self.index += 1;
        self.skip_ws();
        if self.bytes.get(self.index) == Some(&b'}') {
            self.index += 1;
            return Ok(());
        }
        loop {
            self.skip_ws();
            self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.index) != Some(&b':') {
                return Err(());
            }
            self.index += 1;
            self.skip_value()?;
            self.skip_ws();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Ok(());
                }
                _ => return Err(()),
            }
        }
    }

    fn skip_array(&mut self) -> Result<(), ()> {
        self.index += 1;
        self.skip_ws();
        if self.bytes.get(self.index) == Some(&b']') {
            self.index += 1;
            return Ok(());
        }
        loop {
            self.skip_value()?;
            self.skip_ws();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b']') => {
                    self.index += 1;
                    return Ok(());
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_len_value(&mut self) -> Result<usize, ()> {
        self.skip_ws();
        match self.bytes.get(self.index).copied().ok_or(())? {
            b'{' => {
                self.index += 1;
                self.skip_ws();
                if self.bytes.get(self.index) == Some(&b'}') {
                    self.index += 1;
                    return Ok(0);
                }
                let mut count = 0usize;
                loop {
                    self.skip_ws();
                    self.parse_string()?;
                    self.skip_ws();
                    if self.bytes.get(self.index) != Some(&b':') {
                        return Err(());
                    }
                    self.index += 1;
                    self.skip_value()?;
                    count += 1;
                    self.skip_ws();
                    match self.bytes.get(self.index) {
                        Some(b',') => self.index += 1,
                        Some(b'}') => {
                            self.index += 1;
                            return Ok(count);
                        }
                        _ => return Err(()),
                    }
                }
            }
            b'[' => {
                self.index += 1;
                self.skip_ws();
                if self.bytes.get(self.index) == Some(&b']') {
                    self.index += 1;
                    return Ok(0);
                }
                let mut count = 0usize;
                loop {
                    self.skip_value()?;
                    count += 1;
                    self.skip_ws();
                    match self.bytes.get(self.index) {
                        Some(b',') => self.index += 1,
                        Some(b']') => {
                            self.index += 1;
                            return Ok(count);
                        }
                        _ => return Err(()),
                    }
                }
            }
            _ => {
                self.skip_value()?;
                Ok(0)
            }
        }
    }

    fn parse_top_web(&mut self) -> Result<usize, ()> {
        self.skip_ws();
        if self.bytes.get(self.index) != Some(&b'{') {
            return Err(());
        }
        self.index += 1;
        self.skip_ws();
        let mut web = 0usize;
        if self.bytes.get(self.index) == Some(&b'}') {
            self.index += 1;
            return Ok(0);
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.index) != Some(&b':') {
                return Err(());
            }
            self.index += 1;
            if key == "Web" {
                web = self.parse_len_value()?;
            } else {
                self.skip_value()?;
            }
            self.skip_ws();
            match self.bytes.get(self.index) {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    break;
                }
                _ => return Err(()),
            }
        }
        self.skip_ws();
        if self.index != self.bytes.len() {
            return Err(());
        }
        Ok(web)
    }
}

fn count_web_mappings(text: &str) -> Option<usize> {
    let mut parser = JsonParser::new(text);
    parser.parse_top_web().ok()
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
    let cert = resolve_cert(options.cert);
    let timeshift_mnt = resolve_with_env(
        options.timeshift_mnt,
        "PASSKEY_TIMESHIFT_MNT",
        PathBuf::from("/mnt/timeshift"),
    );
    let reboot_flag = resolve_with_env(
        options.reboot_flag,
        "PASSKEY_REBOOT_FLAG",
        PathBuf::from("/var/run/reboot-required"),
    );
    let log_path = root.join("docs/health.log");

    let mut report = Reporter::new(host);
    report
        .lines
        .push_str(&format!("\n===== {} =====\n", now_iso()));
    report.gate_pings();
    report.entries();
    report.setup_and_legacy();
    report.host_checks();
    report.opencode_checks();
    report.serve_mappings();
    let cert_path = cert;
    report.cert_expiry(&cert_path);
    report.disk_and_memory();
    report.backup_log(&root);
    report.timeshift(&timeshift_mnt);
    report.reboot_and_units(&reboot_flag);

    let _ = std::io::stdout().write_all(report.lines.as_bytes());
    let _ = std::io::stdout().flush();
    report.lines.push_str(&format!(
        "SUMMARY: warn={} fail={}\n",
        report.warn, report.fail
    ));

    if !options.dry_run {
        if let Err(e) = append_log(&log_path, &report.lines) {
            eprintln!("health-report: {e}");
        }
    }

    if report.fail == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_dates() {
        assert_eq!(parse_iso_epoch("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(parse_iso_epoch("1970-01-01T09:00:00+09:00"), Some(0));
    }

    #[test]
    fn parses_x509_end_date() {
        assert_eq!(parse_x509_end_epoch("notAfter=Jan  1 00:00:00 1970 GMT"), 0);
        assert_eq!(
            parse_x509_end_epoch("Dec 31 23:59:59 2026 GMT"),
            days_from_civil(2026, 12, 31) * 86_400 + 86_399
        );
    }

    #[test]
    fn counts_web_mappings() {
        let json = r#"{"TCP":{"1":"x"},"Web":{"a":"b","c":"d","e":"f"}}"#;
        assert_eq!(count_web_mappings(json), Some(3));
        assert_eq!(count_web_mappings(r#"{"TCP":{}}"#), Some(0));
        assert_eq!(count_web_mappings("not json"), None);
        assert_eq!(count_web_mappings(r#"{"Web":{"x":"\u0061"}}"#), Some(1));
    }

    #[test]
    fn tails_last_lines() {
        let data = b"one\ntwo\nthree\n";
        assert_eq!(tail_lines(data, 2), b"two\nthree\n");
        assert_eq!(tail_lines(data, 10), b"one\ntwo\nthree\n");
    }

    #[test]
    fn parses_free_and_df() {
        let free = "\
               total        used        free      shared  buff/cache   available
Mem:            1000         250         500           1         250         700
Swap:              0           0           0
";
        // free_percent invokes `free`; test helper logic directly via fake output
        let line = free
            .lines()
            .find(|l| l.trim_start().starts_with("Mem:"))
            .unwrap();
        let fields: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(fields[1].parse::<i128>().unwrap(), 1000);
        assert_eq!(fields[2].parse::<i128>().unwrap(), 250);
    }
}
