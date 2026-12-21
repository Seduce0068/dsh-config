//! 個人 AGENTS.md / Skills をこのリポジトリの instructions/ へ同期（既定は乾燥実行）。
//!
//! --apply: コピー実行 / --commit: コミット / --push: pushまで

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const USAGE: &str = "Usage: export-instructions.rs [--apply] [--commit] [--push]";

fn repo_root() -> PathBuf {
    let arg0 = env::args().next().unwrap_or_default();
    let script = PathBuf::from(arg0);
    let dir = match script.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let root = dir.join("..");
    fs::canonicalize(&root).unwrap_or(root)
}

fn files_equal(a: &Path, b: &Path) -> bool {
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn copy_permissions(src: &Path, dst: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::metadata(src) {
        fs::set_permissions(dst, fs::Permissions::from_mode(meta.permissions().mode()))
            .map_err(|e| format!("set permissions failed for {}: {e}", dst.display()))?;
    }
    Ok(())
}

fn copy_file(src: &Path, dst: &Path) -> Result<(), String> {
    fs::copy(src, dst)
        .map_err(|e| format!("copy failed: {} -> {}: {e}", src.display(), dst.display()))?;
    copy_permissions(src, dst)
}

fn remove_any(path: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("stat failed for {}: {e}", path.display())),
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path).map_err(|e| format!("remove failed for {}: {e}", path.display()))
    } else {
        fs::remove_dir_all(path).map_err(|e| format!("remove failed for {}: {e}", path.display()))
    }
}

fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    let meta =
        fs::symlink_metadata(src).map_err(|e| format!("stat failed: {}: {e}", src.display()))?;
    if meta.file_type().is_symlink() {
        let target =
            fs::read_link(src).map_err(|e| format!("readlink failed: {}: {e}", src.display()))?;
        symlink(&target, dst).map_err(|e| format!("symlink failed: {}: {e}", dst.display()))?;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir(dst).map_err(|e| format!("mkdir failed: {}: {e}", dst.display()))?;
        let entries =
            fs::read_dir(src).map_err(|e| format!("read_dir failed: {}: {e}", src.display()))?;
        let mut names: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        names.sort();
        for entry in names {
            let name = entry
                .file_name()
                .ok_or_else(|| format!("invalid entry under {}", src.display()))?;
            copy_tree(&entry, &dst.join(name))?;
        }
        copy_permissions(src, dst)?;
        return Ok(());
    }
    copy_file(src, dst)
}

fn trees_equal(src: &Path, dst: &Path) -> Result<bool, String> {
    let src_meta = match fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(_) => return Ok(false),
    };
    let dst_meta = match fs::symlink_metadata(dst) {
        Ok(m) => m,
        Err(_) => return Ok(false),
    };
    if src_meta.file_type().is_symlink() || dst_meta.file_type().is_symlink() {
        if !(src_meta.file_type().is_symlink() && dst_meta.file_type().is_symlink()) {
            return Ok(false);
        }
        return Ok(fs::read_link(src).ok() == fs::read_link(dst).ok());
    }
    if src_meta.is_dir() != dst_meta.is_dir() {
        return Ok(false);
    }
    if !src_meta.is_dir() {
        return Ok(files_equal(src, dst));
    }
    let mut src_names = Vec::new();
    let mut dst_names = Vec::new();
    for entry in fs::read_dir(src)
        .map_err(|e| format!("read_dir failed: {}: {e}", src.display()))?
        .flatten()
    {
        src_names.push(entry.file_name());
    }
    for entry in fs::read_dir(dst)
        .map_err(|e| format!("read_dir failed: {}: {e}", dst.display()))?
        .flatten()
    {
        dst_names.push(entry.file_name());
    }
    src_names.sort();
    dst_names.sort();
    if src_names != dst_names {
        return Ok(false);
    }
    for name in src_names {
        if !trees_equal(&src.join(&name), &dst.join(&name))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn print_copy_status(src: &Path, dst: &Path, repo: &Path, apply: bool) -> Result<(), String> {
    if !src.is_file() {
        println!("  [省略] ソースなし: {}", src.display());
        return Ok(());
    }
    let rel = dst.strip_prefix(repo).unwrap_or(dst).display().to_string();
    if files_equal(src, dst) {
        println!("  [同一] {rel}");
        return Ok(());
    }
    println!("  [更新] {rel}");
    if apply {
        copy_file(src, dst)?;
    }
    Ok(())
}

fn scan_secret_patterns(text: &str, user: Option<&str>, denylist: &[String]) -> Vec<&'static str> {
    let mut hits: Vec<&'static str> = Vec::new();
    let bytes = text.as_bytes();
    if contains_token_prefix(bytes, b"github_pat_", 30, is_token_char) {
        hits.push("github-token");
    }
    if contains_token_prefix(bytes, b"ghp_", 30, is_alnum) {
        hits.push("github-token");
    }
    if contains_token_prefix(bytes, b"sk-", 30, is_alnum) {
        hits.push("api-key");
    }
    if contains_token_prefix(bytes, b"AKIA", 16, is_upper_alnum) {
        hits.push("aws-key");
    }
    if contains_private_key_header(text) {
        hits.push("private-key");
    }
    if let Some(user) = user {
        if text.contains(&format!("/home/{user}/")) || text.contains(&format!("/Users/{user}/")) {
            hits.push("home-path");
        }
    }
    if contains_private_ipv4(bytes) {
        hits.push("private-ipv4");
    }
    if contains_tailnet_host(bytes) {
        hits.push("tailnet-host");
    }
    for entry in denylist {
        if text.contains(entry.as_str()) {
            hits.push("denylist");
        }
    }
    hits
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_upper_alnum(b: u8) -> bool {
    b.is_ascii_digit() || b.is_ascii_uppercase()
}

fn contains_token_prefix(
    bytes: &[u8],
    prefix: &[u8],
    min_chars: usize,
    pred: fn(u8) -> bool,
) -> bool {
    let mut start = 0usize;
    while let Some(rel) = find_bytes(&bytes[start..], prefix) {
        let idx = start + rel;
        let mut i = idx + prefix.len();
        let mut count = 0usize;
        while i < bytes.len() && pred(bytes[i]) && count < min_chars {
            i += 1;
            count += 1;
        }
        if count >= min_chars {
            return true;
        }
        start = idx + prefix.len();
    }
    false
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn contains_private_key_header(text: &str) -> bool {
    let bytes = text.as_bytes();
    let prefix = b"-----BEGIN ";
    let target = b"PRIVATE KEY-----";
    let mut start = 0usize;
    while let Some(rel) = find_bytes(&bytes[start..], prefix) {
        let idx = start + rel + prefix.len();
        let mut p = idx;
        while p < bytes.len() {
            if bytes[p..].starts_with(target) {
                return true;
            }
            let c = bytes[p];
            if c == b' ' || c.is_ascii_uppercase() {
                p += 1;
            } else {
                break;
            }
        }
        start = idx;
    }
    false
}

fn parse_octet(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut digits = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() && digits < 3 {
        i += 1;
        digits += 1;
    }
    if digits == 0 {
        return None;
    }
    if i < bytes.len() && bytes[i].is_ascii_digit() {
        return None;
    }
    Some(i)
}

fn match_ipv4_at(bytes: &[u8], i: usize) -> Option<usize> {
    let mut p = i;
    let first_end = parse_octet(bytes, p)?;
    if first_end >= bytes.len() || bytes[first_end] != b'.' {
        return None;
    }
    p = first_end + 1;
    let second_end = parse_octet(bytes, p)?;
    if second_end >= bytes.len() || bytes[second_end] != b'.' {
        return None;
    }
    p = second_end + 1;
    let third_end = parse_octet(bytes, p)?;
    if third_end >= bytes.len() || bytes[third_end] != b'.' {
        return None;
    }
    p = third_end + 1;
    let fourth_end = parse_octet(bytes, p)?;
    if fourth_end < bytes.len() && bytes[fourth_end].is_ascii_digit() {
        return None;
    }
    Some(fourth_end)
}

fn contains_private_ipv4(bytes: &[u8]) -> bool {
    let mut i = 0usize;
    while i < bytes.len() {
        let boundary = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.');
        if boundary {
            if bytes[i..].starts_with(b"10.") {
                if match_ipv4_at(bytes, i).is_some() {
                    return true;
                }
            }
            if bytes[i..].starts_with(b"192.168.") {
                if match_ipv4_at(bytes, i).is_some() {
                    return true;
                }
            }
            if bytes[i..].starts_with(b"172.") {
                if let Some(end2) = parse_octet(bytes, i + 4) {
                    if end2 >= bytes.len() || bytes[end2] != b'.' {
                        i += 1;
                        continue;
                    }
                    let octet_bytes = &bytes[i + 4..end2];
                    let val: u32 = std::str::from_utf8(octet_bytes)
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    if (16..=31).contains(&val) && match_ipv4_at(bytes, i).is_some() {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

fn contains_tailnet_host(bytes: &[u8]) -> bool {
    let needle = b".ts.net";
    let mut start = 0usize;
    while let Some(rel) = find_bytes(&bytes[start..], needle) {
        let idx = start + rel;
        if idx > 0 {
            let prev = bytes[idx - 1];
            if prev.is_ascii_alphanumeric() || prev == b'.' || prev == b'-' {
                return true;
            }
        }
        start = idx + 1;
    }
    false
}

fn read_denylist(path: &Path) -> Vec<String> {
    let mut entries = Vec::new();
    if !path.is_file() {
        return entries;
    }
    let text = String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned();
    for line in text.lines() {
        let entry = line.split('#').next().unwrap_or("").trim();
        if !entry.is_empty() {
            entries.push(entry.to_string());
        }
    }
    entries
}

fn walk_files(root: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(root) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            walk_files(&path, out);
        } else if meta.is_file() {
            out.push(path);
        } else if meta.is_symlink() {
            if let Ok(m) = fs::metadata(&path) {
                if m.is_file() {
                    out.push(path);
                }
            }
        }
    }
}

fn git_config(repo: &Path, key: &str) -> String {
    match Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["config", key])
        .output()
    {
        Ok(out) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim_end().to_string()
        }
        _ => String::new(),
    }
}

fn secret_scan(repo: &Path, home: &Path) -> Result<(), String> {
    println!("== 秘密スキャン ==");
    let instructions = repo.join("instructions");
    let denylist_path = repo.join("tools/export-instructions.denylist.local");
    let denylist = read_denylist(&denylist_path);
    let user = home.file_name().and_then(|n| n.to_str());
    let mut files = Vec::new();
    walk_files(&instructions, &mut files);
    files.sort();
    let mut hits: Vec<String> = Vec::new();
    for path in files {
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.len() >= 512 * 1024 {
            continue;
        }
        let text = String::from_utf8_lossy(&fs::read(&path).unwrap_or_default()).into_owned();
        for label in scan_secret_patterns(&text, user, &denylist) {
            hits.push(format!("{}:{label}", path.display()));
        }
    }
    println!("  secret/private hits: {}", hits.len());
    for hit in hits.iter().take(20) {
        println!("    {hit}");
    }
    if hits.is_empty() {
        Ok(())
    } else {
        Err("secret scan failed".to_string())
    }
}

fn main() -> ExitCode {
    let repo = repo_root();
    let args: Vec<String> = env::args().skip(1).collect();
    let mut apply = false;
    let mut commit = false;
    let mut push = false;
    for arg in &args {
        match arg.as_str() {
            "--apply" => apply = true,
            "--commit" => {
                apply = true;
                commit = true;
            }
            "--push" => {
                apply = true;
                commit = true;
                push = true;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("unknown option: {arg}");
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let home = match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => {
            eprintln!("HOME is not set");
            return ExitCode::from(1);
        }
    };

    println!("== AGENTS.md ==");
    let agents = [
        (
            home.join(".config/opencode/AGENTS.md"),
            repo.join("instructions/AGENTS/config-opencode-AGENTS.md"),
        ),
        (
            home.join(".codex/AGENTS.md"),
            repo.join("instructions/AGENTS/codex-AGENTS.md"),
        ),
        (
            home.join(".agents/AGENTS.md"),
            repo.join("instructions/AGENTS/agents-AGENTS.md"),
        ),
        (
            home.join("document/deepseek-harness/default-workspace/AGENTS.md"),
            repo.join("instructions/AGENTS/workspace-AGENTS.md"),
        ),
    ];
    for (src, dst) in &agents {
        if let Err(e) = print_copy_status(src, dst, &repo, apply) {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    }

    let skills_src = env::var_os("SKILLS_SRC_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".agents/skills"));
    println!("== Skills (canonical: ~/.agents/skills) ==");
    if skills_src.is_dir() {
        let mut names: Vec<(String, PathBuf)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&skills_src) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_dir = fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
                if !is_dir {
                    continue;
                }
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with('.') {
                        continue;
                    }
                    names.push((name.to_string(), path));
                }
            }
        }
        names.sort();
        for (name, src) in names {
            let dst = repo.join("instructions/skills").join(&name);
            let same = match trees_equal(&src, &dst) {
                Ok(v) => v,
                Err(_) => false,
            };
            if same {
                println!("  [同一] skills/{name}");
                continue;
            }
            println!("  [更新] skills/{name}");
            if apply {
                if let Err(e) = remove_any(&dst).and_then(|_| copy_tree(&src, &dst)) {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            }
        }
    }

    if apply {
        if let Err(e) = secret_scan(&repo, &home) {
            if e != "secret scan failed" {
                eprintln!("{e}");
            }
            return ExitCode::from(2);
        }
        if commit {
            let author_name = env::var("GIT_AUTHOR_NAME")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| {
                    let v = git_config(&repo, "user.name");
                    if v.is_empty() {
                        "automation".to_string()
                    } else {
                        v
                    }
                });
            let author_email = env::var("GIT_AUTHOR_EMAIL")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| {
                    let v = git_config(&repo, "user.email");
                    if v.is_empty() {
                        "noreply@github.com".to_string()
                    } else {
                        v
                    }
                });
            let add = Command::new("git")
                .current_dir(&repo)
                .args(["add", "instructions"])
                .status();
            let added = matches!(add, Ok(s) if s.success());
            let committed = if added {
                matches!(
                    Command::new("git")
                        .current_dir(&repo)
                        .args([
                            "-c",
                            &format!("user.name={author_name}"),
                            "-c",
                            &format!("user.email={author_email}"),
                            "commit",
                            "-q",
                            "-m",
                            "chore(instructions): 自動同期",
                        ])
                        .status(),
                    Ok(s) if s.success()
                )
            } else {
                false
            };
            if !committed {
                println!("  変更なし");
            }
        }
        if push {
            match Command::new("git")
                .current_dir(&repo)
                .args(["push", "origin", "master"])
                .status()
            {
                Ok(s) if s.success() => {}
                _ => {
                    eprintln!("git push failed");
                    return ExitCode::from(1);
                }
            }
        }
    } else {
        println!("乾燥実行のみ（--apply でコピー、--commit/--push も可）");
    }
    ExitCode::SUCCESS
}
