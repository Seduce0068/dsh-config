#!/usr/bin/env rust-script
#![forbid(unsafe_code)]

// Zero-dependency secret scan for tracked git files (<= 1 MiB).
// Replaces the inline `python3 - <<'PY'` step in `.github/workflows/check.yml`.

use std::fs;
use std::path::Path;
use std::process::Command;

fn has_run(bytes: &[u8], start: usize, min_len: usize, pred: fn(u8) -> bool) -> bool {
    if start + min_len > bytes.len() {
        return false;
    }
    bytes[start..start + min_len].iter().all(|&b| pred(b))
}

fn is_pat_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_akia_char(b: u8) -> bool {
    b.is_ascii_digit() || b.is_ascii_uppercase()
}

fn contains_prefixed_run(text: &str, prefix: &str, min_len: usize, pred: fn(u8) -> bool) -> bool {
    let bytes = text.as_bytes();
    let p = prefix.as_bytes();
    if bytes.len() < p.len() + min_len {
        return false;
    }
    let mut i = 0;
    while i + p.len() + min_len <= bytes.len() {
        if &bytes[i..i + p.len()] == p && has_run(bytes, i + p.len(), min_len, pred) {
            return true;
        }
        i += 1;
    }
    false
}

fn contains_private_key_header(text: &str) -> bool {
    let start_marker = "-----BEGIN ";
    let end_marker = "PRIVATE KEY-----";
    let mut offset = 0;
    while let Some(pos) = text[offset..].find(start_marker) {
        let after = offset + pos + start_marker.len();
        if let Some(end_pos) = text[after..].find(end_marker) {
            let label = &text[after..after + end_pos];
            if label
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b == b' ')
            {
                return true;
            }
        }
        offset = after;
    }
    false
}

fn has_secret_like_content(text: &str) -> bool {
    contains_prefixed_run(text, "github_pat_", 30, is_pat_char)
        || contains_prefixed_run(text, "ghp_", 30, is_alnum)
        || contains_prefixed_run(text, "sk-", 30, is_alnum)
        || contains_prefixed_run(text, "AKIA", 16, is_akia_char)
        || contains_private_key_header(text)
}

fn main() {
    let out = match Command::new("git").args(["ls-files"]).output() {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            eprintln!("git ls-files failed: {}", o.status);
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("failed to spawn git ls-files: {e}");
            std::process::exit(1);
        }
    };

    let files = String::from_utf8_lossy(&out.stdout);
    let mut hits = Vec::new();
    for rel in files.lines() {
        let path = Path::new(rel);
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if has_secret_like_content(&text) {
            hits.push(rel.to_string());
        }
    }

    if !hits.is_empty() {
        eprintln!("secret-like content: {:?}", hits);
        std::process::exit(1);
    }
    println!("secret scan: OK");
}
