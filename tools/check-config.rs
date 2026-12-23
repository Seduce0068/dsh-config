//! dsh-config の設定例・リンクの静的検証（JSONC/テンプレート対応、std のみ）。
//!
//! --restored <dir> を付けると展開済みツリーのプレースホルダ残存を検査する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const SKIP_DIRS: [&str; 2] = ["node_modules", ".git"];

const PLACEHOLDERS: [&str; 41] = [
    "<home>",
    "<host>",
    "<tailnet>",
    "<TAILNET_IP>",
    "<private-ip>",
    "<PUBLIC_IP>",
    "<account>",
    "<email>",
    "<bridge-id>",
    "<pid>",
    "<gpu>",
    "<disk>",
    "<cpu>",
    "<memory>",
    "<router>",
    "<phone>",
    "<carrier>",
    "<label>",
    "<disk-uuid>",
    "<ipv6>",
    "<private-repo>",
    "<count>",
    "<commit>",
    "<driver>",
    "<vram>",
    "<size>",
    "<mount>",
    "<motherboard>",
    "<chassis>",
    "<REDACTED>",
    "<avail>",
    "<available>",
    "<cache>",
    "<diskpart>",
    "<free>",
    "<fstype>",
    "<iface>",
    "<pct>",
    "<shared>",
    "<swap>",
    "<used>",
];

const RESTORED_EXTS: [&str; 16] = [
    "json", "jsonc", "yml", "yaml", "sh", "service", "py", "js", "mjs", "ts", "tsx", "toml",
    "example", "timer", "login", "staging",
];

fn usage() {
    eprintln!("usage: check-config.rs [--restored <dir>]");
}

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

fn walk_files(root: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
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
            let skip = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| SKIP_DIRS.contains(&n))
                .unwrap_or(false);
            if !skip {
                walk_files(&path, out);
            }
        } else if meta.is_file() {
            out.push(path);
        } else if meta.is_symlink() {
            if let Ok(target_meta) = fs::metadata(&path) {
                if target_meta.is_file() {
                    out.push(path);
                }
            }
        }
    }
}

fn read_lossy(path: &Path) -> String {
    String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned()
}

fn rel_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

// ---------------------------------------------------------------------------
// JSONC stripping and JSON validation
// ---------------------------------------------------------------------------

fn strip_jsonc(t: &str) -> String {
    let chars: Vec<char> = t.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(t.len());
    let mut i = 0usize;
    let mut in_str = false;
    while i < n {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < n {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < n && chars[i + 1] == '/' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < n && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < n && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> JsonParser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            b: s.as_bytes(),
            i: 0,
        }
    }

    fn err(&self, msg: &str) -> String {
        let pos = self.i.min(self.b.len());
        let mut line = 1usize;
        let mut last_nl = 0usize;
        for (idx, &c) in self.b[..pos].iter().enumerate() {
            if c == b'\n' {
                line += 1;
                last_nl = idx + 1;
            }
        }
        let col = pos - last_nl + 1;
        format!("{msg}: line {line} column {col}")
    }

    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn parse_document(&mut self) -> Result<(), String> {
        self.skip_ws();
        self.parse_value(0)?;
        self.skip_ws();
        if self.i != self.b.len() {
            return Err(self.err("Extra data"));
        }
        Ok(())
    }

    fn parse_value(&mut self, depth: usize) -> Result<(), String> {
        if depth > 512 {
            return Err(self.err("nesting too deep"));
        }
        self.skip_ws();
        let c = *self
            .b
            .get(self.i)
            .ok_or_else(|| self.err("Expecting value"))?;
        match c {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string(),
            b't' => self.expect_literal(b"true"),
            b'f' => self.expect_literal(b"false"),
            b'n' => self.expect_literal(b"null"),
            b'N' => self.expect_literal(b"NaN"),
            b'I' => self.expect_literal(b"Infinity"),
            b'-' => {
                if self.b[self.i..].starts_with(b"-Infinity") {
                    self.i += "-Infinity".len();
                    Ok(())
                } else {
                    self.parse_number()
                }
            }
            b'0'..=b'9' => self.parse_number(),
            _ => Err(self.err("Expecting value")),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.b[self.i..].starts_with(lit) {
            self.i += lit.len();
            Ok(())
        } else {
            Err(self.err("Expecting value"))
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<(), String> {
        self.i += 1;
        self.skip_ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(());
        }
        loop {
            self.skip_ws();
            if self.b.get(self.i) != Some(&b'"') {
                return Err(self.err("Expecting property name enclosed in double quotes"));
            }
            self.parse_string()?;
            self.skip_ws();
            if self.b.get(self.i) != Some(&b':') {
                return Err(self.err("Expecting ':' delimiter"));
            }
            self.i += 1;
            self.parse_value(depth)?;
            self.skip_ws();
            match self.b.get(self.i) {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b'}') => {
                    self.i += 1;
                    return Ok(());
                }
                _ => return Err(self.err("Expecting ',' delimiter")),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<(), String> {
        self.i += 1;
        self.skip_ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(());
        }
        loop {
            self.parse_value(depth)?;
            self.skip_ws();
            match self.b.get(self.i) {
                Some(b',') => {
                    self.i += 1;
                }
                Some(b']') => {
                    self.i += 1;
                    return Ok(());
                }
                _ => return Err(self.err("Expecting ',' delimiter")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<(), String> {
        self.i += 1;
        loop {
            let c = match self.b.get(self.i) {
                Some(&c) => c,
                None => return Err(self.err("Unterminated string")),
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(());
                }
                b'\\' => {
                    self.i += 1;
                    let esc = *self
                        .b
                        .get(self.i)
                        .ok_or_else(|| self.err("Invalid escape"))?;
                    match esc {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                            self.i += 1;
                        }
                        b'u' => {
                            self.i += 1;
                            for _ in 0..4 {
                                let h = *self
                                    .b
                                    .get(self.i)
                                    .ok_or_else(|| self.err("Invalid \\u escape"))?;
                                if !h.is_ascii_hexdigit() {
                                    return Err(self.err("Invalid \\u escape"));
                                }
                                self.i += 1;
                            }
                        }
                        _ => return Err(self.err("Invalid escape")),
                    }
                }
                c if c < 0x20 => return Err(self.err("Invalid control character")),
                _ => self.i += 1,
            }
        }
    }

    fn parse_number(&mut self) -> Result<(), String> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        match self.b.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(c) if (b'1'..=b'9').contains(c) => {
                while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            _ => return Err(self.err("Expecting value")),
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            if !matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                return Err(self.err("Expecting value"));
            }
            while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                return Err(self.err("Expecting value"));
            }
            while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if self.i == start {
            return Err(self.err("Expecting value"));
        }
        Ok(())
    }
}

fn validate_jsonc(text: &str) -> Result<(), String> {
    let stripped = strip_jsonc(text);
    JsonParser::new(&stripped).parse_document()
}

// ---------------------------------------------------------------------------
// YAML subset validator (block/flow structure, quotes, tags, block scalars)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum LineKind {
    Blank,
    Comment,
    Content(usize),
}

fn line_info(line: &str) -> Result<LineKind, String> {
    let b = line.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b' ' | b'\r' => i += 1,
            b'\t' => {
                if b[i + 1..].iter().all(|c| matches!(c, b' ' | b'\t' | b'\r')) {
                    return Ok(LineKind::Blank);
                }
                return Err("tab character used for indentation".to_string());
            }
            _ => break,
        }
    }
    if i >= b.len() {
        return Ok(LineKind::Blank);
    }
    if b[i] == b'#' {
        return Ok(LineKind::Comment);
    }
    Ok(LineKind::Content(i))
}

fn skip_ignorable(lines: &[String], mut idx: usize) -> Result<usize, String> {
    while idx < lines.len() {
        match line_info(&lines[idx])? {
            LineKind::Blank | LineKind::Comment => idx += 1,
            LineKind::Content(_) => break,
        }
    }
    Ok(idx)
}

fn skip_spaces_tabs(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    i
}

fn starts_sequence(b: &[u8], indent: usize) -> bool {
    if b.get(indent) != Some(&b'-') {
        return false;
    }
    match b.get(indent + 1) {
        None => true,
        Some(&c) => c == b' ' || c == b'\t' || c == b'#',
    }
}

fn find_mapping_colon(line: &str, start: usize) -> Result<Option<usize>, String> {
    let b = line.as_bytes();
    if start >= b.len() {
        return Ok(None);
    }
    if b[start] == b'\'' || b[start] == b'"' {
        let quote = b[start];
        let mut i = start + 1;
        let mut closed = false;
        while i < b.len() {
            if quote == b'\'' {
                if b[i] == b'\'' {
                    if i + 1 < b.len() && b[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    closed = true;
                    break;
                }
            } else if b[i] == b'\\' {
                i += 2;
                continue;
            } else if b[i] == b'"' {
                i += 1;
                closed = true;
                break;
            }
            i += 1;
        }
        if !closed {
            return Err("unterminated quoted mapping key".to_string());
        }
        let j = skip_spaces_tabs(b, i);
        if b.get(j) == Some(&b':') {
            return Ok(Some(j));
        }
        return Ok(None);
    }
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        if c == b':' && (i + 1 == b.len() || matches!(b.get(i + 1), Some(b' ' | b'\t'))) {
            return Ok(Some(i));
        }
        if c == b'#' && (i == start || matches!(b.get(i - 1), Some(b' ' | b'\t'))) {
            break;
        }
        i += 1;
    }
    Ok(None)
}

fn validate_trailing_after_value(rest: &[u8]) -> Result<(), String> {
    let mut i = 0usize;
    while i < rest.len() && (rest[i] == b' ' || rest[i] == b'\t' || rest[i] == b'\r') {
        i += 1;
    }
    if i == rest.len() || rest[i] == b'#' {
        Ok(())
    } else {
        Err("unexpected text after scalar".to_string())
    }
}

fn validate_block_scalar_header(rest: &[u8]) -> Result<(), String> {
    let mut j = 1usize;
    let mut chomp = false;
    let mut digit = false;
    while j < rest.len() {
        match rest[j] {
            b'+' | b'-' if !chomp => {
                chomp = true;
                j += 1;
            }
            b'1'..=b'9' if !digit => {
                digit = true;
                j += 1;
            }
            c if c == b' ' || c == b'\t' || c == b'#' || c == b'\r' => break,
            _ => return Err("invalid block scalar header".to_string()),
        }
    }
    let tail = &rest[j..];
    let mut k = 0usize;
    while k < tail.len() && matches!(tail[k], b' ' | b'\t' | b'\r') {
        k += 1;
    }
    if k == tail.len() || tail[k] == b'#' {
        Ok(())
    } else {
        Err("unexpected text after block scalar header".to_string())
    }
}

struct FlowCursor<'a> {
    lines: &'a [String],
    li: usize,
    pos: usize,
}

impl<'a> FlowCursor<'a> {
    fn new(lines: &'a [String], li: usize, pos: usize) -> Self {
        Self { lines, li, pos }
    }

    fn at_end(&self) -> bool {
        self.li >= self.lines.len()
    }

    fn line(&self) -> &[u8] {
        self.lines[self.li].as_bytes()
    }

    fn peek(&self) -> Option<u8> {
        if self.at_end() {
            return None;
        }
        self.line().get(self.pos).copied()
    }

    fn advance(&mut self) {
        if !self.at_end() {
            let len = self.line().len();
            if self.pos < len {
                self.pos += 1;
            }
        }
    }

    fn skip_ws(&mut self) {
        loop {
            if self.at_end() {
                return;
            }
            let b = self.line();
            if self.pos >= b.len() {
                self.li += 1;
                self.pos = 0;
                continue;
            }
            match b[self.pos] {
                b' ' | b'\t' | b'\r' => self.pos += 1,
                b'#' => {
                    self.li += 1;
                    self.pos = 0;
                }
                _ => return,
            }
        }
    }
}

fn parse_flow_single(c: &mut FlowCursor) -> Result<(), String> {
    c.advance();
    loop {
        let b = match c.peek() {
            Some(b) => b,
            None => {
                if c.li + 1 >= c.lines.len() {
                    return Err("unterminated single-quoted scalar".to_string());
                }
                c.li += 1;
                c.pos = 0;
                continue;
            }
        };
        if b == b'\'' {
            c.advance();
            if c.peek() == Some(b'\'') {
                c.advance();
                continue;
            }
            return Ok(());
        }
        c.advance();
    }
}

fn parse_flow_double(c: &mut FlowCursor) -> Result<(), String> {
    c.advance();
    loop {
        let b = match c.peek() {
            Some(b) => b,
            None => {
                if c.li + 1 >= c.lines.len() {
                    return Err("unterminated double-quoted scalar".to_string());
                }
                c.li += 1;
                c.pos = 0;
                continue;
            }
        };
        if b == b'\\' {
            c.advance();
            if c.peek().is_none() {
                if c.li + 1 >= c.lines.len() {
                    return Err("unterminated escape".to_string());
                }
                c.li += 1;
                c.pos = 0;
            } else {
                c.advance();
            }
            continue;
        }
        if b == b'"' {
            c.advance();
            return Ok(());
        }
        c.advance();
    }
}

fn parse_flow_alias(c: &mut FlowCursor) -> Result<(), String> {
    c.advance();
    let mut count = 0usize;
    while let Some(b) = c.peek() {
        if matches!(b, b' ' | b'\t' | b'\r' | b',' | b']' | b'}' | b':' | b'#') {
            break;
        }
        c.advance();
        count += 1;
    }
    if count == 0 {
        return Err("empty alias".to_string());
    }
    Ok(())
}

fn parse_flow_plain(c: &mut FlowCursor) -> Result<(), String> {
    let mut count = 0usize;
    let mut prev_space = true;
    loop {
        let b = match c.peek() {
            Some(b) => b,
            None => break,
        };
        if matches!(b, b',' | b']' | b'}') {
            break;
        }
        if b == b':' {
            let line = c.line();
            let next = line.get(c.pos + 1).copied();
            if matches!(next, None | Some(b' ' | b'\t' | b'\r' | b',' | b']' | b'}')) {
                return Err("mapping values are not allowed here".to_string());
            }
        }
        if b == b'#' && prev_space {
            break;
        }
        prev_space = b == b' ' || b == b'\t';
        c.advance();
        count += 1;
    }
    if count == 0 {
        return Err("empty flow scalar".to_string());
    }
    Ok(())
}

fn parse_flow_value(c: &mut FlowCursor) -> Result<(), String> {
    c.skip_ws();
    loop {
        let b = match c.peek() {
            Some(b) => b,
            None => return Err("unexpected end of flow collection".to_string()),
        };
        if b == b'!' || b == b'&' {
            c.advance();
            if b == b'!' && c.peek() == Some(b'<') {
                c.advance();
                let mut found = false;
                while let Some(x) = c.peek() {
                    c.advance();
                    if x == b'>' {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err("unterminated tag".to_string());
                }
            } else {
                while let Some(x) = c.peek() {
                    if matches!(x, b' ' | b'\t' | b'\r' | b',' | b'[' | b']' | b'{' | b'}') {
                        break;
                    }
                    c.advance();
                }
            }
            c.skip_ws();
            continue;
        }
        break;
    }
    let b = c
        .peek()
        .ok_or_else(|| "unexpected end of flow collection".to_string())?;
    match b {
        b'[' => parse_flow_seq(c),
        b'{' => parse_flow_map(c),
        b'\'' => parse_flow_single(c),
        b'"' => parse_flow_double(c),
        b'*' => parse_flow_alias(c),
        b',' | b']' | b'}' => Err("unexpected flow delimiter".to_string()),
        _ => parse_flow_plain(c),
    }
}

fn parse_flow_seq(c: &mut FlowCursor) -> Result<(), String> {
    c.advance();
    c.skip_ws();
    if c.peek() == Some(b']') {
        c.advance();
        return Ok(());
    }
    loop {
        parse_flow_value(c)?;
        c.skip_ws();
        match c.peek() {
            Some(b',') => {
                c.advance();
                c.skip_ws();
                if c.peek() == Some(b']') {
                    c.advance();
                    return Ok(());
                }
            }
            Some(b']') => {
                c.advance();
                return Ok(());
            }
            _ => return Err("expected ',' or ']' in flow sequence".to_string()),
        }
    }
}

fn parse_flow_key(c: &mut FlowCursor) -> Result<(), String> {
    c.skip_ws();
    match c.peek() {
        Some(b'"') => parse_flow_double(c),
        Some(b'\'') => parse_flow_single(c),
        Some(b'[') | Some(b'{') => parse_flow_value(c),
        Some(b'*') => parse_flow_alias(c),
        Some(b'!') | Some(b'&') => parse_flow_value(c),
        Some(_) => {
            let mut count = 0usize;
            while let Some(b) = c.peek() {
                if matches!(b, b':' | b',' | b']' | b'}') {
                    break;
                }
                if !matches!(b, b' ' | b'\t' | b'\r') {
                    count += 1;
                }
                c.advance();
            }
            if count == 0 {
                return Err("empty flow mapping key".to_string());
            }
            Ok(())
        }
        None => Err("unexpected end of flow mapping".to_string()),
    }
}

fn parse_flow_map(c: &mut FlowCursor) -> Result<(), String> {
    c.advance();
    c.skip_ws();
    if c.peek() == Some(b'}') {
        c.advance();
        return Ok(());
    }
    loop {
        parse_flow_key(c)?;
        c.skip_ws();
        if c.peek() != Some(b':') {
            return Err("expected ':' in flow mapping".to_string());
        }
        c.advance();
        parse_flow_value(c)?;
        c.skip_ws();
        match c.peek() {
            Some(b',') => {
                c.advance();
                c.skip_ws();
                if c.peek() == Some(b'}') {
                    c.advance();
                    return Ok(());
                }
            }
            Some(b'}') => {
                c.advance();
                return Ok(());
            }
            _ => return Err("expected ',' or '}' in flow mapping".to_string()),
        }
    }
}

fn parse_flow_at(lines: &[String], li: usize, pos: usize) -> Result<usize, String> {
    let mut cursor = FlowCursor::new(lines, li, pos);
    parse_flow_value(&mut cursor)?;
    if !cursor.at_end() {
        let rest = &cursor.line()[cursor.pos..];
        validate_trailing_after_value(rest)?;
    }
    Ok(cursor.li + 1)
}

fn parse_block_quoted(
    lines: &[String],
    li: usize,
    pos: usize,
    parent_indent: isize,
) -> Result<usize, String> {
    let quote = lines[li].as_bytes()[pos];
    let mut cur_line = li;
    let mut p = pos + 1;
    loop {
        if cur_line >= lines.len() {
            return Err("unterminated quoted scalar".to_string());
        }
        let b = lines[cur_line].as_bytes();
        if p >= b.len() {
            cur_line += 1;
            p = 0;
            if cur_line >= lines.len() {
                return Err("unterminated quoted scalar".to_string());
            }
            let nb = lines[cur_line].as_bytes();
            if !nb.iter().all(|c| matches!(c, b' ' | b'\t' | b'\r')) {
                let mut ind = 0usize;
                while ind < nb.len() && nb[ind] == b' ' {
                    ind += 1;
                }
                if nb.get(ind) == Some(&b'\t') {
                    return Err("tab character used for indentation".to_string());
                }
                if ind as isize <= parent_indent {
                    return Err("multiline quoted scalar is not indented".to_string());
                }
            }
            continue;
        }
        if quote == b'\'' {
            if b[p] == b'\'' {
                if p + 1 < b.len() && b[p + 1] == b'\'' {
                    p += 2;
                    continue;
                }
                validate_trailing_after_value(&b[p + 1..])?;
                return Ok(cur_line + 1);
            }
            p += 1;
        } else if b[p] == b'\\' {
            if p + 1 < b.len() {
                p += 2;
            } else {
                p = b.len();
            }
        } else if b[p] == b'"' {
            validate_trailing_after_value(&b[p + 1..])?;
            return Ok(cur_line + 1);
        } else {
            p += 1;
        }
    }
}

fn parse_value_inline(
    lines: &[String],
    li: usize,
    value_pos: usize,
    parent_indent: isize,
    allow_same_seq: bool,
) -> Result<usize, String> {
    fn nested_value(
        lines: &[String],
        li: usize,
        parent_indent: isize,
        allow_same_seq: bool,
    ) -> Result<usize, String> {
        let ni = skip_ignorable(lines, li + 1)?;
        if ni >= lines.len() {
            return Ok(ni);
        }
        let nind = match line_info(&lines[ni])? {
            LineKind::Content(i) => i,
            _ => return Ok(ni),
        };
        let nb = lines[ni].as_bytes();
        let is_child = nind as isize > parent_indent
            || (allow_same_seq && nind as isize == parent_indent && starts_sequence(nb, nind));
        if is_child {
            parse_node(lines, ni)
        } else {
            Ok(ni)
        }
    }

    let b = lines[li].as_bytes();
    let mut pos = skip_spaces_tabs(b, value_pos);
    loop {
        if pos >= b.len() || b[pos] == b'#' {
            return nested_value(lines, li, parent_indent, allow_same_seq);
        }
        let c = b[pos];
        if c == b'!' || c == b'&' {
            let mut j = pos + 1;
            if c == b'!' && b.get(j) == Some(&b'<') {
                j += 1;
                while j < b.len() && b[j] != b'>' {
                    j += 1;
                }
                if j >= b.len() {
                    return Err("unterminated tag".to_string());
                }
                j += 1;
            } else {
                while j < b.len()
                    && !matches!(b[j], b' ' | b'\t' | b',' | b'[' | b']' | b'{' | b'}')
                {
                    j += 1;
                }
            }
            pos = skip_spaces_tabs(b, j);
            continue;
        }
        break;
    }
    let c = b[pos];
    if c == b'|' || c == b'>' {
        validate_block_scalar_header(&b[pos..])?;
        let mut cur = li + 1;
        while cur < lines.len() {
            let lb = lines[cur].as_bytes();
            if lb.iter().all(|x| matches!(x, b' ' | b'\t' | b'\r')) {
                cur += 1;
                continue;
            }
            let mut ind = 0usize;
            while ind < lb.len() && lb[ind] == b' ' {
                ind += 1;
            }
            if ind as isize > parent_indent {
                cur += 1;
            } else {
                break;
            }
        }
        return Ok(cur);
    }
    if c == b'[' || c == b'{' {
        return parse_flow_at(lines, li, pos);
    }
    if c == b'\'' || c == b'"' {
        return parse_block_quoted(lines, li, pos, parent_indent);
    }
    if c == b'*' {
        let mut j = pos + 1;
        while j < b.len() && !matches!(b[j], b' ' | b'\t' | b'#' | b',' | b']' | b'}') {
            j += 1;
        }
        if j == pos + 1 {
            return Err("empty alias".to_string());
        }
        validate_trailing_after_value(&b[j..])?;
        return Ok(li + 1);
    }
    let mut i = pos;
    while i < b.len() {
        let x = b[i];
        if x == b'#' && (i == pos || matches!(b.get(i - 1), Some(b' ' | b'\t'))) {
            break;
        }
        if x == b':' && matches!(b.get(i + 1), Some(b' ' | b'\t')) {
            return Err("mapping values are not allowed here".to_string());
        }
        i += 1;
    }
    let mut cur = li + 1;
    loop {
        let ni = skip_ignorable(lines, cur)?;
        if ni >= lines.len() {
            cur = ni;
            break;
        }
        let ind = match line_info(&lines[ni])? {
            LineKind::Content(i) => i,
            _ => {
                cur = ni;
                break;
            }
        };
        if ind as isize <= parent_indent {
            cur = ni;
            break;
        }
        let lb = lines[ni].as_bytes();
        let mut k = ind;
        while k < lb.len() {
            let x = lb[k];
            if x == b'#' && (k == ind || matches!(lb.get(k - 1), Some(b' ' | b'\t'))) {
                break;
            }
            if x == b':' && matches!(lb.get(k + 1), Some(b' ' | b'\t')) {
                return Err("mapping values are not allowed here".to_string());
            }
            k += 1;
        }
        cur = ni + 1;
    }
    Ok(cur)
}

fn parse_mapping_entry_with_colon(
    lines: &[String],
    li: usize,
    entry_indent: usize,
    start_byte: usize,
    colon: usize,
) -> Result<usize, String> {
    let b = lines[li].as_bytes();
    let mut ks = start_byte;
    let mut ke = colon;
    while ks < ke && matches!(b[ks], b' ' | b'\t') {
        ks += 1;
    }
    while ke > ks && matches!(b[ke - 1], b' ' | b'\t') {
        ke -= 1;
    }
    if ks >= ke {
        return Err("empty mapping key".to_string());
    }
    let value_pos = skip_spaces_tabs(b, colon + 1);
    parse_value_inline(lines, li, value_pos, entry_indent as isize, true)
}

fn parse_mapping(lines: &[String], mut idx: usize, indent: usize) -> Result<usize, String> {
    loop {
        idx = skip_ignorable(lines, idx)?;
        if idx >= lines.len() {
            return Ok(idx);
        }
        let ind = match line_info(&lines[idx])? {
            LineKind::Content(i) => i,
            _ => {
                idx += 1;
                continue;
            }
        };
        if ind < indent {
            return Ok(idx);
        }
        if ind > indent {
            return Err("unexpected indentation in mapping".to_string());
        }
        let b = lines[idx].as_bytes();
        if starts_sequence(b, ind) {
            return Err("sequence entry not allowed in mapping".to_string());
        }
        let colon = find_mapping_colon(&lines[idx], ind)?
            .ok_or_else(|| "expected mapping key".to_string())?;
        idx = parse_mapping_entry_with_colon(lines, idx, ind, ind, colon)?;
    }
}

fn parse_sequence(lines: &[String], mut idx: usize, indent: usize) -> Result<usize, String> {
    loop {
        idx = skip_ignorable(lines, idx)?;
        if idx >= lines.len() {
            return Ok(idx);
        }
        let ind = match line_info(&lines[idx])? {
            LineKind::Content(i) => i,
            _ => {
                idx += 1;
                continue;
            }
        };
        if ind < indent {
            return Ok(idx);
        }
        if ind > indent {
            return Err("unexpected indentation in sequence".to_string());
        }
        let b = lines[idx].as_bytes();
        if !starts_sequence(b, ind) {
            return Ok(idx);
        }
        let mut p = ind + 1;
        while p < b.len() && matches!(b[p], b' ' | b'\t') {
            p += 1;
        }
        if p >= b.len() || b[p] == b'#' {
            let ni = skip_ignorable(lines, idx + 1)?;
            if ni >= lines.len() {
                idx = ni;
                continue;
            }
            let nind = match line_info(&lines[ni])? {
                LineKind::Content(i) => i,
                _ => {
                    idx = ni;
                    continue;
                }
            };
            if nind > ind {
                idx = parse_node(lines, ni)?;
            } else {
                idx = ni;
            }
            continue;
        }
        if !matches!(b.get(p), Some(b'[' | b'{')) {
            if let Some(colon) = find_mapping_colon(&lines[idx], p)? {
                let j = p;
                idx = parse_mapping_entry_with_colon(lines, idx, j, p, colon)?;
                idx = parse_mapping(lines, idx, j)?;
                continue;
            }
        }
        idx = parse_value_inline(lines, idx, p, ind as isize, false)?;
    }
}

fn parse_node(lines: &[String], idx: usize) -> Result<usize, String> {
    let idx = skip_ignorable(lines, idx)?;
    if idx >= lines.len() {
        return Ok(idx);
    }
    let ind = match line_info(&lines[idx])? {
        LineKind::Content(i) => i,
        _ => return Ok(idx + 1),
    };
    let b = lines[idx].as_bytes();
    if starts_sequence(b, ind) {
        return parse_sequence(lines, idx, ind);
    }
    if matches!(b.get(ind), Some(b'[' | b'{')) {
        return parse_value_inline(lines, idx, ind, ind as isize - 1, false);
    }
    if find_mapping_colon(&lines[idx], ind)?.is_some() {
        return parse_mapping(lines, idx, ind);
    }
    parse_value_inline(lines, idx, ind, ind as isize - 1, false)
}

fn is_document_marker(line: &str, marker: &str) -> bool {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix(marker) {
        rest.is_empty() || rest.starts_with(char::is_whitespace)
    } else {
        false
    }
}

// {{...}} はテンプレート変数なので、構文検査の前にダミー文字列へ置換する。
// 行をまたぐ {{ ... }} は実構造を壊さないよう置換しない。
fn substitute_template_placeholders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) if !after[..end].contains('\n') => {
                out.push_str("PLACEHOLDER");
                rest = &after[end + 2..];
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn validate_yaml(text: &str) -> Result<(), String> {
    let lines: Vec<String> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    let mut idx = skip_ignorable(&lines, 0)?;
    if idx < lines.len() && is_document_marker(&lines[idx], "---") {
        idx = skip_ignorable(&lines, idx + 1)?;
    }
    if idx >= lines.len() {
        return Ok(());
    }
    let mut end = parse_node(&lines, idx)?;
    end = skip_ignorable(&lines, end)?;
    if end < lines.len() && is_document_marker(&lines[end], "...") {
        end = skip_ignorable(&lines, end + 1)?;
    }
    if end < lines.len() {
        return Err("unexpected content after document".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Markdown link validation
// ---------------------------------------------------------------------------

fn strip_fenced_code(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"```") {
            if let Some(rel) = find_bytes(&bytes[i + 3..], b"```") {
                i = i + 3 + rel + 3;
                continue;
            }
        }
        let start = i;
        i += 1;
        while i < bytes.len() && (bytes[i] & 0xC0) == 0x80 {
            i += 1;
        }
        out.push_str(&text[start..i]);
    }
    out
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn markdown_links(text: &str) -> Vec<String> {
    let stripped = strip_fenced_code(text);
    let b = stripped.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < b.len() {
        if b[pos] != b'[' {
            pos += 1;
            continue;
        }
        let mut j = pos + 1;
        while j < b.len() && b[j] != b']' {
            j += 1;
        }
        if j >= b.len() || j == pos + 1 {
            pos += 1;
            continue;
        }
        if b.get(j + 1) != Some(&b'(') {
            pos += 1;
            continue;
        }
        let mut k = j + 2;
        while k < b.len() && b[k] != b')' {
            k += 1;
        }
        if k >= b.len() || k == j + 2 {
            pos += 1;
            continue;
        }
        out.push(stripped[j + 2..k].to_string());
        pos = k + 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Validation driver
// ---------------------------------------------------------------------------

fn validate_tree(root: &Path, mode_restored: bool) -> Vec<String> {
    let mut files = Vec::new();
    walk_files(root, &mut files);
    let mut bad = Vec::new();

    let json_files: Vec<&PathBuf> = files
        .iter()
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e == "json" || e == "jsonc")
                .unwrap_or(false)
        })
        .collect();
    for p in &json_files {
        let text = read_lossy(p);
        if let Err(e) = validate_jsonc(&text) {
            bad.push(format!(
                "JSON {}: {}",
                rel_display(root, p),
                truncate_chars(&e, 60)
            ));
        }
    }

    let yaml_files: Vec<&PathBuf> = files
        .iter()
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e == "yml" || e == "yaml")
                .unwrap_or(false)
        })
        .collect();
    for p in &yaml_files {
        let text = read_lossy(p);
        let text = substitute_template_placeholders(&text);
        if let Err(e) = validate_yaml(&text) {
            bad.push(format!(
                "YAML {}: {}",
                rel_display(root, p),
                truncate_chars(&e, 60)
            ));
        }
    }

    let md_files: Vec<&PathBuf> = files
        .iter()
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e == "md")
                .unwrap_or(false)
        })
        .collect();
    for md in &md_files {
        let text = match fs::read_to_string(md) {
            Ok(t) => t,
            Err(_) => continue,
        };
        for target in markdown_links(&text) {
            let t = target.split('#').next().unwrap_or("");
            if t.is_empty() || t.starts_with("http") || t.starts_with("mailto:") {
                continue;
            }
            if t.contains("{{") || t.contains('<') {
                continue;
            }
            let parent = md.parent().unwrap_or_else(|| Path::new("."));
            if !parent.join(t).exists() {
                bad.push(format!("LINK {}: {}", rel_display(root, md), t));
            }
        }
    }

    println!(
        "  checked: json={} / yaml={} / links={} files",
        json_files.len(),
        yaml_files.len(),
        md_files.len()
    );

    if mode_restored {
        let mut found = 0usize;
        for p in &files {
            if !p.is_file() {
                continue;
            }
            let suffix = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !suffix.is_empty() && !RESTORED_EXTS.contains(&suffix) {
                continue;
            }
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name == "check-config.sh" || name == "check-config.rs" {
                    continue;
                }
            }
            let text = read_lossy(p);
            let hits: Vec<&str> = PLACEHOLDERS
                .iter()
                .filter(|ph| text.contains(**ph))
                .copied()
                .collect();
            if !hits.is_empty() {
                found += 1;
                bad.push(format!(
                    "PLACEHOLDER {}: {}",
                    rel_display(root, p),
                    hits.join(", ")
                ));
            }
        }
        println!("  restored-check: placeholders={found}");
    }

    if !bad.is_empty() {
        println!("  NG: {}", bad.len());
        for b in &bad {
            println!("    {b}");
        }
    }
    bad
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut restored_mode = false;
    let mut target: Option<PathBuf> = None;
    if !args.is_empty() {
        if args[0] == "--restored" {
            if args.len() != 2 {
                usage();
                return ExitCode::from(2);
            }
            let dir = PathBuf::from(&args[1]);
            if !dir.is_dir() {
                eprintln!("not a directory: {}", dir.display());
                return ExitCode::from(2);
            }
            restored_mode = true;
            target = Some(dir);
        } else {
            eprintln!("unknown option: {}", args[0]);
            usage();
            return ExitCode::from(2);
        }
    }
    let root = match target {
        Some(dir) => dir,
        None => repo_root(),
    };
    let _ = restored_mode;
    let target_mode = restored_mode && args.len() == 2;
    let bad = validate_tree(&root, target_mode);
    if !bad.is_empty() {
        return ExitCode::from(1);
    }
    if target_mode {
        println!("  OK: 展開済みツリーにプレースホルダ残存なし");
    } else {
        println!("  OK: 設定例・リンクすべて有効");
    }
    ExitCode::SUCCESS
}
