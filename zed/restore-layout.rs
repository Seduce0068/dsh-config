//! Zed のパネルレイアウト（3ペイン: 左=Project / 右=Agent / 下=Terminal）を
//! ~/.local/share/zed/db/0-stable/db.sqlite の workspaces テーブルに書き込む。
//!
//! SQLite 操作は sqlite3 CLI に委譲する（std のみのため）。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const LEFT_PANEL: &str = "Project Panel";
const RIGHT_PANEL: &str = "AgentPanel";
const BOTTOM_PANEL: &str = "TerminalPanel";
const SET_CLAUSE: &str = "left_dock_visible = 1, left_dock_active_panel = 'Project Panel', right_dock_visible = 1, right_dock_active_panel = 'AgentPanel', bottom_dock_visible = 1, bottom_dock_active_panel = 'TerminalPanel'";

#[derive(Debug)]
enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        if let Json::Obj(entries) = self {
            entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }

    fn display(&self) -> String {
        match self {
            Json::Null => "None".to_string(),
            Json::Bool(b) => {
                if *b {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }
            Json::Num(s) => s.clone(),
            Json::Str(s) => s.clone(),
            Json::Arr(_) | Json::Obj(_) => String::new(),
        }
    }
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

    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > 256 {
            return Err("json nesting too deep".to_string());
        }
        self.skip_ws();
        let c = *self
            .b
            .get(self.i)
            .ok_or_else(|| "unexpected end of json".to_string())?;
        match c {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(Json::Str),
            b't' => {
                self.literal(b"true")?;
                Ok(Json::Bool(true))
            }
            b'f' => {
                self.literal(b"false")?;
                Ok(Json::Bool(false))
            }
            b'n' => {
                self.literal(b"null")?;
                Ok(Json::Null)
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err("invalid json value".to_string()),
        }
    }

    fn literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.b[self.i..].starts_with(lit) {
            self.i += lit.len();
            Ok(())
        } else {
            Err("invalid json literal".to_string())
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Json, String> {
        self.i += 1;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(Json::Obj(entries));
        }
        loop {
            self.skip_ws();
            if self.b.get(self.i) != Some(&b'"') {
                return Err("expected json object key".to_string());
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.b.get(self.i) != Some(&b':') {
                return Err("expected ':'".to_string());
            }
            self.i += 1;
            let value = self.parse_value(depth)?;
            entries.push((key, value));
            self.skip_ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Json::Obj(entries));
                }
                _ => return Err("expected ',' or '}'".to_string()),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<Json, String> {
        self.i += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err("expected ',' or ']'".to_string()),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self
                .b
                .get(self.i)
                .ok_or_else(|| "unterminated json string".to_string())?;
            self.i += 1;
            match c {
                b'"' => {
                    return String::from_utf8(out)
                        .map_err(|_| "invalid utf-8 in json string".to_string());
                }
                b'\\' => {
                    let esc = *self
                        .b
                        .get(self.i)
                        .ok_or_else(|| "invalid json escape".to_string())?;
                    self.i += 1;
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
                            let cp = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&cp) {
                                if self.b.get(self.i) == Some(&b'\\')
                                    && self.b.get(self.i + 1) == Some(&b'u')
                                {
                                    self.i += 2;
                                    let low = self.parse_hex4()?;
                                    if (0xDC00..=0xDFFF).contains(&low) {
                                        let combined =
                                            0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                                        char::from_u32(combined).unwrap_or('\u{FFFD}')
                                    } else {
                                        '\u{FFFD}'
                                    }
                                } else {
                                    '\u{FFFD}'
                                }
                            } else {
                                char::from_u32(cp).unwrap_or('\u{FFFD}')
                            };
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return Err("invalid json escape".to_string()),
                    }
                }
                _ => out.push(c),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        let mut v = 0u32;
        for _ in 0..4 {
            let h = *self
                .b
                .get(self.i)
                .ok_or_else(|| "invalid \\u escape".to_string())?;
            let d = match h {
                b'0'..=b'9' => (h - b'0') as u32,
                b'a'..=b'f' => (h - b'a' + 10) as u32,
                b'A'..=b'F' => (h - b'A' + 10) as u32,
                _ => return Err("invalid \\u escape".to_string()),
            };
            v = (v << 4) | d;
            self.i += 1;
        }
        Ok(v)
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        while self.i < self.b.len()
            && (self.b[self.i].is_ascii_digit()
                || matches!(self.b[self.i], b'.' | b'e' | b'E' | b'+' | b'-'))
        {
            self.i += 1;
        }
        if self.i == start {
            return Err("invalid json number".to_string());
        }
        Ok(Json::Num(
            String::from_utf8_lossy(&self.b[start..self.i]).into_owned(),
        ))
    }
}

fn parse_json_array(text: &str) -> Result<Vec<Json>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut parser = JsonParser::new(trimmed);
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.i != parser.b.len() {
        return Err("trailing json data".to_string());
    }
    match value {
        Json::Arr(items) => Ok(items),
        _ => Err("expected json array".to_string()),
    }
}

fn sql_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn local_timestamp() -> String {
    if let Ok(out) = Command::new("date").arg("+%Y%m%d-%H%M%S").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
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
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

fn check_zed_stopped() -> Result<(), i32> {
    let status = Command::new("pgrep")
        .args(["-x", "zed-editor"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Err(_) => {
            eprintln!("エラー: pgrep が見つかりません。Zed が停止していることを確認してください。");
            Err(1)
        }
        Ok(s) if s.success() => {
            eprintln!("警告: Zed が起動中です。停止してから実行してください:");
            eprintln!("  pkill -x zed-editor; sleep 2");
            Err(1)
        }
        Ok(_) => Ok(()),
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn backup_db(db_path: &Path) -> Result<PathBuf, String> {
    let bak = with_suffix(db_path, &format!(".bak-{}", local_timestamp()));
    for suffix in ["", "-wal", "-shm"] {
        let src = with_suffix(db_path, suffix);
        if src.exists() {
            let dst = with_suffix(&bak, suffix);
            fs::copy(&src, &dst)
                .map_err(|e| format!("バックアップ失敗: {}: {e}", src.display()))?;
            #[cfg(unix)]
            {
                let perm = fs::Permissions::from_mode(0o600);
                fs::set_permissions(&dst, perm)
                    .map_err(|e| format!("chmod 失敗: {}: {e}", dst.display()))?;
            }
        }
    }
    println!("バックアップ: {}", bak.display());
    Ok(bak)
}

fn sqlite_run_json(db_path: &Path, sql: &str) -> Result<String, String> {
    let db = db_path.to_string_lossy().into_owned();
    let out = Command::new("sqlite3")
        .args(["-json", &db, sql])
        .output()
        .map_err(|e| format!("sqlite3 実行失敗: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("sqlite3 エラー: {err}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn sqlite_run_plain(db_path: &Path, sql: &str) -> Result<String, String> {
    let db = db_path.to_string_lossy().into_owned();
    let out = Command::new("sqlite3")
        .arg(&db)
        .arg(sql)
        .output()
        .map_err(|e| format!("sqlite3 実行失敗: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("sqlite3 エラー: {err}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn restore_layout(db_path: &Path, workspace_path: &str) -> Result<(), i32> {
    let escaped = like_escape(workspace_path);
    let pattern = format!("%{escaped}%");
    let like_sql = format!("paths LIKE {} ESCAPE '\\'", sql_quote(&pattern));
    let query_sql = format!(
        "SELECT workspace_id, paths, left_dock_active_panel FROM workspaces WHERE {like_sql}"
    );
    let raw = match sqlite_run_json(db_path, &query_sql) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("エラー: {e}");
            return Err(1);
        }
    };
    let rows = match parse_json_array(&raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("エラー: DB 応答の解析に失敗: {e}");
            return Err(1);
        }
    };
    if rows.is_empty() {
        eprintln!("エラー: ワークスペース '{workspace_path}' が DB に見つかりません。");
        eprintln!("Zed で一度プロジェクトを開いてから再実行してください。");
        return Err(1);
    }
    for row in &rows {
        let wid = row
            .get("workspace_id")
            .map(Json::display)
            .unwrap_or_else(|| "None".to_string());
        let paths = row
            .get("paths")
            .map(Json::display)
            .unwrap_or_else(|| "None".to_string());
        println!(
            "  workspace_id={wid}, paths={paths} → {LEFT_PANEL} / {RIGHT_PANEL} / {BOTTOM_PANEL}"
        );
    }
    let update_sql =
        format!("UPDATE workspaces SET {SET_CLAUSE} WHERE {like_sql};\nSELECT changes();");
    let changes_raw = match sqlite_run_plain(db_path, &update_sql) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("エラー: {e}");
            return Err(1);
        }
    };
    let updated = changes_raw.trim().parse::<i64>().unwrap_or(0);
    println!("更新行数: {updated}");
    Ok(())
}

fn main() -> ExitCode {
    let home = match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => {
            eprintln!("HOME is not set");
            return ExitCode::from(1);
        }
    };
    let db_path = home.join(".local/share/zed/db/0-stable/db.sqlite");
    let default_workspace = home.join("document/deepseek-harness/default-workspace");
    let workspace_path = match env::args().nth(1) {
        Some(v) => v,
        None => default_workspace.to_string_lossy().into_owned(),
    };
    println!("対象ワークスペース: {workspace_path}");
    println!("DB: {}", db_path.display());

    if let Err(code) = check_zed_stopped() {
        return ExitCode::from(code as u8);
    }
    if !db_path.is_file() {
        eprintln!("エラー: Zed DB が見つかりません: {}", db_path.display());
        return ExitCode::from(1);
    }
    if let Err(e) = backup_db(&db_path) {
        eprintln!("{e}");
        return ExitCode::from(1);
    }
    if let Err(code) = restore_layout(&db_path, &workspace_path) {
        return ExitCode::from(code as u8);
    }
    println!(
        "完了: Zed を起動すると3ペイン（左=Project / 右=Agent / 下=Terminal）が復元されます。"
    );
    ExitCode::SUCCESS
}
