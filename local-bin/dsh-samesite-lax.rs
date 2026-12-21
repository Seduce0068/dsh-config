//! Re-apply the SameSite=Lax compatibility patch after npm updates.
//!
//! dsh 0.2.2-rc.1 hardcodes SameSite=Strict, which Android/Edge withholds on a
//! cold PWA launch (cross-site top-level navigation), producing a 401.
//! Upstream issue: https://github.com/deepseek-ai/deepseek-harness/discussions/5362

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const STRICT: &[u8] = b"SameSite=Strict";
const LAX: &[u8] = b"SameSite=Lax";

fn replace_all(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Option<Vec<u8>> {
    if !haystack.windows(needle.len()).any(|w| w == needle) {
        return None;
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0usize;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(replacement);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    Some(out)
}

fn replace_atomic(target: &Path, data: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "target has no parent directory".to_string())?;
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mode = fs::metadata(target)
        .map(|m| m.permissions().mode())
        .unwrap_or(0o600);
    let mut temp_path = None;
    let mut file = None;
    for attempt in 0u32..64 {
        let candidate = parent.join(format!(".index.js.dsh-tmp-{pid}-{nanos}-{attempt}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => {
                temp_path = Some(candidate);
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("temp file failed: {e}")),
        }
    }
    let temp_path = temp_path.ok_or_else(|| "temp file failed".to_string())?;
    let mut file = file.ok_or_else(|| "temp file failed".to_string())?;
    let result = (|| -> Result<(), String> {
        file.write_all(data)
            .map_err(|e| format!("write failed: {e}"))?;
        file.sync_all().map_err(|e| format!("sync failed: {e}"))?;
        let perm = fs::Permissions::from_mode(mode);
        fs::set_permissions(&temp_path, perm).map_err(|e| format!("chmod failed: {e}"))?;
        drop(file);
        fs::rename(&temp_path, target).map_err(|e| format!("rename failed: {e}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn main() -> ExitCode {
    let home = match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(v) => v,
        None => {
            eprintln!("HOME is not set");
            return ExitCode::from(1);
        }
    };
    let target = Path::new(&home).join(
        ".npm-global/lib/node_modules/@deepseek-ai/dsh/node_modules/@deepseek-ai/dsh-client-connection/lib/index.js",
    );
    if !target.is_file() {
        return ExitCode::SUCCESS;
    }
    let data = match fs::read(&target) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("read failed: {}: {e}", target.display());
            return ExitCode::from(1);
        }
    };
    if let Some(updated) = replace_all(&data, STRICT, LAX) {
        if let Err(e) = replace_atomic(&target, &updated) {
            eprintln!("patch failed: {}", target.display());
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}
