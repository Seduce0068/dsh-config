//! 全ローカル Git リポジトリの .gitignore / 秘匿ファイル / 大ファイル監査（読み取り専用）。
//!
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。
//! 出力は原著と同じく `docs/gitignore-audit-2026-11-09.md`。
//! `--dry-run` はレポートファイルを書かず結果だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: gitignore-audit.rs [options]

Options:
  --root DIR     passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --out PATH     出力レポート（既定: $root/docs/gitignore-audit-2026-11-09.md）
  --dry-run      レポートを書かず結果のみ表示
  -h, --help     このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT  --root の代替
";

const DEFAULT_OUT_SUFFIX: &str = "docs/gitignore-audit-2026-11-09.md";

struct Options {
    root: Option<PathBuf>,
    out: Option<PathBuf>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut out = None;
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
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options { root, out, dry_run }))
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
        home.join("ドキュメント/作業用/opencode_opencoderust/opencoderust"),
        home.join(".config"),
        home.join(".openclaw"),
        home.join(".codex"),
        home.join("repos/Seduce0068"),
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

fn is_sensitive(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    let lower = base.to_ascii_lowercase();
    if lower == ".env" || (lower.starts_with(".env.") && lower.len() > 5) {
        return true;
    }
    if matches!(
        lower.as_str(),
        ".npmrc"
            | ".pypirc"
            | ".netrc"
            | "credentials"
            | "credentials.json"
            | "secret"
            | "secrets"
            | "secret.json"
            | "secret.yml"
            | "secret.yaml"
            | "secrets.json"
            | "secrets.yml"
            | "secrets.yaml"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
    ) {
        return true;
    }
    [
        ".pem", ".key", ".p12", ".pfx", ".jks", ".kdbx", ".token", ".secret",
    ]
    .iter()
    .any(|extension| lower.ends_with(extension))
}

fn is_build_artifact(path: &str) -> bool {
    const SEGMENTS: [&str; 12] = [
        "target",
        "node_modules",
        "dist",
        "build",
        "out",
        ".venv",
        "venv",
        "__pycache__",
        ".pytest_cache",
        ".next",
        ".turbo",
        ".cache",
    ];
    path.split('/')
        .any(|segment| SEGMENTS.contains(&segment))
}

fn find_prefix_run(
    bytes: &[u8],
    prefix: &[u8],
    min_len: usize,
    allowed: fn(u8) -> bool,
) -> bool {
    if prefix.is_empty() || bytes.len() < prefix.len() + min_len {
        return false;
    }
    for start in 0..=bytes.len() - prefix.len() {
        if &bytes[start..start + prefix.len()] == prefix {
            let mut count = 0usize;
            for &byte in &bytes[start + prefix.len()..] {
                if allowed(byte) {
                    count += 1;
                    if count >= min_len {
                        return true;
                    }
                } else {
                    break;
                }
            }
        }
    }
    false
}

fn is_alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn is_alnum_or_underscore(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_digit_or_upper(byte: u8) -> bool {
    byte.is_ascii_digit() || byte.is_ascii_uppercase()
}

fn is_xox_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-'
}

fn contains_secret(text: &str) -> bool {
    let bytes = text.as_bytes();
    if find_prefix_run(bytes, b"ghp_", 30, is_alnum) {
        return true;
    }
    if find_prefix_run(bytes, b"github_pat_", 20, is_alnum_or_underscore) {
        return true;
    }
    if find_prefix_run(bytes, b"sk-", 20, is_alnum) {
        return true;
    }
    if find_prefix_run(bytes, b"AKIA", 16, is_digit_or_upper) {
        return true;
    }
    for (start, window) in bytes.windows(3).enumerate() {
        if window != b"xox" || bytes.len() <= start + 4 {
            continue;
        }
        if b"baprs".contains(&bytes[start + 3]) && bytes[start + 4] == b'-' {
            let mut count = 0usize;
            for &byte in &bytes[start + 5..] {
                if is_xox_char(byte) {
                    count += 1;
                    if count >= 10 {
                        return true;
                    }
                } else {
                    break;
                }
            }
        }
    }
    let needle = b"-----BEGIN ";
    for (start, window) in bytes.windows(needle.len()).enumerate() {
        if window != needle {
            continue;
        }
        let rest = &bytes[start + needle.len()..];
        if let Some(rel) = rest
            .windows(b"PRIVATE KEY-----".len())
            .position(|window| window == b"PRIVATE KEY-----")
        {
            if rest[..rel]
                .iter()
                .all(|&b| b.is_ascii_uppercase() || b == b' ')
            {
                return true;
            }
        }
    }
    false
}

struct Row {
    path: String,
    remote: String,
    gi: bool,
    gi_count: usize,
    tracked: usize,
    tracked_sens: Vec<String>,
    n_sens: usize,
    tracked_build: Vec<String>,
    n_build: usize,
    untracked_sens: Vec<String>,
    n_untracked_sens: usize,
    big: Vec<(String, u64)>,
    leaked: Vec<String>,
}

fn git_lines(path: &Path, args: &[&str]) -> Vec<String> {
    git_capture(path, args, Duration::from_secs(20))
        .trim()
        .lines()
        .map(|line| line.to_string())
        .collect()
}

fn audit_repo(path: &Path, home: &Path) -> Row {
    let path_str = path.to_string_lossy().into_owned();
    let home_prefix = format!(
        "{}/",
        home.to_string_lossy().trim_end_matches('/')
    );
    let name = path_str.replace(&home_prefix, "");
    let gi_path = path.join(".gitignore");
    let (gi, gi_count) = if gi_path.exists() {
        match fs::read(&gi_path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let count = text
                    .lines()
                    .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
                    .count();
                (count > 0, count)
            }
            Err(_) => (false, 0),
        }
    } else {
        (false, 0)
    };
    let tracked = git_lines(path, &["ls-files"]);
    let mut tracked_sens: Vec<String> = tracked
        .iter()
        .filter(|f| is_sensitive(f))
        .cloned()
        .collect();
    let n_sens = tracked_sens.len();
    tracked_sens.truncate(5);
    let mut tracked_build: Vec<String> = tracked
        .iter()
        .filter(|f| is_build_artifact(f))
        .cloned()
        .collect();
    let n_build = tracked_build.len();
    tracked_build.truncate(5);
    let mut untracked_sens: Vec<String> =
        git_lines(path, &["ls-files", "--others", "--exclude-standard"])
            .into_iter()
            .filter(|f| is_sensitive(f))
            .collect();
    let n_untracked_sens = untracked_sens.len();
    untracked_sens.truncate(5);
    let mut big: Vec<(String, u64)> = Vec::new();
    let tree = git_capture(
        path,
        &["ls-tree", "-r", "-l", "HEAD"],
        Duration::from_secs(20),
    );
    for line in tree.lines() {
        let (head, file) = match line.split_once('\t') {
            Some(parts) => parts,
            None => continue,
        };
        let fields: Vec<&str> = head.split_whitespace().collect();
        if fields.len() < 4 {
            continue;
        }
        if let Ok(size) = fields[3].parse::<u64>() {
            if size > 1_048_576 {
                big.push((file.to_string(), size));
            }
        }
    }
    big.sort_by(|a, b| b.1.cmp(&a.1));
    big.truncate(3);

    let mut leaked: Vec<String> = Vec::new();
    for file in tracked.iter().take(400) {
        let fp = path.join(file);
        let meta = match fs::metadata(&fp) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if !meta.is_file() || meta.len() > 524_288 {
            continue;
        }
        let bytes = match fs::read(&fp) {
            Ok(bytes) => bytes,
            Err(_) => continue,
        };
        let text = String::from_utf8_lossy(&bytes);
        if contains_secret(&text) {
            leaked.push(file.clone());
            if leaked.len() >= 5 {
                break;
            }
        }
    }

    Row {
        path: name,
        remote: git_capture(path, &["remote", "get-url", "origin"], Duration::from_secs(20)).trim().to_string(),
        gi,
        gi_count,
        tracked: tracked.len(),
        tracked_sens,
        n_sens,
        tracked_build,
        n_build,
        untracked_sens,
        n_untracked_sens,
        big,
        leaked,
    }
}

fn build_report(rows: &[Row], glob_excl: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let now = now_minute();
    lines.push(format!("# .gitignore 監査レポート（{now}）\n"));
    lines.push(format!("- ローカルGitリポジトリ: **{}件**", rows.len()));
    let excludes = if glob_excl.is_empty() {
        "(未設定)"
    } else {
        glob_excl
    };
    lines.push(format!(
        "- グローバル core.excludesFile: `{excludes}`"
    ));
    let missing = rows.iter().filter(|r| !r.gi).count();
    lines.push(format!("- `.gitignore` なし: **{missing}件**"));
    lines.push(String::new());

    lines.push("## 1. 重大（追跡されている秘匿系ファイル）\n".to_string());
    let crit: Vec<&Row> = rows
        .iter()
        .filter(|r| r.n_sens > 0 || !r.leaked.is_empty())
        .collect();
    if !crit.is_empty() {
        lines.push("| リポジトリ | 追跡秘匿ファイル | 検出（値そのものは記録しない） |".to_string());
        lines.push("|---|---|---|".to_string());
        for row in &crit {
            let tracked_sens = if row.tracked_sens.is_empty() {
                "-".to_string()
            } else {
                row.tracked_sens
                    .iter()
                    .map(|x| format!("`{x}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let leaked = if row.leaked.is_empty() {
                "-".to_string()
            } else {
                row.leaked
                    .iter()
                    .map(|x| format!("`{x}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            lines.push(format!("| `{}` | {tracked_sens} | {leaked} |", row.path));
        }
    } else {
        lines.push("- なし（追跡されている秘匿ファイル・秘匿値は検出されず）".to_string());
    }
    lines.push(String::new());

    lines.push("## 2. 警告（未追跡だがignoreされていない秘匿ファイル）\n".to_string());
    let warn: Vec<&Row> = rows
        .iter()
        .filter(|r| r.n_untracked_sens > 0)
        .collect();
    if !warn.is_empty() {
        for row in &warn {
            let items = row
                .untracked_sens
                .iter()
                .map(|x| format!("`{x}`"))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!(
                "- `{}`: {items} → `.gitignore` 追加推奨",
                row.path
            ));
        }
    } else {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    lines.push("## 3. ビルド成果物が追跡されているリポジトリ\n".to_string());
    let build_rows: Vec<&Row> = rows.iter().filter(|r| r.n_build > 0).collect();
    if !build_rows.is_empty() {
        for row in &build_rows {
            let examples = row
                .tracked_build
                .iter()
                .map(|x| format!("`{x}`"))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!(
                "- `{}`: {}件（例: {examples}）",
                row.path, row.n_build
            ));
        }
    } else {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    lines.push("## 4. 巨大ファイル（追跡・>1MiB）\n".to_string());
    let big_rows: Vec<&Row> = rows.iter().filter(|r| !r.big.is_empty()).collect();
    if !big_rows.is_empty() {
        for row in &big_rows {
            let examples = row
                .big
                .iter()
                .map(|(file, size)| format!("`{file}` ({}KiB)", size / 1024))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("- `{}`: {examples}", row.path));
        }
    } else {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    lines.push("## 5. .gitignoreがないリポジトリ\n".to_string());
    for row in rows {
        if !row.gi {
            let remote = if row.remote.is_empty() {
                "なし"
            } else {
                &row.remote
            };
            lines.push(format!(
                "- `{}`（追跡{}件, remote={remote}）",
                row.path, row.tracked
            ));
        }
    }
    if missing == 0 {
        lines.push("- なし".to_string());
    }
    lines.push(String::new());

    lines.push("## 6. リポジトリ別 概要\n".to_string());
    lines.push("| リポジトリ | .gitignore | 行数 | 追跡 | 追跡秘匿 | 追跡ビルド | 未ignore秘匿 |".to_string());
    lines.push("|---|---|---|---|---|---|---|".to_string());
    let mut sorted: Vec<&Row> = rows.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    for row in sorted {
        let mark = if row.gi { "✓" } else { "**✗**" };
        lines.push(format!(
            "| `{}` | {mark} | {} | {} | {} | {} | {} |",
            row.path, row.gi_count, row.tracked, row.n_sens, row.n_build, row.n_untracked_sens
        ));
    }
    format!("{}\n", lines.join("\n"))
}

fn main() -> ExitCode {
    let options = match parse_cli() {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(options)) => options,
        Err(message) => {
            eprintln!("gitignore-audit: {message}");
            return ExitCode::from(2);
        }
    };
    let root = match resolve_root(options.root) {
        Ok(root) => root,
        Err(message) => {
            eprintln!("gitignore-audit: {message}");
            return ExitCode::from(1);
        }
    };
    let out_path = options
        .out
        .unwrap_or_else(|| root.join(DEFAULT_OUT_SUFFIX));
    let home = match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => {
            eprintln!("gitignore-audit: HOME is not set");
            return ExitCode::from(1);
        }
    };
    let candidates = discover_repos(&home);
    let rows: Vec<Row> = candidates.iter().map(|p| audit_repo(p, &home)).collect();
    let glob_excl = run_capture(
        "git",
        &[
            "config".to_string(),
            "--global".to_string(),
            "core.excludesFile".to_string(),
        ],
        Duration::from_secs(20),
    )
    .unwrap_or_default()
    .trim()
    .to_string();
    let content = build_report(&rows, &glob_excl);
    let missing = rows.iter().filter(|r| !r.gi).count();
    let critical = rows
        .iter()
        .filter(|r| r.n_sens > 0 || !r.leaked.is_empty())
        .count();
    let warn = rows.iter().filter(|r| r.n_untracked_sens > 0).count();
    if options.dry_run {
        println!("  report: {} (dry-run; not written)", out_path.display());
    } else {
        if let Err(e) = fs::write(&out_path, content) {
            eprintln!("gitignore-audit: report write failed {}: {e}", out_path.display());
            return ExitCode::from(1);
        }
        println!("  report: {}", out_path.display());
    }
    println!(
        "  repos={} missing_gitignore={} critical={} warn={}",
        rows.len(),
        missing,
        critical,
        warn
    );
    ExitCode::SUCCESS
}
