//! 個人 AGENTS.md / Skills をこのリポジトリの instructions/ へ同期（既定は乾燥実行）。
//!
//! --apply: コピー実行 / --commit: コミット / --push: pushまで

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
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

#[derive(Clone, Debug)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

struct JsonParser {
    chars: Vec<char>,
    pos: usize,
}

impl JsonParser {
    fn new(text: &str) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
        }
    }

    fn parse(mut self) -> Result<Json, String> {
        self.skip_ws();
        let value = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.chars.len() {
            return Err(format!("trailing data at char {}", self.pos));
        }
        Ok(value)
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn parse_value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some('{') => self.parse_object(),
            Some('[') => self.parse_array(),
            Some('"') => self.parse_string().map(Json::String),
            Some('t') => {
                self.expect_word("true")?;
                Ok(Json::Bool(true))
            }
            Some('f') => {
                self.expect_word("false")?;
                Ok(Json::Bool(false))
            }
            Some('n') => {
                self.expect_word("null")?;
                Ok(Json::Null)
            }
            Some('-') | Some('0'..='9') => self.parse_number(),
            Some(c) => Err(format!("unexpected char '{c}' at char {}", self.pos)),
            None => Err("unexpected end of JSON".to_string()),
        }
    }

    fn expect_word(&mut self, word: &str) -> Result<(), String> {
        for expected in word.chars() {
            if self.bump() != Some(expected) {
                return Err(format!("invalid literal, expected {word}"));
            }
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bump() != Some('"') {
            return Err("expected string".to_string());
        }
        let mut out = String::new();
        loop {
            let c = self
                .bump()
                .ok_or_else(|| "unterminated string".to_string())?;
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let esc = self
                        .bump()
                        .ok_or_else(|| "unterminated escape".to_string())?;
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.bump() != Some('\\') || self.bump() != Some('u') {
                                    return Err("invalid surrogate pair".to_string());
                                }
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err("invalid surrogate pair".to_string());
                                }
                                let combined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                out.push(
                                    char::from_u32(combined)
                                        .ok_or_else(|| "invalid code point".to_string())?,
                                );
                            } else {
                                out.push(
                                    char::from_u32(code)
                                        .ok_or_else(|| "invalid code point".to_string())?,
                                );
                            }
                        }
                        other => return Err(format!("invalid escape \\{other}")),
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err("control character in string".to_string());
                }
                c => out.push(c),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..4 {
            let c = self
                .bump()
                .ok_or_else(|| "short unicode escape".to_string())?;
            let digit = c
                .to_digit(16)
                .ok_or_else(|| "invalid unicode escape".to_string())?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err("invalid number".to_string());
        }
        Ok(Json::Number(self.chars[start..self.pos].iter().collect()))
    }

    fn parse_array(&mut self) -> Result<Json, String> {
        self.bump();
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            self.skip_ws();
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.bump() {
                Some(',') => continue,
                Some(']') => return Ok(Json::Array(items)),
                _ => return Err("expected ',' or ']' in array".to_string()),
            }
        }
    }

    fn parse_object(&mut self) -> Result<Json, String> {
        self.bump();
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bump() != Some(':') {
                return Err("expected ':' after object key".to_string());
            }
            self.skip_ws();
            let value = self.parse_value()?;
            entries.push((key, value));
            self.skip_ws();
            match self.bump() {
                Some(',') => continue,
                Some('}') => return Ok(Json::Object(entries)),
                _ => return Err("expected ',' or '}' in object".to_string()),
            }
        }
    }
}

fn parse_json(text: &str) -> Result<Json, String> {
    JsonParser::new(text).parse()
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_json(value: &Json, indent: usize, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Number(number) => out.push_str(number),
        Json::String(text) => write_json_string(text, out),
        Json::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
            } else {
                out.push_str("[\n");
                for (index, item) in items.iter().enumerate() {
                    out.push_str(&"  ".repeat(indent + 1));
                    write_json(item, indent + 1, out);
                    if index + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(indent));
                out.push(']');
            }
        }
        Json::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
            } else {
                out.push_str("{\n");
                for (index, (key, item)) in entries.iter().enumerate() {
                    out.push_str(&"  ".repeat(indent + 1));
                    write_json_string(key, out);
                    out.push_str(": ");
                    write_json(item, indent + 1, out);
                    if index + 1 < entries.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(indent));
                out.push('}');
            }
        }
    }
}

fn json_obj_get<'a>(entries: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn json_obj_get_str<'a>(entries: &'a [(String, Json)], key: &str) -> Option<&'a str> {
    match json_obj_get(entries, key) {
        Some(Json::String(value)) => Some(value.as_str()),
        _ => None,
    }
}

fn json_obj_set(entries: &mut Vec<(String, Json)>, key: &str, value: Json) {
    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == key) {
        *existing = value;
    } else {
        entries.push((key.to_string(), value));
    }
}

struct Manifest {
    value: Json,
    mirror_path: PathBuf,
    placeholders: Vec<String>,
}

fn load_manifest(repo: &Path) -> Result<Option<Manifest>, String> {
    let path = repo.join("instructions/AGENTS/agents-AGENTS.sync.json");
    if !path.is_file() {
        return Ok(None);
    }
    let text =
        fs::read_to_string(&path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let value =
        parse_json(&text).map_err(|e| format!("invalid JSON in {}: {e}", path.display()))?;
    let Json::Object(entries) = &value else {
        return Err("ERROR: sync manifest root must be a JSON object".to_string());
    };
    let mirror_rel = match json_obj_get(entries, "mirror_path") {
        Some(Json::String(value)) if !value.is_empty() => value.clone(),
        _ => return Err("ERROR: manifest missing mirror_path".to_string()),
    };
    let rel = Path::new(&mirror_rel);
    if rel.is_absolute()
        || rel
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(format!("ERROR: unsafe mirror_path: {mirror_rel}"));
    }
    let placeholders = match json_obj_get(entries, "sanitized_replacements") {
        None => Vec::new(),
        Some(Json::Array(items)) => {
            let mut values = Vec::new();
            for item in items {
                match item {
                    Json::String(value) if !value.is_empty() => values.push(value.clone()),
                    _ => {
                        return Err(
                            "ERROR: manifest sanitized_replacements must be a string array"
                                .to_string(),
                        )
                    }
                }
            }
            values
        }
        Some(_) => {
            return Err("ERROR: manifest sanitized_replacements must be a string array".to_string())
        }
    };
    let mirror_path = repo.join(rel);
    let repo_canon = fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    if let Ok(resolved) = fs::canonicalize(&mirror_path) {
        if !resolved.starts_with(&repo_canon) {
            return Err(format!(
                "ERROR: mirror_path escapes repository after symlink resolution: {mirror_rel}"
            ));
        }
    }
    if let Some(parent) = mirror_path.parent() {
        if parent.exists() {
            if let Ok(resolved_parent) = fs::canonicalize(parent) {
                if !resolved_parent.starts_with(&repo_canon) {
                    return Err(format!(
                        "ERROR: mirror_path escapes repository after symlink resolution: {mirror_rel}"
                    ));
                }
            }
        }
    }
    Ok(Some(Manifest {
        value,
        mirror_path,
        placeholders,
    }))
}

struct SanitizeRule {
    match_text: String,
    replacement: String,
}

fn add_rule_pair(
    pairs: &mut Vec<(String, String)>,
    match_text: &str,
    replacement: &str,
    placeholders: &[String],
) -> Result<(), String> {
    if match_text.is_empty() {
        return Err("ERROR: sanitization rule match must be non-empty".to_string());
    }
    if match_text == replacement {
        return Err("ERROR: sanitization rule must change the identifier".to_string());
    }
    if !placeholders.iter().any(|item| item == replacement) {
        return Err(format!(
            "ERROR: sanitization rule targets undeclared placeholder: {replacement}"
        ));
    }
    pairs.push((match_text.to_string(), replacement.to_string()));
    Ok(())
}

fn load_rules(
    repo: &Path,
    manifest: Option<&Manifest>,
) -> Result<Option<Vec<SanitizeRule>>, String> {
    let env_value = env::var("EXPORT_SANITIZE_RULES")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let data = if let Some(raw) = env_value {
        let stripped = raw.trim_start();
        if stripped.starts_with('{') || stripped.starts_with('[') {
            Some(
                parse_json(&raw)
                    .map_err(|e| format!("ERROR: invalid JSON in EXPORT_SANITIZE_RULES: {e}"))?,
            )
        } else {
            let path = PathBuf::from(&raw);
            if !path.is_file() {
                return Err(format!(
                    "ERROR: sanitization rules file not found: {}",
                    path.display()
                ));
            }
            let text = fs::read_to_string(&path)
                .map_err(|e| format!("ERROR: failed to read {}: {e}", path.display()))?;
            Some(
                parse_json(&text)
                    .map_err(|e| format!("ERROR: invalid JSON in {}: {e}", path.display()))?,
            )
        }
    } else {
        let path = repo.join("tools/export-instructions.sanitize.local.json");
        if path.is_file() {
            let text = fs::read_to_string(&path)
                .map_err(|e| format!("ERROR: failed to read {}: {e}", path.display()))?;
            Some(
                parse_json(&text)
                    .map_err(|e| format!("ERROR: invalid JSON in {}: {e}", path.display()))?,
            )
        } else {
            None
        }
    };
    let Some(data) = data else {
        return Ok(None);
    };
    let manifest = manifest.ok_or_else(|| {
        "ERROR: sanitization rules require instructions/AGENTS/agents-AGENTS.sync.json".to_string()
    })?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    match &data {
        Json::Object(entries) => {
            for (replacement, matches) in entries {
                match matches {
                    Json::String(match_text) => {
                        add_rule_pair(&mut pairs, match_text, replacement, &manifest.placeholders)?;
                    }
                    Json::Array(items) => {
                        for item in items {
                            match item {
                                Json::String(match_text) => {
                                    add_rule_pair(
                                        &mut pairs,
                                        match_text,
                                        replacement,
                                        &manifest.placeholders,
                                    )?;
                                }
                                _ => {
                                    return Err("ERROR: sanitization rule matches must be strings"
                                        .to_string())
                                }
                            }
                        }
                    }
                    _ => {
                        return Err("ERROR: sanitization rule matches must be a string or array"
                            .to_string())
                    }
                }
            }
        }
        Json::Array(items) => {
            for item in items {
                let Json::Object(fields) = item else {
                    return Err("ERROR: sanitization rule entry must be an object".to_string());
                };
                let match_value =
                    json_obj_get(fields, "match").or_else(|| json_obj_get(fields, "from"));
                let replace_value = json_obj_get(fields, "placeholder")
                    .or_else(|| json_obj_get(fields, "replace"))
                    .or_else(|| json_obj_get(fields, "to"));
                let match_text = match match_value {
                    Some(Json::String(value)) => value.as_str(),
                    _ => return Err("ERROR: sanitization rule match must be a string".to_string()),
                };
                let replacement = match replace_value {
                    Some(Json::String(value)) => value.as_str(),
                    _ => {
                        return Err("ERROR: sanitization rule replace must be a string".to_string())
                    }
                };
                add_rule_pair(&mut pairs, match_text, replacement, &manifest.placeholders)?;
            }
        }
        _ => return Err("ERROR: sanitization rules root must be an object or array".to_string()),
    }
    let mut rules: Vec<SanitizeRule> = Vec::new();
    for (match_text, replacement) in pairs {
        if let Some(existing) = rules.iter().find(|rule| rule.match_text == match_text) {
            if existing.replacement != replacement {
                return Err("ERROR: conflicting sanitization rules for identifier".to_string());
            }
            continue;
        }
        rules.push(SanitizeRule {
            match_text,
            replacement,
        });
    }
    rules.sort_by(|a, b| {
        b.match_text
            .len()
            .cmp(&a.match_text.len())
            .then_with(|| a.match_text.cmp(&b.match_text))
            .then_with(|| a.replacement.cmp(&b.replacement))
    });
    Ok(Some(rules))
}

fn sanitize_text(text: &str, rules: &[SanitizeRule]) -> String {
    let mut out = text.to_string();
    for rule in rules {
        out = out.replace(&rule.match_text, &rule.replacement);
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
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
                .wrapping_add(K[i])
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
    let mut out = String::new();
    for word in state {
        for byte in word.to_be_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

fn utc_now_rfc3339() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86400);
    let remainder = seconds.rem_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    let hour = remainder / 3600;
    let minute = (remainder % 3600) / 60;
    let second = remainder % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+00:00")
}

fn write_atomic(path: &Path, data: &[u8], mode_src: Option<&Path>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("mkdir failed for {}: {e}", parent.display()))?;
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("tmp");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp = path.with_file_name(format!(".{name}.tmp-{}-{nanos}", std::process::id()));
    fs::write(&tmp, data).map_err(|e| format!("write failed for {}: {e}", tmp.display()))?;
    if let Some(src) = mode_src {
        if let Err(e) = copy_permissions(src, &tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first_error) => {
            if path.exists() {
                let _ = fs::remove_file(path);
                if let Err(second_error) = fs::rename(&tmp, path) {
                    let _ = fs::remove_file(&tmp);
                    return Err(format!(
                        "rename failed: {} -> {}: {second_error} (after {first_error})",
                        tmp.display(),
                        path.display()
                    ));
                }
                Ok(())
            } else {
                let _ = fs::remove_file(&tmp);
                Err(format!(
                    "rename failed: {} -> {}: {first_error}",
                    tmp.display(),
                    path.display()
                ))
            }
        }
    }
}

fn agents_no_rules_safe(manifest: &Manifest, raw: &[u8], dst: &Path) -> bool {
    let Ok(existing) = fs::read(dst) else {
        return false;
    };
    if existing != raw {
        return false;
    }
    let Json::Object(entries) = &manifest.value else {
        return false;
    };
    let raw_sha = sha256_hex(raw);
    let mirror_sha = sha256_hex(&existing);
    json_obj_get_str(entries, "source_sha256") == Some(raw_sha.as_str())
        && json_obj_get_str(entries, "mirror_sha256") == Some(mirror_sha.as_str())
}

fn update_manifest(
    manifest: &mut Manifest,
    raw: &[u8],
    out: &[u8],
    path: &Path,
) -> Result<(), String> {
    let Json::Object(entries) = &mut manifest.value else {
        return Err("ERROR: sync manifest root must be a JSON object".to_string());
    };
    json_obj_set(entries, "source_sha256", Json::String(sha256_hex(raw)));
    json_obj_set(entries, "mirror_sha256", Json::String(sha256_hex(out)));
    json_obj_set(entries, "synced_at", Json::String(utc_now_rfc3339()));
    let mut text = String::new();
    write_json(&manifest.value, 0, &mut text);
    text.push('\n');
    let mode_src = if path.exists() { Some(path) } else { None };
    write_atomic(path, text.as_bytes(), mode_src)
}

fn resolve_workspace_agents(home: &Path) -> PathBuf {
    for key in ["WORKSPACE_AGENTS_MD", "DSH_WORKSPACE_AGENTS_MD"] {
        if let Some(value) = env::var_os(key).filter(|value| !value.is_empty()) {
            return PathBuf::from(value);
        }
    }
    let primary = home.join("work/repos/AGENTS.md");
    let fallback = home.join("work/AGENTS.md");
    if primary.is_file() || !fallback.is_file() {
        primary
    } else {
        fallback
    }
}

fn run_agents_sync_gate(repo: &Path) -> Result<(), String> {
    println!("== agents-AGENTS.sync.json ゲート ==");
    let script = repo.join("tools/check-agents-sync.sh");
    let status = Command::new("bash")
        .arg(&script)
        .status()
        .map_err(|e| format!("check-agents-sync spawn failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("check-agents-sync gate failed".to_string())
    }
}

fn files_equal(a: &Path, b: &Path) -> bool {
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

#[cfg(unix)]
fn copy_permissions(src: &Path, dst: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::metadata(src) {
        fs::set_permissions(dst, fs::Permissions::from_mode(meta.permissions().mode()))
            .map_err(|e| format!("set permissions failed for {}: {e}", dst.display()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn copy_permissions(_src: &Path, _dst: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn create_symlink(target: &Path, dst: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, dst)
}

#[cfg(not(unix))]
fn create_symlink(_target: &Path, _dst: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "symlink is unsupported on this platform",
    ))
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
        create_symlink(&target, dst)
            .map_err(|e| format!("symlink failed: {}: {e}", dst.display()))?;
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

fn print_bytes_status(
    src: &Path,
    dst: &Path,
    repo: &Path,
    apply: bool,
    data: &[u8],
) -> Result<(), String> {
    let rel = dst.strip_prefix(repo).unwrap_or(dst).display().to_string();
    if fs::read(dst).ok().as_deref() == Some(data) {
        println!("  [同一] {rel}");
        return Ok(());
    }
    println!("  [更新] {rel}");
    if apply {
        write_atomic(dst, data, Some(src))?;
    }
    Ok(())
}

fn scan_secret_patterns(
    text: &str,
    user: Option<&str>,
    denylist: &[String],
    sanitize_matches: &[&str],
) -> Vec<&'static str> {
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
    for entry in sanitize_matches {
        if !entry.is_empty() && text.contains(entry) {
            hits.push("private-repo");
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

fn secret_scan(repo: &Path, home: &Path, sanitize_matches: &[&str]) -> Result<(), String> {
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
        let text = String::from_utf8_lossy(&fs::read(&path).unwrap_or_default()).into_owned();
        for label in scan_secret_patterns(&text, user, &denylist, sanitize_matches) {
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

    let mut manifest = match load_manifest(&repo) {
        Ok(value) => value,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let rules = match load_rules(&repo, manifest.as_ref()) {
        Ok(value) => value,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let mirror_path = manifest
        .as_ref()
        .map(|item| item.mirror_path.clone())
        .unwrap_or_else(|| repo.join("instructions/AGENTS/agents-AGENTS.md"));
    let workspace_src = resolve_workspace_agents(&home);
    let manifest_path = repo.join("instructions/AGENTS/agents-AGENTS.sync.json");

    println!("== AGENTS.md ==");
    let agents = [
        (
            home.join(".config/opencode/AGENTS.md"),
            repo.join("instructions/AGENTS/config-opencode-AGENTS.md"),
            false,
        ),
        (
            home.join(".codex/AGENTS.md"),
            repo.join("instructions/AGENTS/codex-AGENTS.md"),
            false,
        ),
        (home.join(".agents/AGENTS.md"), mirror_path, true),
        (
            workspace_src,
            repo.join("instructions/AGENTS/workspace-AGENTS.md"),
            false,
        ),
    ];
    let mut agents_meta: Option<(Vec<u8>, Vec<u8>)> = None;
    for (src, dst, is_agents) in &agents {
        if !src.is_file() {
            println!("  [省略] ソースなし: {}", src.display());
            continue;
        }
        let raw = match fs::read(src) {
            Ok(value) => value,
            Err(e) => {
                eprintln!("read failed for {}: {e}", src.display());
                return ExitCode::from(1);
            }
        };
        let out = if *is_agents {
            let Some(manifest_ref) = manifest.as_ref() else {
                eprintln!("ERROR: missing instructions/AGENTS/agents-AGENTS.sync.json");
                return ExitCode::from(1);
            };
            if manifest_ref.placeholders.is_empty() {
                eprintln!("ERROR: manifest sanitized_replacements is empty");
                return ExitCode::from(1);
            }
            if let Some(rules_ref) = rules.as_ref() {
                match std::str::from_utf8(&raw) {
                    Ok(text) => sanitize_text(text, rules_ref).into_bytes(),
                    Err(e) => {
                        eprintln!("ERROR: canonical AGENTS.md is not valid UTF-8: {e}");
                        return ExitCode::from(1);
                    }
                }
            } else if agents_no_rules_safe(manifest_ref, &raw, dst) {
                raw.clone()
            } else {
                eprintln!(
                    "ERROR: sanitization rules are not configured; set EXPORT_SANITIZE_RULES \
                     or create tools/export-instructions.sanitize.local.json"
                );
                return ExitCode::from(1);
            }
        } else if let (Some(rules_ref), Some(_)) = (rules.as_ref(), manifest.as_ref()) {
            match std::str::from_utf8(&raw) {
                Ok(text) => sanitize_text(text, rules_ref).into_bytes(),
                Err(_) => raw.clone(),
            }
        } else {
            raw.clone()
        };
        if let Err(e) = print_bytes_status(src, dst, &repo, apply, &out) {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
        if *is_agents {
            agents_meta = Some((raw, out));
        }
    }
    if apply {
        if let Some((raw, out)) = &agents_meta {
            if let Some(manifest_mut) = manifest.as_mut() {
                if let Err(e) = update_manifest(manifest_mut, raw, out, &manifest_path) {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            }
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
        let rule_matches: Vec<&str> = rules
            .as_ref()
            .map(|items| items.iter().map(|rule| rule.match_text.as_str()).collect())
            .unwrap_or_default();
        if let Err(e) = secret_scan(&repo, &home, &rule_matches) {
            if e != "secret scan failed" {
                eprintln!("{e}");
            }
            return ExitCode::from(2);
        }
        if manifest_path.is_file() {
            if let Err(e) = run_agents_sync_gate(&repo) {
                eprintln!("{e}");
                return ExitCode::from(1);
            }
        }
        if commit {
            if !manifest_path.is_file() {
                if let Err(e) = run_agents_sync_gate(&repo) {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            }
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
            if let Err(e) = run_agents_sync_gate(&repo) {
                eprintln!("{e}");
                return ExitCode::from(1);
            }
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
