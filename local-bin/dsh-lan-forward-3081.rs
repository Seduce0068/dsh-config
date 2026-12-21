//! AgentRouter (:3081) の転送。tailnet からの到達だけを許可する。
//!
//! 既定の bind 先は tailscale0 の IPv4 アドレス。tailscale が停止している、
//! tailscale0 が無い、IPv4 が無い、のいずれかなら転送を開始せず終了する
//! （fail-closed）。明示上書きは DSH_LAN_FORWARD_3081_BIND。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const PORT: &str = "3081";
const IFACE: &str = "tailscale0";

fn fail(msg: &str) -> ExitCode {
    eprintln!("dsh-lan-forward-3081: {msg}");
    ExitCode::from(1)
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return if is_executable_file(&p) {
            Some(p)
        } else {
            None
        };
    }
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(m) => m.is_file() && (m.permissions().mode() & 0o111) != 0,
        Err(_) => false,
    }
}

fn valid_ipv4_shape(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts
        .iter()
        .all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_octet(p: &str) -> u16 {
    p.parse::<u16>().unwrap_or(256)
}

fn tailscale_ipv4() -> String {
    let out = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "dev", IFACE, "scope", "global"])
        .stderr(Stdio::null())
        .output();
    let text = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => return String::new(),
    };
    let line = text.lines().next().unwrap_or("");
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 4 {
        return String::new();
    }
    let addr = fields[3];
    let ip = addr.split('/').next().unwrap_or("");
    if ip.is_empty() {
        String::new()
    } else {
        ip.to_string()
    }
}

fn main() -> ExitCode {
    let explicit = env::var_os("DSH_LAN_FORWARD_3081_BIND")
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bind_ip: String;

    if explicit.is_empty() {
        if find_in_path("tailscale").is_none() {
            return fail("tailscale command not found; refusing to start");
        }
        let ip_link_ok = Command::new("ip")
            .args(["link", "show", "dev", IFACE])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ip_link_ok {
            return fail(&format!("{IFACE} is not available; refusing to start"));
        }
        let tailscale_ok = Command::new("tailscale")
            .arg("status")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !tailscale_ok {
            return fail("tailscale is not running; refusing to start");
        }
        bind_ip = tailscale_ipv4();
        if bind_ip.is_empty() {
            return fail(&format!("no IPv4 address on {IFACE}; refusing to start"));
        }
    } else {
        if !valid_ipv4_shape(&explicit) {
            return fail("invalid IPv4 address in DSH_LAN_FORWARD_3081_BIND; refusing to start");
        }
        let parts: Vec<&str> = explicit.split('.').collect();
        if parts.iter().any(|p| parse_octet(p) > 255) {
            return fail("invalid IPv4 octet in DSH_LAN_FORWARD_3081_BIND; refusing to start");
        }
        eprintln!(
            "dsh-lan-forward-3081: using explicit bind address from DSH_LAN_FORWARD_3081_BIND"
        );
        bind_ip = explicit;
    }

    let listen = format!("TCP4-LISTEN:{PORT},bind={bind_ip},fork,reuseaddr");
    let err = Command::new("/usr/bin/socat")
        .arg(listen)
        .arg(format!("TCP4:127.0.0.1:{PORT}"))
        .exec();
    eprintln!("dsh-lan-forward-3081: socat exec failed: {err}");
    ExitCode::from(1)
}
