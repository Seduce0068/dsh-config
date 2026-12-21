//! 個人リポジトリの棚卸し（ローカル vs GitHub）。読み取り専用。
//!
//! 出力: `$root/docs/github-inventory-latest.md`（既定 root は
//! `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`）。
//! トークンは stdin 経由で curl に渡し、argv には出さない。
//! `--api-json FILE` で GitHub API 応答をローカルファイルから読み込める。
//! `--dry-run` はレポートを書かず結果のみ表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: github-inventory.rs [options]

Options:
  --root DIR        passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --out PATH        出力レポート（既定: $root/docs/github-inventory-latest.md）
  --env-file PATH   GITHUB_MCP_TOKEN を読むファイル（既定: $HOME/.config/opencode/dsh.env）
  --api-json PATH   GitHub API 応答 JSON をファイルから読む（ネットワーク不使用）
  --dry-run         レポートを書かず結果のみ表示
  -h, --help        このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT  --root の代替
";

const DEFAULT_OUT_SUFFIX: &str = "docs/github-inventory-latest.md";
const DEFAULT_ENV_SUFFIX: &str = ".config/opencode/dsh.env";

struct Options {
    root: Option<PathBuf>,
    out: Option<PathBuf>,
    env_file: Option<PathBuf>,
    api_json: Option<PathBuf>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut out = None;
    let mut env_file = None;
    let mut api_json = None;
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
            "--out" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--out requires PATH".to_string())?;
                if value.is_empty() {
                    return Err("--out requires a non-empty PATH".to_string());
                }
                out = Some(PathBuf::from(value));
            }
            "--env-file" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--env-file requires PATH".to_string())?;
                if value.is_empty() {
                    return Err("--env-file requires a non-empty PATH".to_string());
                }
                env_file = Some(PathBuf::from(value));
            }
            "--api-json" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--api-json requires PATH".to_string())?;
                if value.is_empty() {
                    return Err("--api-json requires a non-empty PATH".to_string());
                }
                api_json = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options {
        root,
        out,
        env_file,
        api_json,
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

fn now_minute() -> String {
    if let Ok(out) = Command::new("date").args(["+%Y-%m-%d %H:%M"]).output() {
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
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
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

    fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Number(value) => value.parse::<i64>().ok(),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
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
            b'[' => self.parse_array(depth),
            b'"' => Ok(Json::String(self.parse_string()?)),
            b't' => {
                self.expect_literal("true")?;
                Ok(Json::Bool(true))
            }
            b'f' => {
                self.expect_literal("false")?;
                Ok(Json::Bool(false))
            }
            b'n' => {
                self.expect_literal("null")?;
                Ok(Json::Null)
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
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
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(format!("expected , or }} at {}", self.pos)),
            }
        }
        Ok(Json::Object(entries))
    }

    fn parse_array(&mut self, depth: usize) -> Result<Json, String> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.parse_value(depth + 1)?);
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
        Ok(Json::Array(items))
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

    fn parse_number(&mut self) -> Result<Json, String> {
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
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid number".to_string())?;
        Ok(Json::Number(text.to_string()))
    }
}

fn run_capture(program: &str, args: &[String], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buffer = Vec::new();
        let mut handle = stdout;
        let _ = handle.read_to_end(&mut buffer);
        buffer
    });
    let start = Instant::now();
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let bytes = reader.join().unwrap_or_default();
    if timed_out {
        None
    } else {
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn git_capture(path: &Path, args: &[&str], timeout: Duration) -> String {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.push("-C".to_string());
    full.push(path.to_string_lossy().into_owned());
    full.extend(args.iter().map(|s| s.to_string()));
    run_capture("git", &full, timeout).unwrap_or_default()
}

fn discover_repos(home: &Path) -> Vec<PathBuf> {
    let bases = vec![
        home.to_path_buf(),
        home.join("ドキュメント/作業用"),
        home.join("ドキュメント/作業用/rustscript"),
        home.join("ドキュメント/作業用/userscript"),
        home.join("ドキュメント/作業用/jarvis"),
        home.join(".config"),
        home.join(".openclaw"),
        home.join(".codex"),
        home.join("repos/Seduce0068"),
        home.join("ドキュメント/作業用/opencode_opencoderust/opencoderust"),
    ];
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    for base in bases {
        if !base.exists() {
            continue;
        }
        let mut first_level: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = fs::read_dir(&base) {
            for entry in entries.flatten() {
                first_level.push(entry.path());
            }
        }
        first_level.sort();
        let mut all: Vec<PathBuf> = Vec::new();
        for path in &first_level {
            all.push(path.clone());
        }
        for path in &first_level {
            if path.is_dir() {
                if let Ok(entries) = fs::read_dir(path) {
                    let mut second: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                    second.sort();
                    all.extend(second);
                }
            }
        }
        for path in all {
            if path.join(".git").exists() {
                let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                if seen.insert(real) {
                    candidates.push(path);
                }
            }
        }
    }
    candidates.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));
    candidates
}

struct GhRepo {
    full_name: String,
    default_branch: String,
    private: bool,
    pushed_at: Option<String>,
    open_issues_count: i64,
}

struct LocalRepo {
    path: String,
    remote: Option<String>,
    branch: String,
    dirty: usize,
    ahead: Option<i64>,
    behind: Option<i64>,
}

fn parse_remote(url: &str) -> Option<String> {
    if !url.contains("github.com") {
        return None;
    }
    let tail = url.split("github.com").last().unwrap_or("");
    let stripped = tail.trim_start_matches(|c| c == ':' || c == '/');
    let remote = stripped.strip_suffix(".git").unwrap_or(stripped);
    if remote.is_empty() {
        None
    } else {
        Some(remote.to_string())
    }
}

fn count_if_digits(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        trimmed.parse::<i64>().ok()
    } else {
        None
    }
}

fn inspect_local(path: &Path) -> LocalRepo {
    let timeout = Duration::from_secs(10);
    let url = git_capture(path, &["remote", "get-url", "origin"], timeout);
    let remote = parse_remote(url.trim());
    let branch = git_capture(path, &["branch", "--show-current"], timeout)
        .trim()
        .to_string();
    let status = git_capture(path, &["status", "--porcelain"], timeout);
    let dirty = status.trim().lines().filter(|line| !line.is_empty()).count();
    let (ahead, behind) = if remote.is_some() {
        let ahead = count_if_digits(&git_capture(
            path,
            &["rev-list", "--count", "@{u}..HEAD"],
            timeout,
        ));
        let behind = count_if_digits(&git_capture(
            path,
            &["rev-list", "--count", "HEAD..@{u}"],
            timeout,
        ));
        (ahead, behind)
    } else {
        (None, None)
    };
    LocalRepo {
        path: path.to_string_lossy().into_owned(),
        remote,
        branch,
        dirty,
        ahead,
        behind,
    }
}

fn parse_gh_repos(json: &Json) -> Result<Vec<GhRepo>, String> {
    let items = json
        .as_array()
        .ok_or_else(|| "GitHub API 応答が配列ではありません".to_string())?;
    let mut repos = Vec::with_capacity(items.len());
    for item in items {
        let full_name = item
            .get("full_name")
            .and_then(Json::as_str)
            .ok_or_else(|| "GitHub API 応答の要素が不正です".to_string())?
            .to_string();
        let default_branch = item
            .get("default_branch")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        let private = item
            .get("private")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let pushed_at = item
            .get("pushed_at")
            .and_then(Json::as_str)
            .map(str::to_string);
        let open_issues_count = item
            .get("open_issues_count")
            .and_then(Json::as_i64)
            .unwrap_or(0);
        repos.push(GhRepo {
            full_name,
            default_branch,
            private,
            pushed_at,
            open_issues_count,
        });
    }
    Ok(repos)
}

fn load_token(env_file: &Path) -> Result<String, String> {
    let content = fs::read_to_string(env_file).unwrap_or_default();
    let mut token = String::new();
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("GITHUB_MCP_TOKEN=") {
            token.extend(
                rest.chars()
                    .filter(|c| *c != '\r' && *c != '\n' && *c != '"'),
            );
        }
    }
    if token.is_empty() {
        Err("GITHUB_MCP_TOKEN が見つかりません".to_string())
    } else {
        Ok(token)
    }
}

fn fetch_gh_api(token: &str) -> Result<String, String> {
    let config = format!(
        "header = \"Authorization: Bearer {token}\"\nheader = \"Accept: application/vnd.github+json\"\nuser-agent = \"dsh-inventory\"\nurl = \"https://api.github.com/user/repos?per_page=100&affiliation=owner&sort=updated\"\n"
    );
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--noproxy",
            "*",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "15",
            "--max-time",
            "60",
            "-fsS",
            "-K",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "GitHub API 失敗".to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(config.as_bytes())
            .map_err(|_| "GitHub API 失敗".to_string())?;
    }
    let output = child
        .wait_with_output()
        .map_err(|_| "GitHub API 失敗".to_string())?;
    if !output.status.success() {
        return Err("GitHub API 失敗".to_string());
    }
    String::from_utf8(output.stdout).map_err(|_| "GitHub API 失敗".to_string())
}

fn build_report(gh_repos: &[GhRepo], locals: &[LocalRepo]) -> String {
    let mut gh_by_name: BTreeMap<&str, &GhRepo> = BTreeMap::new();
    for repo in gh_repos {
        gh_by_name.insert(repo.full_name.as_str(), repo);
    }
    let mut personal: BTreeMap<&str, &GhRepo> = BTreeMap::new();
    for (name, repo) in &gh_by_name {
        if name.starts_with("Seduce0068/") {
            personal.insert(*name, *repo);
        }
    }
    let mut local_by_remote: BTreeMap<&str, &LocalRepo> = BTreeMap::new();
    for repo in locals {
        if let Some(remote) = repo.remote.as_deref() {
            if !remote.is_empty() {
                local_by_remote.insert(remote, repo);
            }
        }
    }

    let mut lines: Vec<String> = Vec::new();
    let now = now_minute();
    lines.push(format!("# GitHub 個人リポジトリ棚卸し（{now}）\n"));
    lines.push(format!(
        "- GitHub側リポジトリ: **{}件**（オーナー所有）",
        personal.len()
    ));
    lines.push(format!(
        "- ローカルで検出したGitリポジトリ: **{}件**",
        locals.len()
    ));
    lines.push(String::new());

    lines.push("## 1. 要対応（ローカルに未コミット変更）\n".to_string());
    lines.push("| ローカルパス | ブランチ | 未コミット | GitHub | 状態 |".to_string());
    lines.push("|---|---|---|---|---|".to_string());
    let mut dirty_rows: Vec<&LocalRepo> = locals.iter().filter(|r| r.dirty > 0).collect();
    dirty_rows.sort_by(|a, b| b.dirty.cmp(&a.dirty));
    for repo in &dirty_rows {
        let remote_state = match repo.remote.as_deref() {
            Some(remote) if personal.contains_key(remote) => "連携あり".to_string(),
            Some(_) => "第三者".to_string(),
            None => "**リモートなし**".to_string(),
        };
        let branch = if repo.branch.is_empty() {
            "-"
        } else {
            repo.branch.as_str()
        };
        let status = if repo.ahead.unwrap_or(0) != 0 {
            "要push"
        } else {
            "バックアップ対象"
        };
        lines.push(format!(
            "| `{}` | {branch} | **{}** | {remote_state} | {status} |",
            repo.path, repo.dirty
        ));
    }
    if dirty_rows.is_empty() {
        lines.push("| （なし） | | | | |".to_string());
    }
    lines.push(String::new());

    lines.push("## 2. 未pushコミット（ローカルが進んでいる）\n".to_string());
    let ahead_rows: Vec<&LocalRepo> = locals
        .iter()
        .filter(|r| {
            r.ahead.unwrap_or(0) > 0
                && r.remote
                    .as_deref()
                    .map(|remote| personal.contains_key(remote))
                    .unwrap_or(false)
        })
        .collect();
    if !ahead_rows.is_empty() {
        lines.push("| ローカルパス | ブランチ | 未push |".to_string());
        lines.push("|---|---|---|".to_string());
        for repo in &ahead_rows {
            lines.push(format!(
                "| `{}` | {} | {} |",
                repo.path,
                repo.branch,
                repo.ahead.unwrap_or(0)
            ));
        }
    } else {
        lines.push("- なし（個人リポジトリはすべて同期済み）".to_string());
    }
    lines.push(String::new());

    lines.push("## 3. GitHubにあるがローカル未clone\n".to_string());
    let missing: Vec<&str> = personal
        .keys()
        .copied()
        .filter(|name| !local_by_remote.contains_key(name))
        .collect();
    if !missing.is_empty() {
        for name in &missing {
            let repo = personal[name];
            lines.push(format!(
                "- `{name}`（default: {}, private={}）",
                repo.default_branch,
                if repo.private { "True" } else { "False" }
            ));
        }
    } else {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    lines.push("## 4. ローカルのみ（GitHubリモートなし）\n".to_string());
    let no_remote: Vec<&LocalRepo> = locals.iter().filter(|r| r.remote.is_none()).collect();
    if !no_remote.is_empty() {
        for repo in &no_remote {
            let branch = if repo.branch.is_empty() {
                "-"
            } else {
                repo.branch.as_str()
            };
            lines.push(format!(
                "- `{}`（{branch}, 未コミット {}）",
                repo.path, repo.dirty
            ));
        }
    } else {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    let mut duplicates: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for repo in locals {
        if let Some(remote) = repo.remote.as_deref() {
            if remote.starts_with("Seduce0068/") {
                duplicates.entry(remote).or_default().push(repo.path.as_str());
            }
        }
    }
    lines.push("## 5. 重複クローン（同一個人リモートの複数ローカル）\n".to_string());
    let duplicate_groups: Vec<(&str, &Vec<&str>)> = duplicates
        .iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(remote, paths)| (*remote, paths))
        .collect();
    if !duplicate_groups.is_empty() {
        for (remote, paths) in duplicate_groups {
            let joined = paths
                .iter()
                .map(|path| format!("`{path}`"))
                .collect::<Vec<_>>()
                .join(" / ");
            lines.push(format!("- `{remote}`: {joined}"));
        }
    } else {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    lines.push("## 6. GitHub未確認のリモート（PATの選択範囲外/改名/削除の可能性）\n".to_string());
    let broken: Vec<&LocalRepo> = locals
        .iter()
        .filter(|r| {
            r.remote
                .as_deref()
                .map(|remote| {
                    remote.starts_with("Seduce0068/") && !gh_by_name.contains_key(remote)
                })
                .unwrap_or(false)
        })
        .collect();
    if !broken.is_empty() {
        for repo in &broken {
            let remote = repo.remote.as_deref().unwrap_or("");
            lines.push(format!(
                "- `{}` → `{remote}`（APIから見えない: PAT対象外か改名/削除）",
                repo.path
            ));
        }
    } else {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    lines.push("## 7. 個人リポジトリ一覧（GitHub）\n".to_string());
    lines.push("| リポジトリ | default | private | 最終push | open issues |".to_string());
    lines.push("|---|---|---|---|---|".to_string());
    for (name, repo) in &personal {
        let pushed = repo
            .pushed_at
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or("-");
        let pushed: String = pushed.chars().take(10).collect();
        lines.push(format!(
            "| `{name}` | {} | {} | {pushed} | {} |",
            repo.default_branch,
            if repo.private { "True" } else { "False" },
            repo.open_issues_count
        ));
    }
    lines.push(String::new());

    lines.push("## 8. 第三者clone（参考・管理対象外）\n".to_string());
    let mut third: Vec<&LocalRepo> = locals
        .iter()
        .filter(|r| {
            r.remote
                .as_deref()
                .map(|remote| !remote.is_empty() && !personal.contains_key(remote))
                .unwrap_or(false)
        })
        .collect();
    third.sort_by(|a, b| a.path.cmp(&b.path));
    for repo in third {
        let mut extra: Vec<String> = Vec::new();
        if repo.behind.unwrap_or(0) > 0 {
            extra.push(format!("遅れ{}", repo.behind.unwrap_or(0)));
        }
        if repo.dirty > 0 {
            extra.push(format!("変更{}", repo.dirty));
        }
        let extra_text = if extra.is_empty() {
            String::new()
        } else {
            extra.join(" / ")
        };
        let remote = repo.remote.as_deref().unwrap_or("");
        lines.push(format!(
            "- `{}` ({remote}){extra_text}",
            repo.path
        ));
    }
    lines.push(String::new());
    lines.push(
        "_読み取り専用の自動レポート。ローカルリポジトリの状態とGitHub APIの突合結果。_"
            .to_string(),
    );
    format!("{}\n", lines.join("\n"))
}

fn run(options: Options) -> Result<(), String> {
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_string())?;
    let root = resolve_root(options.root)?;
    let out_path = options
        .out
        .unwrap_or_else(|| root.join(DEFAULT_OUT_SUFFIX));
    let response = if let Some(api_json) = options.api_json {
        fs::read_to_string(&api_json)
            .map_err(|e| format!("GitHub API 応答の読み込みに失敗 {}: {e}", api_json.display()))?
    } else {
        let env_file = options
            .env_file
            .unwrap_or_else(|| home.join(DEFAULT_ENV_SUFFIX));
        let token = load_token(&env_file)?;
        let response = fetch_gh_api(&token)?;
        drop(token);
        response
    };
    let json = JsonParser::parse(&response)
        .map_err(|e| format!("GitHub API 応答の解析に失敗: {e}"))?;
    let gh_repos = parse_gh_repos(&json)?;
    let candidates = discover_repos(&home);
    let locals: Vec<LocalRepo> = candidates.iter().map(|p| inspect_local(p)).collect();
    let report = build_report(&gh_repos, &locals);
    let dirty_count = locals.iter().filter(|r| r.dirty > 0).count();
    let mut gh_names: BTreeSet<&str> = BTreeSet::new();
    for repo in &gh_repos {
        if repo.full_name.starts_with("Seduce0068/") {
            gh_names.insert(repo.full_name.as_str());
        }
    }
    let local_remotes: BTreeSet<&str> = locals
        .iter()
        .filter_map(|r| r.remote.as_deref())
        .filter(|remote| !remote.is_empty())
        .collect();
    let personal: BTreeSet<&str> = gh_names
        .iter()
        .copied()
        .filter(|name| name.starts_with("Seduce0068/"))
        .collect();
    let ahead_count = locals
        .iter()
        .filter(|r| {
            r.ahead.unwrap_or(0) > 0
                && r.remote
                    .as_deref()
                    .map(|remote| personal.contains(remote))
                    .unwrap_or(false)
        })
        .count();
    let missing_count = personal
        .iter()
        .filter(|name| !local_remotes.contains(**name))
        .count();
    if options.dry_run {
        println!("  [dry-run] report not written: {}", out_path.display());
    } else {
        fs::write(&out_path, report)
            .map_err(|e| format!("report write failed {}: {e}", out_path.display()))?;
        println!("  作成: {}", out_path.display());
    }
    println!(
        "  要対応(未コミット): {dirty_count}件 / 未push: {ahead_count}件 / 未clone: {missing_count}件"
    );
    Ok(())
}

fn main() -> ExitCode {
    let options = match parse_cli() {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(options)) => options,
        Err(message) => {
            eprintln!("github-inventory: {message}");
            return ExitCode::from(2);
        }
    };
    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}
