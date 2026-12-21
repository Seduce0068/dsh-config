//! LAN (:3080) 転送。enp4s0 のグローバル IPv4 を bind 先にする。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode, Stdio};

const IFACE: &str = "enp4s0";
const PORT: &str = "3080";

fn main() -> ExitCode {
    let out = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "dev", IFACE, "scope", "global"])
        .stderr(Stdio::null())
        .output();
    let text = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => String::new(),
    };
    let line = text.lines().next().unwrap_or("");
    let fields: Vec<&str> = line.split_whitespace().collect();
    let ip = if fields.len() >= 4 {
        fields[3].split('/').next().unwrap_or("")
    } else {
        ""
    };
    if ip.is_empty() {
        eprintln!("dsh-lan-forward: no global IPv4 address on {IFACE}");
        return ExitCode::from(1);
    }
    let listen = format!("TCP4-LISTEN:{PORT},bind={ip},fork,reuseaddr");
    let err = Command::new("/usr/bin/socat")
        .arg(listen)
        .arg(format!("TCP4:127.0.0.1:{PORT}"))
        .exec();
    eprintln!("dsh-lan-forward: socat exec failed: {err}");
    ExitCode::from(1)
}
