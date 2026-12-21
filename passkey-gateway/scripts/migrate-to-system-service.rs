//! ゲート一式をシステムサービスへ移行し、docker グループ依存を外す。
//!
//! 実際の適用は root で実行する（`--dry-run` は非 root でも計画のみ表示できる）。
//! 既定の root は `$HOME/document/deepseek-harness/default-workspace/passkey-gateway`。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

const USAGE: &str = "Usage: migrate-to-system-service.rs [options]

Options:
  --remove-docker-group  最後に testuser を docker グループから外す
  --root DIR             passkey-gateway のルート（既定: $HOME/document/deepseek-harness/default-workspace/passkey-gateway）
  --host HOST            入口ホスト名（既定: 環境変数 PASSKEY_GATEWAY_HOST、未設定は <host>.<tailnet>）
  --dry-run              変更を行わず計画のみ表示（非 root でも可）
  -h, --help             このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT        --root の代替
  PASSKEY_GATEWAY_HOST        --host の代替
  PASSKEY_WAIT_TRIES          待機試行回数（既定: 60）
  PASSKEY_WAIT_INTERVAL_MS    待機間隔 ms（既定: 1000）
  PASSKEY_ROOT_HELPER_BIN     導入先 helper パス（既定: /usr/local/sbin/dsh-root-helper）
  PASSKEY_SYSTEMD_DIR         systemd unit 配置先（既定: /etc/systemd/system）
";

const DEFAULT_ROOT_HELPER_BIN: &str = "/usr/local/sbin/dsh-root-helper";
const DEFAULT_SYSTEMD_DIR: &str = "/etc/systemd/system";
const TESTUSER: &str = "testuser";

struct Options {
    root: Option<PathBuf>,
    host: Option<String>,
    remove_docker: bool,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut host = None;
    let mut remove_docker = false;
    let mut dry_run = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Cli::Help),
            "--dry-run" => dry_run = true,
            "--remove-docker-group" => remove_docker = true,
            "--root" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--root requires DIR".to_string())?;
                if value.is_empty() {
                    return Err("--root requires a non-empty DIR".to_string());
                }
                root = Some(PathBuf::from(value));
            }
            "--host" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--host requires HOST".to_string())?;
                if value.is_empty() {
                    return Err("--host requires a non-empty HOST".to_string());
                }
                host = Some(value);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options {
        root,
        host,
        remove_docker,
        dry_run,
    }))
}

fn resolve_root(cli_root: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = cli_root {
        return Ok(path);
    }
    if let Some(value) = env::var_os("PASSKEY_GATEWAY_ROOT").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(value));
    }
    match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(home) => {
            Ok(PathBuf::from(home)
                .join("document/deepseek-harness/default-workspace/passkey-gateway"))
        }
        None => Err("HOME is not set; specify --root".to_string()),
    }
}

fn resolve_host(cli_host: Option<String>) -> String {
    if let Some(host) = cli_host {
        return host;
    }
    env::var("PASSKEY_GATEWAY_HOST")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "<host>.<tailnet>".to_string())
}

fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default)
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

fn unit_content(root: &Path) -> String {
    let exec_start = root.join("scripts/start-gate-stack.sh");
    format!(
        "[Unit]
Description=DSH passkey gate stack (Pocket ID + entry Caddy + auth gates)
After=network-online.target docker.service
Wants=network-online.target docker.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart={}
TimeoutStartSec=300
SuccessExitStatus=0

[Install]
WantedBy=multi-user.target
",
        exec_start.display()
    )
}

fn command_status(cmd: &mut Command) -> Result<(), i32> {
    match cmd.stdin(Stdio::null()).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("command spawn failed: {e}");
            Err(127)
        }
    }
}

fn run_systemctl(args: &[&str], suppress_stdout: bool) -> Result<(), i32> {
    let mut cmd = Command::new("systemctl");
    cmd.args(args);
    if suppress_stdout {
        cmd.stdout(Stdio::null());
    }
    command_status(&mut cmd)
}

fn run_user_systemctl(args: &[&str], suppress_stderr: bool) -> Result<(), i32> {
    let mut cmd = Command::new("sudo");
    cmd.args([
        "-u",
        TESTUSER,
        "XDG_RUNTIME_DIR=/run/user/1000",
        "systemctl",
        "--user",
    ])
    .args(args);
    if suppress_stderr {
        cmd.stderr(Stdio::null());
    }
    command_status(&mut cmd)
}

fn curl_code(url: &str) -> String {
    let out = Command::new("curl")
        .args([
            "-q",
            "--noproxy",
            "*",
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "2",
        ])
        .arg(url)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .trim_end_matches(['\n', '\r'])
            .to_string(),
        Err(_) => String::new(),
    }
}

fn entry_code(url: &str) -> String {
    let out = Command::new("curl")
        .args([
            "-q",
            "--noproxy",
            "*",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "5",
            "-s",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "8",
        ])
        .arg(url)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .trim_end_matches(['\n', '\r'])
            .to_string(),
        Err(_) => String::new(),
    }
}

fn dry_run_plan(options: &Options, root: &Path, host: &str, helper_bin: &Path, systemd_dir: &Path) {
    let src = root.join("scripts/root-helper.sh");
    let unit_path = systemd_dir.join("dsh-passkey-stack.service");
    println!("[dry-run] migrate-to-system-service");
    println!(
        "[dry-run] install -o root -g root -m 0700 {} {}",
        src.display(),
        helper_bin.display()
    );
    if !src.is_file() {
        println!("[dry-run] WARN: helper source missing: {}", src.display());
    }
    println!("[dry-run] write {}", unit_path.display());
    for line in unit_content(root).lines() {
        println!("[dry-run] | {line}");
    }
    println!("[dry-run] systemctl daemon-reload");
    println!("[dry-run] systemctl enable dsh-passkey-stack.service");
    println!("[dry-run] sudo -u {TESTUSER} XDG_RUNTIME_DIR=/run/user/1000 systemctl --user stop dsh-passkey-stack.service");
    println!("[dry-run] sudo -u {TESTUSER} XDG_RUNTIME_DIR=/run/user/1000 systemctl --user disable dsh-passkey-stack.service");
    println!("[dry-run] systemctl start dsh-passkey-stack.service");
    println!("[dry-run] wait http://127.0.0.1:14180/ping, :14181/ping, :14182/ping == 200");
    println!("[dry-run] check https://{host}/");
    println!("[dry-run] check https://{host}:8445/");
    println!("[dry-run] check https://{host}:8443/.well-known/openid-configuration");
    if options.remove_docker {
        println!("[dry-run] gpasswd -d {TESTUSER} docker");
    }
    println!("[dry-run] no files, units, or services changed");
}

fn main() -> ExitCode {
    let options = match parse_cli() {
        Ok(Cli::Help) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(options)) => options,
        Err(err) => {
            eprintln!("{err}");
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !options.dry_run && !is_root() {
        eprintln!("rootで実行してください");
        return ExitCode::FAILURE;
    }
    let root = match resolve_root(options.root.clone()) {
        Ok(root) => root,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let host = resolve_host(options.host.clone());
    let helper_bin = env::var_os("PASSKEY_ROOT_HELPER_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ROOT_HELPER_BIN));
    let systemd_dir = env::var_os("PASSKEY_SYSTEMD_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SYSTEMD_DIR));

    if options.dry_run {
        dry_run_plan(&options, &root, &host, &helper_bin, &systemd_dir);
        return ExitCode::SUCCESS;
    }

    println!("=== 1. helper を更新 ===");
    let helper_src = root.join("scripts/root-helper.sh");
    let mut install = Command::new("install");
    install
        .args(["-o", "root", "-g", "root", "-m", "0700"])
        .arg(&helper_src)
        .arg(&helper_bin);
    if let Err(code) = command_status(&mut install) {
        return ExitCode::from(code as u8);
    }

    println!("=== 2. システムunitを作成 ===");
    let unit_path = systemd_dir.join("dsh-passkey-stack.service");
    if let Err(e) = fs::write(&unit_path, unit_content(&root)) {
        eprintln!("unit write failed {}: {e}", unit_path.display());
        return ExitCode::FAILURE;
    }
    if let Err(code) = run_systemctl(&["daemon-reload"], false) {
        return ExitCode::from(code as u8);
    }
    if let Err(code) = run_systemctl(&["enable", "dsh-passkey-stack.service"], true) {
        return ExitCode::from(code as u8);
    }

    println!("=== 3. user unit を停止・無効化 ===");
    let _ = run_user_systemctl(&["stop", "dsh-passkey-stack.service"], true);
    let _ = run_user_systemctl(&["disable", "dsh-passkey-stack.service"], true);

    println!("=== 4. システムunitで起動 ===");
    if run_systemctl(&["start", "dsh-passkey-stack.service"], false).is_err() {
        println!("失敗: user unit へ戻します");
        let _ = run_user_systemctl(&["enable", "--now", "dsh-passkey-stack.service"], false);
        return ExitCode::FAILURE;
    }
    let tries = env_u64("PASSKEY_WAIT_TRIES", 60).max(1);
    let interval_ms = env_u64("PASSKEY_WAIT_INTERVAL_MS", 1000);
    let mut ok = false;
    for i in 1..=tries {
        let a = curl_code("http://127.0.0.1:14180/ping");
        let b = curl_code("http://127.0.0.1:14181/ping");
        let c = curl_code("http://127.0.0.1:14182/ping");
        if format!("{a}{b}{c}") == "200200200" {
            ok = true;
            println!("復旧: {i}s");
            break;
        }
        if interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    if !ok {
        println!("検証失敗: ロールバックします");
        let _ = run_systemctl(&["stop", "dsh-passkey-stack.service"], false);
        let _ = run_user_systemctl(&["enable", "--now", "dsh-passkey-stack.service"], false);
        return ExitCode::FAILURE;
    }

    println!("=== 5. 入口確認 ===");
    let urls = [
        format!("https://{host}/"),
        format!("https://{host}:8445/"),
        format!("https://{host}:8443/.well-known/openid-configuration"),
    ];
    for url in urls {
        let code = entry_code(&url);
        println!("  {url:<62} -> {code}");
    }

    if options.remove_docker {
        println!("=== 6. testuser を docker グループから外す ===");
        let mut gpasswd = Command::new("gpasswd");
        gpasswd.args(["-d", TESTUSER, "docker"]);
        if let Err(code) = command_status(&mut gpasswd) {
            return ExitCode::from(code as u8);
        }
        println!("※ 反映には再ログイン（または newgrp）が必要。旧シェルでは docker が使える場合があります。");
    }
    println!("完了。再起動後はシステムunitが自動起動します。");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_uses_root_script() {
        let unit = unit_content(Path::new("/tmp/pg"));
        assert!(unit.contains("ExecStart=/tmp/pg/scripts/start-gate-stack.sh"));
        assert!(unit.contains("Type=oneshot"));
        assert!(unit.contains("WantedBy=multi-user.target"));
    }
}
