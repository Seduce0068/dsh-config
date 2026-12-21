//! DSH パスキーゲート一式を「正しい順序」で起動する。
//!
//! 起動順: Pocket ID(register) → 入口 Caddy(login) → 試用/本番ゲート(trial)。
//! 失敗しても既存の DSH(:3080/:3081) には触れない。
//! `--dry-run` は docker/curl を実行せず手順だけを表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

const USAGE: &str = "Usage: start-gate-stack.rs [options]

Options:
  --root DIR     passkey-gateway のルート（既定: スクリプトの親ディレクトリ）
  --dry-run      docker/curl を実行せず手順のみ表示
  -h, --help     このヘルプ

環境変数:
  PASSKEY_GATEWAY_ROOT        --root の代替
  PASSKEY_WAIT_TRIES          待機試行回数（既定: 60）
  PASSKEY_WAIT_INTERVAL_MS    待機間隔 ms（既定: 2000）
  PASSKEY_RETRY_DELAY_MS      失敗時の再試行待ち ms（既定: 5000）
";

struct Options {
    root: Option<PathBuf>,
    dry_run: bool,
}

enum Cli {
    Help,
    Run(Options),
}

fn parse_cli() -> Result<Cli, String> {
    let mut root = None;
    let mut dry_run = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Cli::Help),
            "--dry-run" => dry_run = true,
            "--root" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--root requires DIR".to_string())?;
                if value.is_empty() {
                    return Err("--root requires a non-empty DIR".to_string());
                }
                root = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Cli::Run(Options { root, dry_run }))
}

fn script_dir() -> PathBuf {
    let arg0 = env::args_os().next().unwrap_or_default();
    let path = PathBuf::from(arg0);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        return parent.to_path_buf();
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn resolve_root(cli_root: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = cli_root {
        return Ok(path);
    }
    if let Some(value) = env::var_os("PASSKEY_GATEWAY_ROOT").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(value));
    }
    let dir = script_dir();
    let root = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| "cannot determine passkey-gateway root; specify --root".to_string())?;
    Ok(fs::canonicalize(&root).unwrap_or(root))
}

fn env_u64(name: &str, default: u64, allow_zero: bool) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| allow_zero || *v > 0)
        .unwrap_or(default)
}

struct Ctx {
    root: PathBuf,
    dry_run: bool,
    tries: u64,
    interval_ms: u64,
    retry_delay_ms: u64,
}

impl Ctx {
    fn sleep(&self, ms: u64) {
        if ms > 0 {
            thread::sleep(Duration::from_millis(ms));
        }
    }

    fn docker_info(&self) -> bool {
        Command::new("docker")
            .arg("info")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn wait_docker(&self) -> Result<(), String> {
        for attempt in 1..=self.tries {
            if self.docker_info() {
                return Ok(());
            }
            if attempt < self.tries {
                self.sleep(self.interval_ms);
            }
        }
        Err("docker did not become ready".to_string())
    }

    fn wait_http(&self, url: &str) -> Result<(), String> {
        for attempt in 1..=self.tries {
            let ok = Command::new("curl")
                .args([
                    "-q",
                    "--noproxy",
                    "*",
                    "-fsS",
                    "--max-time",
                    "2",
                    url,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                return Ok(());
            }
            if attempt < self.tries {
                self.sleep(self.interval_ms);
            }
        }
        Err(format!("HTTP wait failed: {url}"))
    }

    fn retry_up(&self, args: &[String]) -> Result<(), String> {
        for attempt in 1..=3u64 {
            let status = Command::new("docker")
                .arg("compose")
                .args(args)
                .args(["up", "-d"])
                .status();
            if let Ok(status) = status {
                if status.success() {
                    return Ok(());
                }
            }
            if attempt < 3 {
                self.sleep(self.retry_delay_ms);
            }
        }
        Err(format!("docker compose up failed: {}", args.join(" ")))
    }

    fn status_probe(&self, label: &str, url: &str) {
        let format = format!("{label} %{{http_code}}\\n");
        let _ = Command::new("curl")
            .args([
                "-q",
                "--noproxy",
                "*",
                "-s",
                "-o",
                "/dev/null",
                "-w",
                &format,
                "--max-time",
                "5",
                url,
            ])
            .status();
    }
}

fn compose_args(root: &Path, project: &str, dir: &str, files: &[&str]) -> Vec<String> {
    let project_dir = root.join(dir);
    let mut args = vec![
        "-p".to_string(),
        project.to_string(),
        "--project-directory".to_string(),
        project_dir.to_string_lossy().into_owned(),
    ];
    for file in files {
        args.push("-f".to_string());
        args.push(
            project_dir
                .join(file)
                .to_string_lossy()
                .into_owned(),
        );
    }
    args
}

fn run_stack(ctx: &Ctx) -> Result<(), String> {
    let root = &ctx.root;
    ctx.wait_docker()?;

    let register = compose_args(root, "dsh-passkey-register", "register", &["compose.register.yaml"]);
    ctx.retry_up(&register)?;
    ctx.wait_http("http://127.0.0.1:14111/.well-known/openid-configuration")?;

    let login = compose_args(root, "dsh-passkey-login", "login-entry", &["compose.login.yaml"]);
    ctx.retry_up(&login)?;

    let trial = compose_args(
        root,
        "dsh-passkey-trial",
        "trial",
        &["compose.trial.yaml", "compose.trial.override.yaml"],
    );
    ctx.retry_up(&trial)?;

    ctx.status_probe("register /setup:", "http://127.0.0.1:14443/setup");
    ctx.status_probe("agent gate:     ", "http://127.0.0.1:14445/");
    Ok(())
}

fn print_dry_run(ctx: &Ctx) {
    let root = &ctx.root;
    println!(
        "[dry-run] docker info (up to {} tries, {}ms interval)",
        ctx.tries, ctx.interval_ms
    );
    let steps: [(&str, &str, &[&str]); 3] = [
        ("dsh-passkey-register", "register", &["compose.register.yaml"]),
        ("dsh-passkey-login", "login-entry", &["compose.login.yaml"]),
        (
            "dsh-passkey-trial",
            "trial",
            &["compose.trial.yaml", "compose.trial.override.yaml"],
        ),
    ];
    for (project, dir, files) in steps {
        let mut cmd = vec!["docker".to_string(), "compose".to_string()];
        cmd.extend(compose_args(root, project, dir, files));
        cmd.extend(["up".to_string(), "-d".to_string()]);
        println!("[dry-run] {}", cmd.join(" "));
        if project == "dsh-passkey-register" {
            println!("[dry-run] wait_http http://127.0.0.1:14111/.well-known/openid-configuration");
        }
    }
    println!("[dry-run] curl register /setup: %{{http_code}} http://127.0.0.1:14443/setup");
    println!("[dry-run] curl agent gate:      %{{http_code}} http://127.0.0.1:14445/");
}

fn main() -> ExitCode {
    let options = match parse_cli() {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Cli::Run(options)) => options,
        Err(message) => {
            eprintln!("start-gate-stack: {message}");
            return ExitCode::from(2);
        }
    };
    let root = match resolve_root(options.root) {
        Ok(root) => root,
        Err(message) => {
            eprintln!("start-gate-stack: {message}");
            return ExitCode::from(1);
        }
    };
    let ctx = Ctx {
        root,
        dry_run: options.dry_run,
        tries: env_u64("PASSKEY_WAIT_TRIES", 60, false),
        interval_ms: env_u64("PASSKEY_WAIT_INTERVAL_MS", 2000, true),
        retry_delay_ms: env_u64("PASSKEY_RETRY_DELAY_MS", 5000, true),
    };
    if ctx.dry_run {
        print_dry_run(&ctx);
        return ExitCode::SUCCESS;
    }
    match run_stack(&ctx) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("start-gate-stack: {message}");
            ExitCode::from(1)
        }
    }
}
