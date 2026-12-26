#!/usr/bin/env rust-script
//! Sync installed DSH plugin manifests and plugin configs into `dsh-config` via PR.
//!
//! Copies `cordis.patch.yml` and per-profile `package.json`, `cordis.yml`, and
//! `cordis.patch.yml` for the configured profiles into a temporary git worktree
//! branched from `origin/<base>`, sanitizes home paths and secret-like strings
//! per `SAFETY.md`, runs fail-closed secret checks (built-in patterns plus
//! `betterleaks` when installed), updates `dsh/versions.md`, and opens (or
//! skips if unchanged / already open) a GitHub PR with `gh`.
//!
//! ```cargo
//! [package]
//! edition = "2024"
//! ```

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_PROFILES: &str = "web,headless,agentrouter,acp,webtest";
const PROFILE_FILES: &[&str] = &["package.json", "cordis.yml", "cordis.patch.yml"];

fn env_non_empty(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn is_valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn create_private_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    let base = env::temp_dir();
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0u32..64 {
        let candidate = base.join(format!("{prefix}-{pid}-{nanos}-{attempt}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("failed to create temp dir {}: {e}", candidate.display())),
        }
    }
    Err("failed to allocate unique temp directory after 64 attempts".to_string())
}

fn jst_date_and_stamp() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let local = secs as i64 + 9 * 3600;
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let date = format!("{year:04}-{month:02}-{day:02}");
    let stamp = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+09:00",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    );
    (date, stamp)
}

/// Howard Hinnant's days-to-civil algorithm.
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

fn log_line(path: &Path, message: &str) {
    let (_, stamp) = jst_date_and_stamp();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[{stamp}] {message}");
    }
    eprintln!("[{stamp}] {message}");
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

fn is_prefix_boundary(input: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = input.as_bytes()[idx - 1];
    !(prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'-'))
}

/// Redact `?token=<value>` and `Bearer <value>` patterns in place.
/// Leaves env-var expressions (e.g. `${process.env.GITHUB_MCP_TOKEN}`) and
/// already-redacted `<REDACTED>` placeholders untouched.
fn redact_kv_prefix(input: &str, prefix: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        let after = &rest[idx + prefix.len()..];
        let bytes = after.as_bytes();
        let mut end = 0;
        while end < bytes.len() && is_token_char(bytes[end]) {
            end += 1;
        }
        if end == 0 {
            let step = idx + prefix.len();
            out.push_str(&rest[..step]);
            rest = after;
        } else {
            out.push_str(&rest[..idx]);
            out.push_str(replacement);
            rest = &after[end..];
        }
    }
    out.push_str(rest);
    out
}

/// Redact common secret prefixes followed by >= 20 token chars.
fn redact_secret_tokens(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        let after = &rest[idx + prefix.len()..];
        let bytes = after.as_bytes();
        let mut end = 0;
        while end < bytes.len() && is_token_char(bytes[end]) {
            end += 1;
        }
        if is_prefix_boundary(rest, idx) && end >= 20 {
            out.push_str(&rest[..idx]);
            out.push_str("<REDACTED>");
            rest = &after[end..];
        } else {
            let step = idx + prefix.len();
            out.push_str(&rest[..step]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn sanitize_content(content: &str, home_str: &str) -> String {
    let mut s = if !home_str.is_empty() && home_str != "/" {
        content.replace(home_str, "<home>")
    } else {
        content.to_string()
    };
    s = redact_kv_prefix(&s, "?token=", "?token=<REDACTED>");
    s = redact_kv_prefix(&s, "Bearer ", "Bearer <REDACTED>");
    for prefix in ["github_pat_", "ghp_", "gho_", "npm_", "sk-", "AIza"] {
        s = redact_secret_tokens(&s, prefix);
    }
    s
}

/// Return a short reason if a sanitized file still contains a forbidden secret or unmasked home path.
fn detect_forbidden(content: &str, home_str: &str) -> Option<&'static str> {
    if !home_str.is_empty() && home_str != "/" && content.contains(home_str) {
        return Some("unmasked HOME path");
    }
    if content.contains("-----BEGIN ") && content.contains("PRIVATE KEY-----") {
        return Some("private key block");
    }
    for (prefix, min_len, label) in [
        ("github_pat_", 20usize, "github_pat token"),
        ("ghp_", 20, "ghp token"),
        ("gho_", 20, "gho token"),
        ("npm_", 20, "npm token"),
        ("sk-", 20, "sk- token"),
        ("AIza", 20, "Google API key"),
        ("AKIA", 16, "AWS access key"),
    ] {
        let mut rest = content;
        while let Some(idx) = rest.find(prefix) {
            let after = &rest[idx + prefix.len()..];
            let count = after.bytes().take_while(|b| is_token_char(*b)).count();
            if is_prefix_boundary(rest, idx) && count >= min_len {
                return Some(label);
            }
            rest = after;
        }
    }
    None
}

fn run_capture(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?;
    let trimmed = s.lines().next()?.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn run_git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git {args:?} spawn failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("git {args:?} failed ({}): {err}", out.status))
    }
}

fn update_versions_md(existing: &str, dsh_ver: Option<&str>, node_ver: Option<&str>, pnpm_ver: Option<&str>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut saw_dsh = false;
    let mut saw_node = false;
    let mut saw_pnpm = false;

    for line in existing.lines() {
        if line.starts_with("dsh:") {
            saw_dsh = true;
            if let Some(v) = dsh_ver {
                lines.push(format!("dsh: {v}"));
            } else {
                lines.push(line.to_string());
            }
        } else if line.starts_with("node:") {
            saw_node = true;
            if let Some(v) = node_ver {
                lines.push(format!("node: {v}"));
            } else {
                lines.push(line.to_string());
            }
        } else if line.starts_with("pnpm:") {
            saw_pnpm = true;
            if let Some(v) = pnpm_ver {
                lines.push(format!("pnpm: {v}"));
            } else {
                lines.push(line.to_string());
            }
        } else {
            lines.push(line.to_string());
        }
    }
    if !saw_dsh {
        if let Some(v) = dsh_ver {
            lines.push(format!("dsh: {v}"));
        }
    }
    if !saw_node {
        if let Some(v) = node_ver {
            lines.push(format!("node: {v}"));
        }
    }
    if !saw_pnpm {
        if let Some(v) = pnpm_ver {
            lines.push(format!("pnpm: {v}"));
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn find_betterleaks(home: &Path) -> Option<PathBuf> {
    if let Some(path_os) = env::var_os("PATH") {
        for dir in env::split_paths(&path_os) {
            let candidate = dir.join("betterleaks");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let fallback = home.join(".local/bin/betterleaks");
    if fallback.is_file() {
        Some(fallback)
    } else {
        None
    }
}

fn run_betterleaks_dir(bin: &Path, target: &Path) -> Result<(), String> {
    let status = Command::new(bin)
        .args(["dir", "--no-banner", "--redact", "--exit-code", "1"])
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("betterleaks spawn failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("betterleaks detected potential secret in {}", target.display()))
    }
}

struct WorktreeGuard {
    repo: PathBuf,
    temp_root: PathBuf,
    path: PathBuf,
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        let _ = Command::new("git")
            .arg("-C")
            .arg(&self.repo)
            .args(["worktree", "remove", "--force"])
            .arg(&self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = fs::remove_dir_all(&self.temp_root);
    }
}

fn main() -> ExitCode {
    let Some(home) = home_dir() else {
        eprintln!("HOME is not set or empty");
        return ExitCode::FAILURE;
    };
    let home_str = home.to_string_lossy().into_owned();
    let dsh_home = env_non_empty("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    let repo_dir = env_non_empty("DSH_CONFIG_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("work/repos/dsh-config"));
    let profiles_raw = env_non_empty("DSH_PROFILES")
        .unwrap_or_else(|| DEFAULT_PROFILES.to_string());
    let profiles: Vec<String> = profiles_raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let base_branch = env_non_empty("DSH_CONFIG_BASE_BRANCH")
        .unwrap_or_else(|| "master".to_string());
    let branch_prefix = env_non_empty("DSH_CONFIG_BRANCH_PREFIX")
        .unwrap_or_else(|| "chore/dsh-config-sync".to_string());
    let dry_run = env_non_empty("DSH_CONFIG_DRY_RUN").as_deref() == Some("1");
    let dsh_bin = env_non_empty("DSH_BIN").unwrap_or_else(|| {
        let candidate = home.join(".npm-global/bin/dsh");
        if candidate.is_file() {
            candidate.to_string_lossy().into_owned()
        } else {
            "dsh".to_string()
        }
    });
    let log_file = env_non_empty("LOG_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share/dsh-config-sync.log"));

    for profile in &profiles {
        if !is_valid_profile_name(profile) {
            log_line(&log_file, &format!("invalid profile name: {profile}"));
            return ExitCode::FAILURE;
        }
    }

    if !repo_dir.join(".git").exists() {
        log_line(&log_file, &format!("repo not found: {}", repo_dir.display()));
        return ExitCode::FAILURE;
    }

    let (date, _) = jst_date_and_stamp();
    let branch_name = format!("{branch_prefix}/{date}");
    log_line(
        &log_file,
        &format!(
            "sync start (profiles={profiles_raw}, base={base_branch}, dry_run={dry_run})"
        ),
    );

    if let Err(err) = run_git(&repo_dir, &["fetch", "origin", &base_branch]) {
        log_line(&log_file, &format!("git fetch failed: {err}"));
        return ExitCode::FAILURE;
    }

    let temp_root = match create_private_temp_dir(&format!("dsh-config-sync-{date}")) {
        Ok(dir) => dir,
        Err(err) => {
            log_line(&log_file, &err);
            return ExitCode::FAILURE;
        }
    };
    let worktree_path = temp_root.join("worktree");
    let base_ref = format!("origin/{base_branch}");
    if let Err(err) = run_git(
        &repo_dir,
        &[
            "worktree",
            "add",
            "--detach",
            worktree_path.to_str().unwrap_or_default(),
            &base_ref,
        ],
    ) {
        let _ = fs::remove_dir_all(&temp_root);
        log_line(&log_file, &format!("git worktree add failed: {err}"));
        return ExitCode::FAILURE;
    }
    let _guard = WorktreeGuard {
        repo: repo_dir.clone(),
        temp_root,
        path: worktree_path.clone(),
    };

    let mut copied_paths: Vec<String> = Vec::new();
    let mut scan_targets: Vec<PathBuf> = Vec::new();

    // 1. Common cordis.patch.yml
    let root_patch_src = dsh_home.join("cordis.patch.yml");
    if root_patch_src.is_file() {
        let rel = "dsh/dsh/cordis.patch.yml";
        let dst = worktree_path.join(rel);
        match fs::read_to_string(&root_patch_src) {
            Ok(raw) => {
                let sanitized = sanitize_content(&raw, &home_str);
                if let Some(reason) = detect_forbidden(&sanitized, &home_str) {
                    log_line(&log_file, &format!("ABORT: secret check failed on {rel} ({reason})"));
                    return ExitCode::FAILURE;
                }
                if let Some(parent) = dst.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Err(err) = fs::write(&dst, sanitized) {
                    log_line(&log_file, &format!("write failed for {rel}: {err}"));
                    return ExitCode::FAILURE;
                }
                copied_paths.push(rel.to_string());
                scan_targets.push(dst);
            }
            Err(err) => {
                log_line(&log_file, &format!("read failed for {}: {err}", root_patch_src.display()));
                return ExitCode::FAILURE;
            }
        }
    }

    // 2. Per-profile manifests & plugin configs
    for profile in &profiles {
        let src_dir = dsh_home.join("profiles").join(profile);
        if !src_dir.is_dir() {
            log_line(&log_file, &format!("skip missing profile: {profile}"));
            continue;
        }
        for name in PROFILE_FILES {
            let src = src_dir.join(name);
            if !src.is_file() {
                continue;
            }
            let rel = format!("dsh/dsh/profiles/{profile}/{name}");
            let dst = worktree_path.join(&rel);
            match fs::read_to_string(&src) {
                Ok(raw) => {
                    let sanitized = sanitize_content(&raw, &home_str);
                    if let Some(reason) = detect_forbidden(&sanitized, &home_str) {
                        log_line(
                            &log_file,
                            &format!("ABORT: secret check failed on {rel} ({reason})"),
                        );
                        return ExitCode::FAILURE;
                    }
                    if let Some(parent) = dst.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if let Err(err) = fs::write(&dst, sanitized) {
                        log_line(&log_file, &format!("write failed for {rel}: {err}"));
                        return ExitCode::FAILURE;
                    }
                    copied_paths.push(rel);
                    scan_targets.push(dst);
                }
                Err(err) => {
                    log_line(&log_file, &format!("read failed for {}: {err}", src.display()));
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    // 3. Update dsh/versions.md to match installed toolchain (keeps CI pin check green)
    let versions_rel = "dsh/versions.md";
    let versions_dst = worktree_path.join(versions_rel);
    if versions_dst.is_file() {
        let existing = fs::read_to_string(&versions_dst).unwrap_or_default();
        let dsh_ver = run_capture(&dsh_bin, &["--version"]);
        let node_ver = run_capture("node", &["--version"]);
        let pnpm_ver = run_capture("pnpm", &["--version"]);
        let updated = update_versions_md(
            &existing,
            dsh_ver.as_deref(),
            node_ver.as_deref(),
            pnpm_ver.as_deref(),
        );
        if let Some(reason) = detect_forbidden(&updated, &home_str) {
            log_line(&log_file, &format!("ABORT: secret check failed on {versions_rel} ({reason})"));
            return ExitCode::FAILURE;
        }
        if let Err(err) = fs::write(&versions_dst, updated) {
            log_line(&log_file, &format!("write failed for {versions_rel}: {err}"));
            return ExitCode::FAILURE;
        }
        copied_paths.push(versions_rel.to_string());
        scan_targets.push(versions_dst);
    }

    if copied_paths.is_empty() {
        log_line(&log_file, "no source files found; nothing to sync");
        return ExitCode::SUCCESS;
    }

    // 4. Optional Betterleaks final check on synced files before staging
    if let Some(bl_bin) = find_betterleaks(&home) {
        for target in &scan_targets {
            if let Err(err) = run_betterleaks_dir(&bl_bin, target) {
                log_line(&log_file, &format!("ABORT: {err}"));
                return ExitCode::FAILURE;
            }
        }
    } else {
        log_line(&log_file, "warn: betterleaks not found; relying on built-in secret checks");
    }

    let status = match run_git(&worktree_path, &["status", "--porcelain"]) {
        Ok(s) => s,
        Err(err) => {
            log_line(&log_file, &format!("git status failed: {err}"));
            return ExitCode::FAILURE;
        }
    };
    if status.trim().is_empty() {
        log_line(&log_file, "no changes detected; sync complete");
        return ExitCode::SUCCESS;
    }

    if dry_run {
        log_line(&log_file, &format!("dry-run changes:\n{}", status.trim()));
        return ExitCode::SUCCESS;
    }

    // 5. Create branch, commit, push, open PR (if none already open for this branch)
    if let Err(err) = run_git(&worktree_path, &["checkout", "-B", &branch_name]) {
        log_line(&log_file, &format!("git checkout -B failed: {err}"));
        return ExitCode::FAILURE;
    }
    let mut add_args = vec!["add", "--"];
    for p in &copied_paths {
        add_args.push(p.as_str());
    }
    if let Err(err) = run_git(&worktree_path, &add_args) {
        log_line(&log_file, &format!("git add failed: {err}"));
        return ExitCode::FAILURE;
    }

    let commit_msg = format!("chore(dsh): sync plugin manifests and configs ({date})");
    if let Err(err) = run_git(&worktree_path, &["commit", "-m", &commit_msg]) {
        log_line(&log_file, &format!("git commit failed: {err}"));
        return ExitCode::FAILURE;
    }
    if let Err(err) = run_git(
        &worktree_path,
        &["push", "--force-with-lease", "-u", "origin", &branch_name],
    ) {
        log_line(&log_file, &format!("git push failed: {err}"));
        return ExitCode::FAILURE;
    }

    let existing_pr = Command::new("gh")
        .args([
            "pr",
            "list",
            "--state",
            "open",
            "--head",
            &branch_name,
            "--json",
            "url",
            "--jq",
            ".[0].url // empty",
        ])
        .current_dir(&worktree_path)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    if !existing_pr.is_empty() {
        log_line(&log_file, &format!("updated existing PR: {existing_pr}"));
        return ExitCode::SUCCESS;
    }

    let pr_title = commit_msg;
    let pr_body = format!(
        "Automated sync of installed DSH plugin manifests and plugin configs (`{date}`).\n\n\
         - Profiles: `{profiles_raw}`\n\
         - Files: `package.json`, `cordis.yml`, `cordis.patch.yml`, root `cordis.patch.yml`, `dsh/versions.md`\n\
         - Sanitized per `SAFETY.md` (`<home>` masking and secret-pattern redaction + fail-closed check)."
    );
    let pr_out = Command::new("gh")
        .args([
            "pr",
            "create",
            "--base",
            &base_branch,
            "--head",
            &branch_name,
            "--title",
            &pr_title,
            "--body",
            &pr_body,
        ])
        .current_dir(&worktree_path)
        .stdin(Stdio::null())
        .output();
    match pr_out {
        Ok(out) if out.status.success() => {
            let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
            log_line(&log_file, &format!("created PR: {url}"));
            ExitCode::SUCCESS
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            log_line(&log_file, &format!("gh pr create failed ({}): {err}", out.status));
            ExitCode::FAILURE
        }
        Err(err) => {
            log_line(&log_file, &format!("gh pr create spawn failed: {err}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_home_and_secrets() {
        let input = "link:/home/alice/work?token=abcdef123456\nBearer xyz.123_abc\nnpm_1234567890abcdefghij1234";
        let out = sanitize_content(input, "/home/alice");
        assert!(out.contains("link:<home>/work?token=<REDACTED>"));
        assert!(out.contains("Bearer <REDACTED>"));
        assert!(out.contains("<REDACTED>"));
        assert!(!out.contains("/home/alice"));
        assert!(!out.contains("abcdef123456"));
        assert!(!out.contains("xyz.123_abc"));
        assert!(!out.contains("npm_1234567890abcdefghij1234"));
        assert_eq!(detect_forbidden(&out, "/home/alice"), None);
    }

    #[test]
    fn preserves_env_template_and_idempotent_redaction() {
        let env_tpl = "Authorization: !!js '`Bearer ${process.env.GITHUB_MCP_TOKEN}`'";
        assert_eq!(sanitize_content(env_tpl, "/home/alice"), env_tpl);

        let already = "Bearer <REDACTED>\nurl?token=<REDACTED>";
        assert_eq!(sanitize_content(already, "/home/alice"), already);
    }

    #[test]
    fn validates_profile_names() {
        assert!(is_valid_profile_name("web"));
        assert!(is_valid_profile_name("agentrouter-v2"));
        assert!(!is_valid_profile_name(""));
        assert!(!is_valid_profile_name("."));
        assert!(!is_valid_profile_name(".."));
        assert!(!is_valid_profile_name("../etc"));
        assert!(!is_valid_profile_name("a/b"));
    }

    #[test]
    fn ignores_sk_inside_hyphenated_identifiers() {
        let input = "task-list-service-extended disk-usage-monitoring-service gpui-task-manager-extended-service";
        let out = sanitize_content(input, "/home/alice");
        assert_eq!(out, input);
        assert_eq!(detect_forbidden(&out, "/home/alice"), None);

        let key = "key=sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let sanitized = sanitize_content(key, "/home/alice");
        assert_eq!(sanitized, "key=<REDACTED>");
        assert_eq!(detect_forbidden(key, "/home/alice"), Some("sk- token"));
    }

    #[test]
    fn detects_private_key_and_unmasked_home() {
        assert_eq!(
            detect_forbidden(concat!("-----BEGIN OPENSSH ", "PRIVATE KEY-----"), "/home/alice"),
            Some("private key block")
        );
        assert_eq!(
            detect_forbidden("path=/home/alice/.dsh", "/home/alice"),
            Some("unmasked HOME path")
        );
    }

    #[test]
    fn redacts_google_api_key_and_gho_tokens() {
        let gkey = concat!("apiKey=", "AIza", "0123456789abcdefghij0123456789abcde");
        let gho = concat!("token=", "gho_", "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
        let combined = format!("{gkey}\n{gho}");

        let out = sanitize_content(&combined, "/home/alice");
        assert_eq!(out, "apiKey=<REDACTED>\ntoken=<REDACTED>");
        assert_eq!(detect_forbidden(&out, "/home/alice"), None);
        assert_eq!(detect_forbidden(gkey, "/home/alice"), Some("Google API key"));
        assert_eq!(detect_forbidden(gho, "/home/alice"), Some("gho token"));

        let short_or_embedded = "xAIza0123456789abcdefghij0123456789 my_gho_0123456789abcdefghij AIza12345";
        assert_eq!(
            sanitize_content(short_or_embedded, "/home/alice"),
            short_or_embedded
        );
        assert_eq!(detect_forbidden(short_or_embedded, "/home/alice"), None);
    }

    #[test]
    fn updates_versions_md_preserving_missing() {
        let old = "dsh: 0.2.3-alpha.3\nnode: v26.13.1\npnpm: 12.23.0\n";
        let out = update_versions_md(old, Some("0.2.3-alpha.3"), None, Some("12.29.0"));
        assert_eq!(out, "dsh: 0.2.3-alpha.3\nnode: v26.13.1\npnpm: 12.29.0\n");
    }
}
