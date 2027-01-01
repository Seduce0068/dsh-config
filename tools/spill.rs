//! dsh-spill: long-output spill-to-disk wrapper (std-only, rust-script).
//!
//! Runs a child command (or filters stdin), buffers stdout/stderr, and when
//! either stream exceeds the line/byte thresholds writes the full output to
//! `<spill-dir>/<timestamp>-<label>.log` and returns only a bounded
//! head/tail excerpt plus exit code and spill path. Below the thresholds the
//! output passes through verbatim and nothing is written. A best-effort
//! cleanup of spill files older than the retention window runs on startup
//! of every invocation.
//!
//! Invocation:
//!   rust-script spill.rs --label LABEL [options] -- COMMAND [ARGS...]
//!   rust-script spill.rs --filter --label LABEL [options] < input
//!   rust-script spill.rs --cleanup-only [--spill-dir DIR]
//!
//! Options:
//!   --label LABEL        Caller-chosen label for the spill filename
//!                        (sanitized to [A-Za-z0-9._-], max 64 chars).
//!   --max-lines N        Line threshold (default 120).
//!   --max-bytes N        Byte threshold and returned-output cap (default 8192).
//!   --head-lines N       Excerpt head lines (default 20).
//!   --tail-lines N       Excerpt tail lines (default 40).
//!   --spill-dir DIR      Spill directory (default $DSH_SPILL_DIR,
//!                        $XDG_CACHE_HOME/dsh-spill, $HOME/.cache/dsh-spill,
//!                        or /tmp/dsh-spill as a last-resort fallback).
//!   --retention-hours N  Cleanup retention (default 24).
//!   --filter             Read stdin as the single (stdout) stream; exit 0.
//!   --cleanup-only       Only run the startup cleanup, then exit 0.
//!   --help               Show usage.
//!
//! Exit codes: run mode propagates the child exit code (128+signal when the
//! child dies by signal, 127 when the command is not found); filter and
//! cleanup modes exit 0 on success; argument errors exit 2.
//!
//! INVARIANT: the returned bytes (stdout excerpt + stderr excerpt + error
//! lines + footer) never exceed --max-bytes when spilling. The spill
//! filename contains only the timestamp and the sanitized caller label --
//! never the command line, which may carry secrets.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DEFAULT_MAX_LINES: usize = 120;
const DEFAULT_MAX_BYTES: usize = 8192;
const DEFAULT_HEAD_LINES: usize = 20;
const DEFAULT_TAIL_LINES: usize = 40;
const DEFAULT_RETENTION_HOURS: u64 = 24;
const DEFAULT_SPILL_DIR: &str = "/tmp/dsh-spill";
const MAX_LABEL_LEN: usize = 64;
const MAX_ERROR_LINES: usize = 10;
const EXCERPT_MARKER: &str = "\n[... middle omitted; full output in spill file ...]\n";

#[derive(Debug, Clone)]
struct Config {
    label: String,
    max_lines: usize,
    max_bytes: usize,
    head_lines: usize,
    tail_lines: usize,
    spill_dir: PathBuf,
    retention_hours: u64,
    filter: bool,
    cleanup_only: bool,
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    if raw == "~" {
        if let Some(home) = home {
            return home.to_path_buf();
        }
    } else if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = home {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

fn default_spill_dir() -> PathBuf {
    if let Some(value) = env::var_os("DSH_SPILL_DIR").filter(|v| !v.is_empty()) {
        return match value.to_str() {
            Some(text) => expand_tilde(text, home_dir().as_deref()),
            None => PathBuf::from(value),
        };
    }
    if let Some(value) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(value).join("dsh-spill");
    }
    if let Some(home) = home_dir() {
        return home.join(".cache").join("dsh-spill");
    }
    PathBuf::from(DEFAULT_SPILL_DIR)
}

impl Default for Config {
    fn default() -> Self {
        Config {
            label: "run".to_string(),
            max_lines: DEFAULT_MAX_LINES,
            max_bytes: DEFAULT_MAX_BYTES,
            head_lines: DEFAULT_HEAD_LINES,
            tail_lines: DEFAULT_TAIL_LINES,
            spill_dir: default_spill_dir(),
            retention_hours: DEFAULT_RETENTION_HOURS,
            filter: false,
            cleanup_only: false,
        }
    }
}

const USAGE: &str = "usage:
  spill --label LABEL [options] -- COMMAND [ARGS...]
  spill --filter --label LABEL [options] < input
  spill --cleanup-only [--spill-dir DIR] [--retention-hours N]

options:
  --label LABEL        spill filename label (sanitized, default \"run\")
  --max-lines N        line threshold (default 120)
  --max-bytes N        byte threshold / returned-output cap (default 8192)
  --head-lines N       excerpt head lines (default 20)
  --tail-lines N       excerpt tail lines (default 40)
  --spill-dir DIR      spill directory (default $DSH_SPILL_DIR,
                       $XDG_CACHE_HOME/dsh-spill, $HOME/.cache/dsh-spill,
                       or /tmp/dsh-spill)
  --retention-hours N  cleanup retention (default 24)
  --filter             filter stdin (single stream) instead of running a command
  --cleanup-only       only delete spill files older than the retention window
  --help               show this help
";

fn parse_usize(flag: &str, value: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .map_err(|_| format!("{flag}: invalid number {value:?}"))
}

fn parse_args(args: &[String]) -> Result<(Config, Vec<String>), String> {
    let mut cfg = Config::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "--" => {
                i += 1;
                break;
            }
            "--help" | "-h" => return Err("help".to_string()),
            "--filter" => cfg.filter = true,
            "--cleanup-only" => cfg.cleanup_only = true,
            "--label" | "--max-lines" | "--max-bytes" | "--head-lines" | "--tail-lines"
            | "--spill-dir" | "--retention-hours" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| format!("{arg}: missing value"))?;
                match arg.as_str() {
                    "--label" => cfg.label = sanitize_label(value),
                    "--max-lines" => cfg.max_lines = parse_usize(arg, value)?,
                    "--max-bytes" => cfg.max_bytes = parse_usize(arg, value)?,
                    "--head-lines" => cfg.head_lines = parse_usize(arg, value)?,
                    "--tail-lines" => cfg.tail_lines = parse_usize(arg, value)?,
                    "--spill-dir" => cfg.spill_dir = expand_tilde(value, home_dir().as_deref()),
                    "--retention-hours" => {
                        cfg.retention_hours = value
                            .parse::<u64>()
                            .map_err(|_| format!("--retention-hours: invalid number {value:?}"))?
                    }
                    _ => unreachable!(),
                }
                i += 1;
            }
            other if other.starts_with("--label=") => {
                cfg.label = sanitize_label(&other["--label=".len()..])
            }
            other if other.starts_with("--spill-dir=") => {
                cfg.spill_dir = expand_tilde(&other["--spill-dir=".len()..], home_dir().as_deref())
            }
            other if other.starts_with("--max-lines=") => {
                cfg.max_lines = parse_usize("--max-lines", &other["--max-lines=".len()..])?
            }
            other if other.starts_with("--max-bytes=") => {
                cfg.max_bytes = parse_usize("--max-bytes", &other["--max-bytes=".len()..])?
            }
            other if other.starts_with("--head-lines=") => {
                cfg.head_lines = parse_usize("--head-lines", &other["--head-lines=".len()..])?
            }
            other if other.starts_with("--tail-lines=") => {
                cfg.tail_lines = parse_usize("--tail-lines", &other["--tail-lines=".len()..])?
            }
            other if other.starts_with("--retention-hours=") => {
                let v = &other["--retention-hours=".len()..];
                cfg.retention_hours = v
                    .parse::<u64>()
                    .map_err(|_| format!("--retention-hours: invalid number {v:?}"))?
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(format!("unknown option {other:?} (see --help)"));
            }
            _ => break,
        }
        i += 1;
    }
    let command: Vec<String> = args[i..].to_vec();
    Ok((cfg, command))
}

/// Keep only [A-Za-z0-9._-]; replace everything else with '-'. The result can
/// never contain a path separator, so the label is safe to embed in a filename.
fn sanitize_label(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(MAX_LABEL_LEN)
        .collect();
    while out.starts_with('.') {
        out.remove(0);
    }
    if out.is_empty() {
        out.push_str("run");
    }
    out
}

fn count_lines(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let newlines = bytes.iter().filter(|b| **b == b'\n').count();
    if bytes[bytes.len() - 1] == b'\n' {
        newlines
    } else {
        newlines + 1
    }
}

fn is_over(lines: usize, bytes: usize, cfg: &Config) -> bool {
    lines > cfg.max_lines || bytes > cfg.max_bytes
}

/// UTC timestamp `YYYYMMDDTHHMMSS` from a Unix epoch second count
/// (Howard Hinnant's civil-from-days algorithm; std has no local-time API).
fn format_timestamp_utc(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let secs_of_day = epoch_secs % 86_400;
    let (hour, minute, second) = (
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60,
    );
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}")
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Best-effort: remove spill files older than the retention window.
/// All errors are ignored; a missing directory is fine.
fn cleanup(spill_dir: &Path, retention_hours: u64) {
    let _ = cleanup_counting(spill_dir, retention_hours);
}

fn cleanup_counting(spill_dir: &Path, retention_hours: u64) -> usize {
    let entries = match fs::read_dir(spill_dir) {
        Ok(e) => e,
        Err(_) => return 0,
    };
    let retention = Duration::from_secs(retention_hours.saturating_mul(3600));
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let is_file = entry
            .file_type()
            .map(|t| t.is_file() || t.is_symlink())
            .unwrap_or(false);
        if !is_file {
            continue;
        }
        if entry.path().extension().and_then(|e| e.to_str()) != Some("log") {
            continue;
        }
        let modified = match fs::symlink_metadata(entry.path()).and_then(|m| m.modified()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if let Ok(age) = now.duration_since(modified) {
            if age > retention && fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

struct SpillInfo {
    path: PathBuf,
}

fn write_spill(
    cfg: &Config,
    exit_desc: &str,
    stdout: &[u8],
    stderr: &[u8],
    stdout_lines: usize,
    stderr_lines: usize,
) -> io::Result<PathBuf> {
    let mut dir_builder = fs::DirBuilder::new();
    dir_builder.recursive(true);
    #[cfg(unix)]
    dir_builder.mode(0o700);
    dir_builder.create(&cfg.spill_dir)?;
    let stamp = format_timestamp_utc(now_epoch_secs());
    let mut last_err: Option<io::Error> = None;
    for attempt in 0..100u32 {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let name = format!("{stamp}-{}{suffix}.log", cfg.label);
        let path = cfg.spill_dir.join(&name);
        let mut open_opts = OpenOptions::new();
        open_opts.write(true).create_new(true);
        #[cfg(unix)]
        open_opts.mode(0o600);
        let mut file = match open_opts.open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        };
        let header = format!(
            "# dsh-spill v1\n# label: {}\n# created-utc: {}\n# exit: {}\n# stdout-lines: {} stdout-bytes: {}\n# stderr-lines: {} stderr-bytes: {}\n# --- stdout ---\n",
            cfg.label,
            format_timestamp_utc(now_epoch_secs()),
            exit_desc,
            stdout_lines,
            stdout.len(),
            stderr_lines,
            stderr.len(),
        );
        file.write_all(header.as_bytes())?;
        file.write_all(stdout)?;
        file.write_all(b"\n# --- stderr ---\n")?;
        file.write_all(stderr)?;
        return Ok(path);
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, "spill exists")))
}

/// Byte-exact prefix truncated to a char boundary at or below `budget`.
fn truncate_prefix(text: &str, budget: usize) -> &str {
    if text.len() <= budget {
        return text;
    }
    let mut end = budget;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Byte-exact suffix starting at a char boundary, length at most `budget`.
fn truncate_suffix(text: &str, budget: usize) -> &str {
    if text.len() <= budget {
        return text;
    }
    let mut start = text.len() - budget;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Head/tail line excerpt that always fits `budget` bytes. The middle is
/// always replaced by the marker (unless the input has no middle), even when
/// the byte budget alone would fit the full text: a line-threshold spill must
/// still shrink the returned line count.
fn excerpt_text(text: &str, budget: usize, head_lines: usize, tail_lines: usize) -> String {
    if budget == 0 || text.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= head_lines + tail_lines {
        return truncate_prefix(text, budget).to_string();
    }
    if budget < EXCERPT_MARKER.len() + 2 {
        return truncate_prefix(text, budget).to_string();
    }
    let avail = budget - EXCERPT_MARKER.len();
    let total_wanted = (head_lines + tail_lines).max(1);
    let head_budget = (avail * head_lines.max(1) / total_wanted).max(1);

    let mut head = String::new();
    for line in lines.iter().take(head_lines) {
        if head.is_empty() && line.len() + 1 > head_budget {
            head.push_str(truncate_prefix(line, head_budget.saturating_sub(1)));
            head.push('\n');
            break;
        }
        if head.len() + line.len() + 1 > head_budget {
            break;
        }
        head.push_str(line);
        head.push('\n');
    }

    let tail_budget = avail.saturating_sub(head.len());
    let mut tail_rev: Vec<&str> = Vec::new();
    let mut tail_len = 0usize;
    for line in lines.iter().rev().take(tail_lines) {
        if tail_rev.is_empty() && line.len() + 1 > tail_budget {
            tail_rev.push(truncate_suffix(line, tail_budget.saturating_sub(1)));
            break;
        }
        let extra = line.len() + 1;
        if tail_len + extra > tail_budget {
            break;
        }
        tail_len += extra;
        tail_rev.push(line);
    }
    tail_rev.reverse();
    let tail = tail_rev.join("\n");
    let mut out = head;
    out.push_str(EXCERPT_MARKER);
    out.push_str(&tail);
    if !tail.is_empty() {
        out.push('\n');
    }
    out
}

fn collect_error_lines(text: &str, hard_cap: usize) -> String {
    let mut out = String::new();
    let mut taken = 0usize;
    for (idx, line) in text.lines().enumerate() {
        if taken >= MAX_ERROR_LINES {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("error")
            || lower.contains("fail")
            || lower.contains("panic")
            || lower.contains("exception")
            || lower.contains("traceback")
        {
            let rendered = format!("L{}: {}\n", idx + 1, line);
            if out.len() + rendered.len() > hard_cap {
                let room = hard_cap.saturating_sub(out.len());
                out.push_str(truncate_prefix(&rendered, room));
                break;
            }
            out.push_str(&rendered);
            taken += 1;
        }
    }
    out
}

struct Rendered {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn footer_text(
    exit_desc: &str,
    stdout_lines: usize,
    stdout_bytes: usize,
    stderr_lines: usize,
    stderr_bytes: usize,
    spill_path: Option<&Path>,
) -> String {
    match spill_path {
        Some(p) => format!(
            "[dsh-spill] exit={exit_desc} stdout={stdout_lines} lines/{stdout_bytes} bytes stderr={stderr_lines} lines/{stderr_bytes} bytes full-output={} (re-fetch: rg 'PATTERN' {})\n",
            p.display(),
            p.display()
        ),
        None => format!(
            "[dsh-spill] exit={exit_desc} stdout={stdout_lines} lines/{stdout_bytes} bytes stderr={stderr_lines} lines/{stderr_bytes} bytes spill-write-failed\n"
        ),
    }
}

fn process(cfg: &Config, exit_desc: &str, stdout: &[u8], stderr: &[u8]) -> Rendered {
    let stdout_lines = count_lines(stdout);
    let stderr_lines = count_lines(stderr);
    let over_out = is_over(stdout_lines, stdout.len(), cfg);
    let over_err = is_over(stderr_lines, stderr.len(), cfg);

    if !over_out && !over_err {
        return Rendered {
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        };
    }

    // Spilling: persist the full output first, then build a bounded return.
    let spill_path = write_spill(cfg, exit_desc, stdout, stderr, stdout_lines, stderr_lines)
        .ok()
        .map(|p| SpillInfo { path: p });
    let footer = footer_text(
        exit_desc,
        stdout_lines,
        stdout.len(),
        stderr_lines,
        stderr.len(),
        spill_path.as_ref().map(|s| s.path.as_path()),
    );

    let stdout_text = String::from_utf8_lossy(stdout).into_owned();
    let stderr_text = String::from_utf8_lossy(stderr).into_owned();

    let mut error_text = String::new();
    if over_out || over_err {
        let per_stream_cap = (cfg.max_bytes / 8).max(256);
        if over_out {
            error_text.push_str(&collect_error_lines(&stdout_text, per_stream_cap));
        }
        if over_err {
            let left = per_stream_cap.saturating_sub(error_text.len());
            error_text.push_str(&collect_error_lines(&stderr_text, left));
        }
    }
    let error_section = if error_text.is_empty() {
        String::new()
    } else {
        format!("[dsh-spill] error lines:\n{error_text}")
    };

    let stream_total = cfg
        .max_bytes
        .saturating_sub(footer.len())
        .saturating_sub(error_section.len());
    let over_count = (over_out as usize) + (over_err as usize);
    let per_over_cap = if over_count > 0 {
        stream_total / over_count
    } else {
        stream_total
    };

    // Over-threshold streams get an equal share of the stream budget;
    // under-threshold streams pass through in full while budget remains and
    // are excerpted otherwise. Unused share is never reclaimed by an
    // under-threshold stream's neighbour, which keeps the total bounded.
    let mut used = 0usize;
    let mut out_part: Option<String> = None;
    let mut err_part: Option<String> = None;
    if over_out {
        let e = excerpt_text(&stdout_text, per_over_cap, cfg.head_lines, cfg.tail_lines);
        used += e.len();
        out_part = Some(e);
    }
    if over_err {
        let e = excerpt_text(&stderr_text, per_over_cap, cfg.head_lines, cfg.tail_lines);
        used += e.len();
        err_part = Some(e);
    }

    let under_count = (!over_out as usize) + (!over_err as usize);
    let remaining = stream_total.saturating_sub(used);
    let per_under_cap = if under_count > 0 {
        remaining / under_count
    } else {
        0
    };
    if !over_out {
        out_part = Some(if stdout_text.len() <= per_under_cap {
            stdout_text.clone()
        } else {
            excerpt_text(&stdout_text, per_under_cap, cfg.head_lines, cfg.tail_lines)
        });
    }
    if !over_err {
        err_part = Some(if stderr_text.len() <= per_under_cap {
            stderr_text.clone()
        } else {
            excerpt_text(&stderr_text, per_under_cap, cfg.head_lines, cfg.tail_lines)
        });
    }

    let mut stderr_out = err_part.unwrap_or_default();
    if !error_section.is_empty() {
        if !stderr_out.is_empty() && !stderr_out.ends_with('\n') {
            stderr_out.push('\n');
        }
        stderr_out.push_str(&error_section);
    }
    if !stderr_out.is_empty() && !stderr_out.ends_with('\n') {
        stderr_out.push('\n');
    }
    stderr_out.push_str(&footer);

    // Final enforcement for degenerate thresholds (max_bytes smaller than
    // the footer itself): the returned total never exceeds max_bytes.
    let mut stdout_out = out_part.unwrap_or_default();
    if stderr_out.len() > cfg.max_bytes {
        stderr_out = truncate_prefix(&stderr_out, cfg.max_bytes).to_string();
    }
    let room = cfg.max_bytes.saturating_sub(stderr_out.len());
    if stdout_out.len() > room {
        stdout_out = truncate_prefix(&stdout_out, room).to_string();
    }

    Rendered {
        stdout: stdout_out.into_bytes(),
        stderr: stderr_out.into_bytes(),
    }
}

fn read_all<R: Read>(mut r: R) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = r.read_to_end(&mut buf);
    buf
}

fn run_command(command: &[String]) -> (Vec<u8>, Vec<u8>, String, i32) {
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child: Child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[dsh-spill] spawn failed for {:?}: {e}", command[0]);
            let code = if e.kind() == io::ErrorKind::NotFound {
                127
            } else {
                1
            };
            return (Vec::new(), Vec::new(), format!("spawn-error({code})"), code);
        }
    };
    let mut out_handle = child
        .stdout
        .take()
        .map(|s| thread::spawn(move || read_all(s)));
    let mut err_handle = child
        .stderr
        .take()
        .map(|s| thread::spawn(move || read_all(s)));
    let status = child.wait();
    let stdout = out_handle
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = err_handle
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    match status {
        Ok(st) => {
            if let Some(code) = st.code() {
                (stdout, stderr, code.to_string(), code)
            } else {
                #[cfg(unix)]
                if let Some(sig) = st.signal() {
                    let code = 128 + sig;
                    (stdout, stderr, format!("signal({sig})"), code)
                } else {
                    (stdout, stderr, "unknown".to_string(), 1)
                }
                #[cfg(not(unix))]
                {
                    (stdout, stderr, "unknown".to_string(), 1)
                }
            }
        }
        Err(e) => {
            eprintln!("[dsh-spill] wait failed: {e}");
            (stdout, stderr, "wait-error".to_string(), 1)
        }
    }
}

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let (cfg, command) = match parse_args(&raw_args) {
        Ok(v) => v,
        Err(e) if e == "help" => {
            print!("{USAGE}");
            return;
        }
        Err(e) => {
            eprintln!("[dsh-spill] {e}\n{USAGE}");
            std::process::exit(2);
        }
    };

    cleanup(&cfg.spill_dir, cfg.retention_hours);

    if cfg.cleanup_only {
        return;
    }

    if cfg.filter {
        let input = read_all(io::stdin());
        let rendered = process(&cfg, "filter", &input, &[]);
        let _ = io::stdout().write_all(&rendered.stdout);
        let _ = io::stderr().write_all(&rendered.stderr);
        return;
    }

    if command.is_empty() {
        eprintln!("[dsh-spill] no command given (see --help)\n{USAGE}");
        std::process::exit(2);
    }

    let (stdout, stderr, exit_desc, exit_code) = run_command(&command);
    let rendered = process(&cfg, &exit_desc, &stdout, &stderr);
    let _ = io::stdout().write_all(&rendered.stdout);
    let _ = io::stderr().write_all(&rendered.stderr);
    std::process::exit(exit_code);
}
