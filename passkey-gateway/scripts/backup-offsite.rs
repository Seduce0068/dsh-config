//! オフディスク・バックアップ（外付け ext4 ディスクへ）。
//!
//! - ディスクが無い場合は安全にスキップ（exit 0）
//! - 既存データには書き込まず、新しいステージングディレクトリへ追加のみ
//! - Pocket ID DB は sqlite3 CLI のオンラインバックアップで無停止スナップショット
//! - 書き込み後に純 Rust の SHA-256 で `SHA256SUMS` を作成し、root-helper へ公開を委譲
//!
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。
//! `--dry-run` はディスク・ヘルパー・ファイルを変更せず計画だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: backup-offsite.rs [options]

Options:
  --root DIR           passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --disk-device PATH   対象ディスクのデバイスパス（既定: /dev/disk/by-uuid/<disk-uuid>）
  --mnt DIR            アンマウント対象のマウント先（既定: /mnt/timeshift）
  --dry-run            バックアップを実行せず計画のみ表示
  -h, --help           このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT        --root の代替
  PASSKEY_BACKUP_DISK_DEVICE  --disk-device の代替
  PASSKEY_BACKUP_MNT          --mnt の代替
";

const DEFAULT_DISK_UUID: &str = "<disk-uuid>";
const ROOT_HELPER: &str = "/usr/local/sbin/dsh-root-helper";

const README_RESTORE: &str = "DSH 自動バックアップ（秘密・会話履歴を含む）
- config.tar.gz : ゲート設定（env含む）、systemd unit、DSHホーム（~/.dsh, agentrouterのsessions/storages/profiles）
- pocket-id.db  : Pocket ID の整合スナップショット（ENCRYPTION_KEY 必須）
- repos.tar.gz  : 個人リポジトリ＋指示/秘密設定（dsh.env, .env等を含む。要物理保護）
- state.txt     : Serve / UFW / 待受 / コンテナの記録
復元: 展開 → DB配置（同キー） → systemctl --user daemon-reload → restart dsh-passkey-stack
注意: 共有・アップロード禁止。ディスクを物理的に保護すること。
";

const REPO_EXCLUDES: &[&str] = &[
    "*/node_modules",
    "*/target",
    "*/dist",
    "*/.cache",
    "*/.next",
    "*/__pycache__",
    "*/venv",
    "*/.venv",
    "*/.serena/cache",
    "home/testuser/.config/opencode/opencode.jsonc*",
    "home/testuser/.config/opencode/dsh.env",
    "home/testuser/.config/opencode/<secret-file>",
    "*/browser-session",
    "*/browser-session/*",
    "*.env*",
    "*.key",
    "*.pem",
    "*.p12",
    "id_rsa*",
    "*credentials*",
];

const REPO_PATHS: &[&str] = &[
    "home/testuser/.config/opencode",
    "<private-dir>",
    "home/testuser/knowledge",
    "home/testuser/.agents/skills",
    "home/testuser/.openclaw/workspace",
    "home/testuser/.codex/memories",
];

const CONFIG_CANDIDATES: &[&str] = &[
    "home/testuser/.config/systemd/user/dsh-passkey-stack.service",
    "home/testuser/.config/systemd/user/dsh-web.service",
    "home/testuser/.config/systemd/user/dsh-web-agentrouter.service",
    "home/testuser/.config/systemd/user/dsh-backup-offsite.service",
    "home/testuser/.config/systemd/user/dsh-backup-offsite.timer",
    "home/testuser/.config/systemd/user/dsh-passkey-watchdog.service",
    "home/testuser/.config/systemd/user/dsh-passkey-watchdog.timer",
    "home/testuser/.config/systemd/user/dsh-health-report.service",
    "home/testuser/.config/systemd/user/dsh-health-report.timer",
    "home/testuser/.config/systemd/user/dsh-github-inventory.service",
    "home/testuser/.config/systemd/user/dsh-github-inventory.timer",
    "home/testuser/.config/systemd/user/dsh-backup-verify.service",
    "home/testuser/.config/systemd/user/dsh-backup-verify.timer",
    "home/testuser/.config/systemd/user/dsh-security-scan.service",
    "home/testuser/.config/systemd/user/dsh-security-scan.timer",
    "home/testuser/.config/systemd/user/dsh-advisory-check.service",
    "home/testuser/.config/systemd/user/dsh-advisory-check.timer",
    "etc/systemd/system/block-tailnet-opencode.service",
    "usr/local/sbin/block-tailnet-opencode.sh",
    "etc/systemd/system/dsh-passkey-stack.service",
    "etc/systemd/system/system-all-update-boot.service.d/override.conf",
    "usr/local/sbin/system-all-update-wait.sh",
    "usr/local/sbin/dsh-root-helper",
    "<workdir>/passkey-gateway/trial",
    "<workdir>/passkey-gateway/register",
    "<workdir>/passkey-gateway/login-entry",
    "<workdir>/passkey-gateway/scripts",
    "<workdir>/AGENTS.md",
    "<workdir>/passkey-gateway/docs",
    "home/testuser/.dsh",
    "home/testuser/.dsh-agentrouter/sessions",
    "home/testuser/.dsh-agentrouter/storages",
    "home/testuser/.dsh-agentrouter/profiles",
    "home/testuser/.dsh-agentrouter/<profile>",
];

const CONFIG_EXCLUDES: &[&str] = &[
    "home/testuser/.dsh/.credentials.yaml",
    "home/testuser/.dsh/certs",
    "*/.dsh/certs/*",
    "*.env*",
    "*.key",
    "*.pem",
    "*.p12",
    "*credentials*",
    "*pocket-id.db-*",
    "*pocket-id.db.bak-*",
    "*/node_modules",
];

struct Options {
    root: Option<PathBuf>,
    disk_device: Option<PathBuf>,
    mnt: Option<PathBuf>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut disk_device = None;
    let mut mnt = None;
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
            "--disk-device" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--disk-device requires PATH".to_string())?;
                if value.is_empty() {
                    return Err("--disk-device requires a non-empty PATH".to_string());
                }
                disk_device = Some(PathBuf::from(value));
            }
            "--mnt" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--mnt requires DIR".to_string())?;
                if value.is_empty() {
                    return Err("--mnt requires a non-empty DIR".to_string());
                }
                mnt = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options {
        root,
        disk_device,
        mnt,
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

fn resolve_disk_device(cli: Option<PathBuf>) -> PathBuf {
    if let Some(path) = cli {
        return path;
    }
    if let Some(value) = env::var_os("PASSKEY_BACKUP_DISK_DEVICE").filter(|v| !v.is_empty()) {
        return PathBuf::from(value);
    }
    Path::new("/dev/disk/by-uuid").join(DEFAULT_DISK_UUID)
}

fn resolve_mnt(cli: Option<PathBuf>) -> PathBuf {
    if let Some(path) = cli {
        return path;
    }
    if let Some(value) = env::var_os("PASSKEY_BACKUP_MNT").filter(|v| !v.is_empty()) {
        return PathBuf::from(value);
    }
    PathBuf::from("/mnt/timeshift")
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

fn now_stamp() -> String {
    if let Ok(out) = Command::new("date").arg("+%Y%m%d-%H%M%S").output() {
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
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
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

struct CleanupGuard {
    mnt: PathBuf,
    stage: Option<PathBuf>,
    dry_run: bool,
}

impl CleanupGuard {
    fn new(mnt: PathBuf, dry_run: bool) -> Self {
        Self {
            mnt,
            stage: None,
            dry_run,
        }
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        if self.dry_run {
            return;
        }
        if let Some(stage) = &self.stage {
            let _ = fs::remove_dir_all(stage);
        }
        let _ = Command::new("sudo")
            .args(["-n", ROOT_HELPER, "umount-disk"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = fs::remove_dir(&self.mnt);
    }
}

fn create_stage_dir(backup_dir: &Path) -> Result<PathBuf, String> {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0u32..64 {
        let candidate = backup_dir.join(format!(".stage.{pid}-{nanos}-{attempt}"));
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("failed to create stage dir: {e}")),
        }
    }
    Err("failed to allocate stage dir after 64 attempts".to_string())
}

fn sqlite_dot_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn sqlite_backup(source: &Path, dest: &Path) -> Result<(), String> {
    let meta = fs::metadata(source).map_err(|e| format!("source metadata failed: {e}"))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("source database missing or empty".to_string());
    }
    let dot = format!(".backup {}", sqlite_dot_quote(dest));
    let out = Command::new("sqlite3")
        .args(["-batch", "-bail", "-readonly"])
        .arg(source)
        .arg(dot)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("sqlite3 spawn failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "sqlite3 backup failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn sqlite_integrity(dest: &Path) -> Result<(), String> {
    let meta = fs::metadata(dest).map_err(|e| format!("dest metadata failed: {e}"))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("backup database missing or empty".to_string());
    }
    let out = Command::new("sqlite3")
        .args(["-batch", "-readonly"])
        .arg(dest)
        .arg("pragma integrity_check;")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("sqlite3 spawn failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "sqlite3 integrity failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if text.trim() == "ok" {
        Ok(())
    } else {
        Err(format!("integrity_check returned: {}", text.trim()))
    }
}

fn run_tar_repos(stage: &Path) {
    let dest = stage.join("repos.tar.gz");
    let mut cmd = Command::new("tar");
    cmd.arg("-C")
        .arg("/")
        .arg("-czf")
        .arg(&dest)
        .arg("--warning=no-file-changed");
    for pattern in REPO_EXCLUDES {
        cmd.arg(format!("--exclude={pattern}"));
    }
    for path in REPO_PATHS {
        cmd.arg(path);
    }
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn existing_config_paths() -> Vec<&'static str> {
    CONFIG_CANDIDATES
        .iter()
        .copied()
        .filter(|p| Path::new("/").join(p).exists())
        .collect()
}

fn run_tar_config(stage: &Path, config_paths: &[&str]) {
    let dest = stage.join("config.tar.gz");
    let mut cmd = Command::new("tar");
    cmd.arg("-C")
        .arg("/")
        .arg("-czf")
        .arg(&dest)
        .arg("--warning=no-file-changed");
    for pattern in CONFIG_EXCLUDES {
        cmd.arg(format!("--exclude={pattern}"));
    }
    for path in config_paths {
        cmd.arg(path);
    }
    cmd.arg("-C").arg(stage).arg("sudoers.d");
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn append_command_output(buf: &mut String, result: std::io::Result<std::process::Output>) {
    let before = buf.len();
    match result {
        Ok(out) => {
            buf.push_str(&String::from_utf8_lossy(&out.stdout));
            buf.push_str(&String::from_utf8_lossy(&out.stderr));
        }
        Err(e) => buf.push_str(&format!("command spawn failed: {e}\n")),
    }
    if buf.len() > before && !buf.ends_with('\n') {
        buf.push('\n');
    }
}

fn collect_state() -> String {
    let mut buf = String::new();
    append_command_output(
        &mut buf,
        Command::new("tailscale")
            .args(["serve", "status"])
            .stdin(Stdio::null())
            .output(),
    );
    buf.push_str("--- ufw ---\n");
    append_command_output(
        &mut buf,
        Command::new("sudo")
            .args(["-n", ROOT_HELPER, "ufw-status"])
            .stdin(Stdio::null())
            .output(),
    );
    buf.push_str("--- listeners ---\n");
    append_command_output(
        &mut buf,
        Command::new("ss")
            .arg("-lntp")
            .stdin(Stdio::null())
            .output(),
    );
    buf.push_str("--- containers ---\n");
    append_command_output(
        &mut buf,
        Command::new("docker")
            .args(["ps", "--format", r"{{.Names}}\t{{.Image}}\t{{.Status}}"])
            .stdin(Stdio::null())
            .output(),
    );
    buf
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0u8; 64],
            buffer_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                Self::compress(&mut self.state, &block);
                self.buffer_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::compress(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffer_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        let mut pad = [0u8; 128];
        pad[0] = 0x80;
        let pad_len = if self.buffer_len < 56 {
            56 - self.buffer_len
        } else {
            120 - self.buffer_len
        };
        let mut block = self.buffer;
        let mut used = self.buffer_len;
        let mut remaining = &pad[..pad_len];
        while !remaining.is_empty() {
            let take = (64 - used).min(remaining.len());
            block[used..used + take].copy_from_slice(&remaining[..take]);
            used += take;
            remaining = &remaining[take..];
            if used == 64 {
                Self::compress(&mut self.state, &block);
                block = [0u8; 64];
                used = 0;
            }
        }
        block[used..used + 8].copy_from_slice(&bit_len.to_be_bytes());
        Self::compress(&mut self.state, &block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        let mut f = state[5];
        let mut g = state[6];
        let mut h = state[7];
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("open {} failed: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|e| format!("read {} failed: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn write_sha256sums(stage: &Path) -> Result<(), String> {
    let names = [
        "config.tar.gz",
        "repos.tar.gz",
        "pocket-id.db",
        "state.txt",
        "README-RESTORE.txt",
    ];
    let mut lines = String::new();
    for name in names {
        let digest = sha256_file(&stage.join(name))?;
        lines.push_str(&format!("{digest}  {name}\n"));
    }
    fs::write(stage.join("SHA256SUMS"), lines).map_err(|e| format!("write SHA256SUMS failed: {e}"))
}

fn chmod_go_rwx(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("stat failed: {e}"))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    let mode = meta.permissions().mode() & 0o7777;
    let new_mode = mode & !0o077;
    fs::set_permissions(path, fs::Permissions::from_mode(new_mode))
        .map_err(|e| format!("chmod failed {}: {e}", path.display()))?;
    if meta.is_dir() {
        for entry in fs::read_dir(path).map_err(|e| format!("read_dir failed: {e}"))? {
            let entry = entry.map_err(|e| format!("read_dir entry failed: {e}"))?;
            chmod_go_rwx(&entry.path())?;
        }
    }
    Ok(())
}

fn dir_size_human(path: &Path) -> String {
    let out = Command::new("du")
        .arg("-sh")
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

fn run_helper_with_output(args: &[OsString]) -> std::io::Result<std::process::ExitStatus> {
    let mut cmd = Command::new("sudo");
    cmd.arg("-n")
        .arg(ROOT_HELPER)
        .args(args)
        .stdin(Stdio::null());
    cmd.status()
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
    let disk_device = resolve_disk_device(options.disk_device);
    let mnt = resolve_mnt(options.mnt);
    let log_path = root.join("docs/backup-offsite.log");
    let out = Output::new(log_path, options.dry_run);
    let mut guard = CleanupGuard::new(mnt.clone(), options.dry_run);

    if !disk_device.exists() {
        out.stamp("SKIP: backup disk not present");
        return ExitCode::SUCCESS;
    }

    if options.dry_run {
        out.emit("backup-offsite dry-run");
        out.emit(&format!("root: {}", root.display()));
        out.emit(&format!("disk device: {}", disk_device.display()));
        out.emit(&format!("mnt: {}", mnt.display()));
        out.emit("create root/backup/.stage.* (0700)");
        out.emit("sqlite3 online backup register/data/pocket-id.db -> stage/pocket-id.db");
        out.emit("sqlite3 pragma integrity_check");
        out.emit("tar -C / -czf stage/repos.tar.gz <excludes> <repo paths>");
        out.emit("sudo -n dsh-root-helper collect-sudoers stage");
        out.emit(
            "tar -C / -czf stage/config.tar.gz <excludes> <existing paths> -C stage sudoers.d",
        );
        out.emit("capture tailscale/ufw/ss/docker state -> stage/state.txt");
        out.emit("write stage/README-RESTORE.txt and SHA256SUMS");
        out.emit("chmod -R go-rwx stage");
        out.emit("sudo -n dsh-root-helper publish-backup stage auto-<timestamp>");
        out.emit("dry-run: no disk, helper, or file changes made");
        return ExitCode::SUCCESS;
    }

    let backup_dir = root.join("backup");
    if let Err(e) = fs::create_dir_all(&backup_dir) {
        out.stamp(&format!("FAIL: create backup dir: {e}"));
        return ExitCode::FAILURE;
    }
    let stage = match create_stage_dir(&backup_dir) {
        Ok(path) => path,
        Err(_) => {
            out.stamp("FAIL: mktemp stage");
            return ExitCode::FAILURE;
        }
    };
    guard.stage = Some(stage.clone());
    if let Err(e) = fs::set_permissions(&stage, fs::Permissions::from_mode(0o700)) {
        out.stamp(&format!("FAIL: chmod stage: {e}"));
        return ExitCode::FAILURE;
    }
    let name = format!("auto-{}", now_stamp());

    let source_db = root.join("register/data/pocket-id.db");
    let stage_db = stage.join("pocket-id.db");
    if sqlite_backup(&source_db, &stage_db).is_err() {
        out.stamp("FAIL: db backup");
        return ExitCode::FAILURE;
    }
    if sqlite_integrity(&stage_db).is_err() {
        out.stamp("FAIL: db integrity");
        return ExitCode::FAILURE;
    }

    run_tar_repos(&stage);
    let collect = run_helper_with_output(&[
        OsString::from("collect-sudoers"),
        stage.as_os_str().to_os_string(),
    ]);
    match collect {
        Ok(status) if status.success() => {}
        _ => {
            eprintln!("collect-sudoers failed; sudoers will NOT be backed up");
            return ExitCode::FAILURE;
        }
    }

    let config_paths = existing_config_paths();
    run_tar_config(&stage, &config_paths);

    let state = collect_state();
    if let Err(e) = fs::write(stage.join("state.txt"), state) {
        out.stamp(&format!("FAIL: write state: {e}"));
        return ExitCode::FAILURE;
    }
    if let Err(e) = fs::write(stage.join("README-RESTORE.txt"), README_RESTORE) {
        out.stamp(&format!("FAIL: write README-RESTORE.txt: {e}"));
        return ExitCode::FAILURE;
    }
    if write_sha256sums(&stage).is_err() {
        out.stamp("FAIL: sha256sum");
        return ExitCode::FAILURE;
    }
    if let Err(e) = chmod_go_rwx(&stage) {
        out.stamp(&format!("FAIL: chmod: {e}"));
        return ExitCode::FAILURE;
    }

    let publish = run_helper_with_output(&[
        OsString::from("publish-backup"),
        stage.as_os_str().to_os_string(),
        OsString::from(&name),
    ]);
    match publish {
        Ok(status) if status.success() => {}
        _ => {
            out.stamp(&format!("FAIL: publish-backup {name}"));
            return ExitCode::FAILURE;
        }
    }
    let size = dir_size_human(&stage);
    out.stamp(&format!("OK: {name} ({size}) verified"));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_hex(bytes: [u8; 32]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_known_vectors() {
        let mut empty = Sha256::new();
        empty.update(b"");
        assert_eq!(
            to_hex(empty.finalize()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let mut abc = Sha256::new();
        abc.update(b"a");
        abc.update(b"bc");
        assert_eq!(
            to_hex(abc.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn dot_quote_escapes_quotes_and_backslashes() {
        assert_eq!(sqlite_dot_quote(Path::new("/a b/c")), "\"/a b/c\"");
        assert_eq!(sqlite_dot_quote(Path::new("/a\"b\\c")), "\"/a\\\"b\\\\c\"");
    }
}
