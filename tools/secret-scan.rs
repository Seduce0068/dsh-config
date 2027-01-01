#!/usr/bin/env rust-script
#![forbid(unsafe_code)]

// Zero-dependency secret scan for tracked git files (<= 1 MiB).
// Replaces the inline `python3 - <<'PY'` step in `.github/workflows/check.yml`.

#[cfg(not(test))]
use std::fs;
#[cfg(not(test))]
use std::path::Path;
#[cfg(not(test))]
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

#[cfg(not(test))]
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

#[cfg(test)]
mod tests {
    use super::*;

    fn repeat(ch: char, n: usize) -> String {
        std::iter::repeat(ch).take(n).collect()
    }

    fn make_pk(label: &str) -> String {
        let begin = "-----BEGIN ";
        let end = "PRIVATE KEY-----";
        format!("{begin}{label}{end}")
    }

    #[test]
    fn prefixed_token_length_boundary() {
        // github_pat_ requires 30 chars after prefix
        let pat_29 = format!("github_pat_{}", repeat('a', 29));
        let pat_30 = format!("github_pat_{}", repeat('a', 30));
        assert!(!has_secret_like_content(&pat_29));
        assert!(has_secret_like_content(&pat_30));

        // ghp_ requires 30 alnum chars
        let ghp_29 = format!("ghp_{}", repeat('A', 29));
        let ghp_30 = format!("ghp_{}", repeat('A', 30));
        assert!(!has_secret_like_content(&ghp_29));
        assert!(has_secret_like_content(&ghp_30));

        // sk- requires 30 alnum chars
        let sk_29 = format!("sk-{}", repeat('0', 29));
        let sk_30 = format!("sk-{}", repeat('0', 30));
        assert!(!has_secret_like_content(&sk_29));
        assert!(has_secret_like_content(&sk_30));
    }

    #[test]
    fn akia_length_and_charset_boundary() {
        // AKIA requires 16 chars of [A-Z0-9] after prefix
        let akia_15 = format!("AKIA{}", repeat('A', 15));
        let akia_16 = format!("AKIA{}", repeat('A', 16));
        assert!(!has_secret_like_content(&akia_15));
        assert!(has_secret_like_content(&akia_16));

        // lower-case or symbol in the 16-char run should not match
        let akia_lower = format!("AKIA{}a{}", repeat('A', 8), repeat('B', 7));
        let akia_symbol = format!("AKIA{}-{}", repeat('A', 8), repeat('B', 7));
        assert!(!has_secret_like_content(&akia_lower));
        assert!(!has_secret_like_content(&akia_symbol));
    }

    #[test]
    fn prefixed_run_breaks_on_disallowed_char() {
        // underscore is allowed for github_pat_ but not for ghp_/sk-
        let ghp_with_underscore = format!("ghp_{}_{}", repeat('A', 10), repeat('B', 25));
        assert!(!has_secret_like_content(&ghp_with_underscore));

        let sk_with_dash = format!("sk-{}-{}", repeat('a', 10), repeat('b', 25));
        assert!(!has_secret_like_content(&sk_with_dash));

        // github_pat_ allows underscore in run, so this remains detected
        let pat_with_underscore = format!("github_pat_{}_{}", repeat('a', 10), repeat('b', 25));
        assert!(has_secret_like_content(&pat_with_underscore));
    }

    #[test]
    fn private_key_header_boundaries() {
        assert!(has_secret_like_content(&make_pk("RSA ")));
        assert!(has_secret_like_content(&make_pk("")));
        assert!(has_secret_like_content(&make_pk("EC ")));

        // lowercase label is rejected
        assert!(!has_secret_like_content(&make_pk("rsa ")));
        // digits/symbols in label rejected
        assert!(!has_secret_like_content(&make_pk("RSA1 ")));
        // missing END marker
        assert!(!has_secret_like_content("-----BEGIN RSA PRIVATE KEY"));
        // missing BEGIN marker
        assert!(!has_secret_like_content("RSA PRIVATE KEY-----"));
        // END marker appears before BEGIN (no valid match)
        let begin = "-----BEGIN ";
        let end = "PRIVATE KEY-----";
        assert!(!has_secret_like_content(&format!("{end} {begin}RSA ")));
    }

    #[test]
    fn benign_inputs_do_not_trigger() {
        assert!(!has_secret_like_content(""));
        assert!(!has_secret_like_content("hello world"));
        assert!(!has_secret_like_content("sk-test"));
        assert!(!has_secret_like_content("ghp_short"));
        assert!(!has_secret_like_content("github_pat_short"));
        assert!(!has_secret_like_content("AKIA1234"));
        let begin = "-----BEGIN ";
        assert!(!has_secret_like_content(&format!("{begin}CERTIFICATE-----")));
    }

    #[test]
    fn detection_works_when_embedded_in_text() {
        let token = format!("token=ghp_{}", repeat('x', 30));
        assert!(has_secret_like_content(&format!("prefix {token} suffix")));
    }
}
