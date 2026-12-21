//! 新環境構築: Node.js LTS と DeepSeek Harness (DSH) を導入する。
//!
//! 既定は dry-run（何も書き込まない）。実行する場合は --apply を明示する。
//! 秘密情報は扱わない。PATH の自動変更とサービス再起動は行わない。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: tools/install.rs [options]

Options:
  --apply             実際にインストールする（既定は dry-run）
  --node-version V    Node バージョン（既定: dsh/versions.md の node。無ければ最新 LTS を動的取得）
  --dsh-version V     DSH バージョン（既定: dsh/versions.md の dsh。alpha 等も指定可）
  --node-only         Node のみ導入
  --dsh-only          DSH のみ導入
  -h, --help          このヘルプ

例:
  tools/install.rs --dry-run
  tools/install.rs --apply --node-only
  tools/install.rs --apply --dsh-version alpha

注意:
  - Node は $HOME/.local/node/<version> へ配置し、
    $HOME/.local/bin に symlink を張る。PATH は自動変更しない。
  - DSH 更新後に稼働中の dsh-web-agentrouter を即時再起動すると
    セッションが切れる。予約リスタートを使うこと。
  - 既定値は dsh/versions.md の記載版（再現の正）を使う。
    浮動する latest / 最新 LTS には倒さない（明示指定で上書き可）。
  - alpha 系は Node ^24.22.3 || >=26.13.1 を要求。
    --node-version 固定時はこの範囲を満たすこと。
  - dsh-config のリストア手順は README.md と passkey-gateway/docs/ を参照。
";

struct Config {
    apply: bool,
    node_only: bool,
    dsh_only: bool,
    dsh_version: String,
    node_version: String,
    node_install_dir: PathBuf,
    home: PathBuf,
    versions_file: PathBuf,
}

fn script_dir() -> PathBuf {
    let arg0 = env::args().next().unwrap_or_default();
    let script = PathBuf::from(arg0);
    script
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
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

fn read_version(file: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let prefix = format!("{key}:");
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(&prefix) {
            let value = rest.trim_start_matches([' ', '\t']).trim_end_matches('\r');
            if !value.is_empty() {
                return Some(value.to_string());
            }
            return None;
        }
    }
    None
}

fn log(msg: &str) {
    println!("{msg}");
}

fn run_command(apply: bool, program: &str, args: &[String]) -> Result<(), i32> {
    if apply {
        match Command::new(program).args(args).status() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(status.code().unwrap_or(1)),
            Err(e) => {
                eprintln!("{program}: {e}");
                Err(127)
            }
        }
    } else {
        let mut rendered = String::from(program);
        for arg in args {
            rendered.push(' ');
            rendered.push_str(arg);
        }
        log(&format!("[dry-run] {rendered}"));
        Ok(())
    }
}

fn detect_platform() -> Result<(String, String), String> {
    let os_raw = uname("-s")?;
    let arch_raw = uname("-m")?;
    let os = match os_raw.as_str() {
        "Linux" => "linux",
        "Darwin" => "darwin",
        other => return Err(format!("unsupported OS: {other}")),
    };
    let arch = match arch_raw.as_str() {
        "x86_64" | "amd64" => "x64",
        "aarch64" | "arm64" => "arm64",
        other => return Err(format!("unsupported arch: {other}")),
    };
    Ok((os.to_string(), arch.to_string()))
}

fn uname(flag: &str) -> Result<String, String> {
    let out = Command::new("uname")
        .arg(flag)
        .output()
        .map_err(|e| format!("uname failed: {e}"))?;
    if !out.status.success() {
        return Err("uname failed".to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn fetch_latest_lts() -> Result<Option<String>, String> {
    let out = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "15",
            "--max-time",
            "60",
            "--retry",
            "3",
            "--retry-delay",
            "2",
            "-fsSL",
            "https://nodejs.org/dist/index.tab",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("curl failed: {e}"))?;
    if !out.status.success() {
        return Err("curl failed to fetch Node release index".to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() >= 10 && fields[9] != "-" {
            return Ok(Some(fields[0].to_string()));
        }
    }
    Ok(None)
}

fn verify_sha256(dir: &Path, file: &str) -> Result<(), i32> {
    let sums_path = dir.join("SHASUMS256.txt");
    let sums = match fs::read_to_string(&sums_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sha256 entry not found for {file}: {e}");
            return Err(1);
        }
    };
    let expected = sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        if name == file {
            Some(hash.to_string())
        } else {
            None
        }
    });
    let expected = match expected {
        Some(v) => v,
        None => {
            eprintln!("sha256 entry not found for {file}");
            return Err(1);
        }
    };
    let target = dir.join(file);
    let actual = if find_in_path("sha256sum").is_some() {
        let out = Command::new("sha256sum")
            .arg(&target)
            .output()
            .map_err(|_| 1i32)?;
        if !out.status.success() {
            return Err(out.status.code().unwrap_or(1));
        }
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string()
    } else if find_in_path("shasum").is_some() {
        let out = Command::new("shasum")
            .args(["-a", "256"])
            .arg(&target)
            .output()
            .map_err(|_| 2i32)?;
        if !out.status.success() {
            return Err(out.status.code().unwrap_or(1));
        }
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string()
    } else {
        eprintln!("sha256sum or shasum not found");
        return Err(2);
    };
    if actual != expected {
        eprintln!("sha256 mismatch for {file}");
        return Err(1);
    }
    Ok(())
}

struct TempDir {
    path: PathBuf,
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_temp_dir(prefix: &str) -> Result<TempDir, String> {
    let base = env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0u32..64 {
        let candidate = base.join(format!("{prefix}.{pid}.{nanos}.{attempt}"));
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&candidate) {
            Ok(()) => return Ok(TempDir { path: candidate }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("mktemp failed: {e}")),
        }
    }
    Err("mktemp failed".to_string())
}

fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    let meta =
        fs::symlink_metadata(src).map_err(|e| format!("stat failed: {}: {e}", src.display()))?;
    if meta.file_type().is_symlink() {
        let target =
            fs::read_link(src).map_err(|e| format!("readlink failed: {}: {e}", src.display()))?;
        if dst.symlink_metadata().is_ok() {
            let _ = fs::remove_file(dst);
        }
        std::os::unix::fs::symlink(&target, dst)
            .map_err(|e| format!("symlink failed: {}: {e}", dst.display()))?;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst).map_err(|e| format!("mkdir failed: {}: {e}", dst.display()))?;
        let entries =
            fs::read_dir(src).map_err(|e| format!("read_dir failed: {}: {e}", src.display()))?;
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for entry in paths {
            let name = entry
                .file_name()
                .ok_or_else(|| format!("invalid entry under {}", src.display()))?;
            copy_tree(&entry, &dst.join(name))?;
        }
        let perm = fs::Permissions::from_mode(meta.permissions().mode());
        fs::set_permissions(dst, perm)
            .map_err(|e| format!("chmod failed: {}: {e}", dst.display()))?;
        return Ok(());
    }
    fs::copy(src, dst)
        .map_err(|e| format!("copy failed: {} -> {}: {e}", src.display(), dst.display()))?;
    let perm = fs::Permissions::from_mode(meta.permissions().mode());
    fs::set_permissions(dst, perm).map_err(|e| format!("chmod failed: {}: {e}", dst.display()))?;
    Ok(())
}

fn copy_dir_contents(src: &Path, dst: &Path) -> Result<(), String> {
    let entries =
        fs::read_dir(src).map_err(|e| format!("read_dir failed: {}: {e}", src.display()))?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for entry in paths {
        let name = entry
            .file_name()
            .ok_or_else(|| format!("invalid entry under {}", src.display()))?;
        copy_tree(&entry, &dst.join(name))?;
    }
    Ok(())
}

fn install_node(cfg: &Config) -> Result<(), i32> {
    let raw = cfg
        .node_version
        .strip_prefix('v')
        .unwrap_or(&cfg.node_version);
    let version = format!("v{raw}");
    let (os, arch) = detect_platform().map_err(|e| {
        eprintln!("{e}");
        1i32
    })?;
    let file = format!("node-{version}-{os}-{arch}.tar.xz");
    let base = format!("https://nodejs.org/dist/{version}");
    let target = cfg.node_install_dir.join(&version);

    log(&format!("Node: {version} ({os}-{arch})"));
    if !cfg.apply {
        log(&format!(
            "[dry-run] download {base}/{file} and SHASUMS256.txt"
        ));
        log(&format!(
            "[dry-run] verify sha256, extract to {}",
            target.display()
        ));
        log(&format!(
            "[dry-run] symlink node/npm/npx/corepack into {}/.local/bin",
            cfg.home.display()
        ));
        return Ok(());
    }

    if find_in_path("curl").is_none() {
        eprintln!("curl not found");
        return Err(2);
    }
    if find_in_path("sha256sum").is_none() && find_in_path("shasum").is_none() {
        eprintln!("sha256sum or shasum not found");
        return Err(2);
    }
    let tmp = match make_temp_dir("dsh-install") {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return Err(1);
        }
    };
    log(&format!("downloading {base}/{file}"));
    let curl_file_out = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "15",
            "--max-time",
            "300",
            "--retry",
            "3",
            "--retry-delay",
            "2",
            "-fsSL",
            "-o",
        ])
        .arg(tmp.path.join(&file))
        .arg(format!("{base}/{file}"))
        .status();
    match curl_file_out {
        Ok(s) if s.success() => {}
        Ok(s) => return Err(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("curl: {e}");
            return Err(127);
        }
    }
    let curl_sums_out = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "15",
            "--max-time",
            "60",
            "--retry",
            "3",
            "--retry-delay",
            "2",
            "-fsSL",
            "-o",
        ])
        .arg(tmp.path.join("SHASUMS256.txt"))
        .arg(format!("{base}/SHASUMS256.txt"))
        .status();
    match curl_sums_out {
        Ok(s) if s.success() => {}
        Ok(s) => return Err(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("curl: {e}");
            return Err(127);
        }
    }
    verify_sha256(&tmp.path, &file)?;

    let tar_status = Command::new("tar")
        .args(["-xJf"])
        .arg(tmp.path.join(&file))
        .arg("-C")
        .arg(&tmp.path)
        .status();
    match tar_status {
        Ok(s) if s.success() => {}
        Ok(s) => return Err(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("tar: {e}");
            return Err(127);
        }
    }
    let local_bin = cfg.home.join(".local/bin");
    if let Err(e) = fs::create_dir_all(&target).and_then(|_| fs::create_dir_all(&local_bin)) {
        eprintln!("mkdir failed: {e}");
        return Err(1);
    }
    let extracted = tmp.path.join(format!("node-{version}-{os}-{arch}"));
    if let Err(e) = copy_dir_contents(&extracted, &target) {
        eprintln!("{e}");
        return Err(1);
    }
    for bin_name in ["node", "npm", "npx", "corepack"] {
        let src = target.join("bin").join(bin_name);
        if src.exists() {
            let dst = local_bin.join(bin_name);
            if dst.symlink_metadata().is_ok() {
                let _ = fs::remove_file(&dst);
            }
            if let Err(e) = std::os::unix::fs::symlink(&src, &dst) {
                eprintln!("symlink failed: {}: {e}", dst.display());
                return Err(1);
            }
        }
    }
    let node_bin = target.join("bin/node");
    let version_out = Command::new(&node_bin).arg("--version").output();
    let installed_version = match version_out {
        Ok(out) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim_end().to_string()
        }
        Ok(out) => return Err(out.status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("{}: {e}", node_bin.display());
            return Err(127);
        }
    };
    log(&format!("installed: {installed_version}"));
    Ok(())
}

fn install_dsh(cfg: &Config) -> Result<(), i32> {
    log(&format!(
        "DSH: npm install -g @deepseek-ai/dsh@{}",
        cfg.dsh_version
    ));
    run_command(
        cfg.apply,
        "npm",
        &[
            "install".to_string(),
            "-g".to_string(),
            format!("@deepseek-ai/dsh@{}", cfg.dsh_version),
        ],
    )
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut apply = false;
    let mut node_only = false;
    let mut dsh_only = false;
    let mut dsh_version = String::new();
    let mut node_version = String::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--apply" => apply = true,
            "--dry-run" => apply = false,
            "--node-only" => node_only = true,
            "--dsh-only" => dsh_only = true,
            "--node-version" => {
                let v = args.get(i + 1).cloned().unwrap_or_default();
                if v.is_empty() {
                    eprintln!("--node-version needs a value");
                    return ExitCode::from(2);
                }
                node_version = v;
                i += 1;
            }
            "--dsh-version" => {
                let v = args.get(i + 1).cloned().unwrap_or_default();
                if v.is_empty() {
                    eprintln!("--dsh-version needs a value");
                    return ExitCode::from(2);
                }
                dsh_version = v;
                i += 1;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}");
                eprint!("{USAGE}");
                return ExitCode::from(2);
            }
        }
        i += 1;
    }
    let home = match env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => {
            eprintln!("HOME is not set");
            return ExitCode::from(1);
        }
    };
    let node_install_dir = env::var_os("NODE_INSTALL_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/node"));
    let versions_file = match env::var_os("VERSIONS_FILE").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => script_dir().join("../dsh/versions.md"),
    };
    let mut cfg = Config {
        apply,
        node_only,
        dsh_only,
        dsh_version,
        node_version,
        node_install_dir,
        home,
        versions_file,
    };
    if cfg.versions_file.is_file() {
        if cfg.dsh_version.is_empty() {
            if let Some(v) = read_version(&cfg.versions_file, "dsh") {
                cfg.dsh_version = v;
            }
        }
        if cfg.node_version.is_empty() {
            if let Some(v) = read_version(&cfg.versions_file, "node") {
                cfg.node_version = v;
            }
        }
    }
    if cfg.dsh_version.is_empty() {
        cfg.dsh_version = "latest".to_string();
    }
    if !cfg.dsh_only {
        if cfg.node_version.is_empty() {
            match fetch_latest_lts() {
                Ok(Some(v)) => {
                    cfg.node_version = v;
                    log(&format!("resolved latest LTS: {}", cfg.node_version));
                }
                Ok(None) => {
                    eprintln!("could not resolve latest LTS");
                    return ExitCode::from(1);
                }
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            }
        }
        if let Err(code) = install_node(&cfg) {
            return ExitCode::from(code as u8);
        }
    }
    if !cfg.node_only {
        if let Err(code) = install_dsh(&cfg) {
            return ExitCode::from(code as u8);
        }
    }
    log("");
    log(&format!(
        "PATH に {}/.local/bin を追加してください（このスクリプトは変更しません）",
        cfg.home.display()
    ));
    log("DSH を更新した場合、稼働中サービスの再起動は予約リスタートで実施してください");
    log("例: systemd-run --user --on-active=120s --unit=dsh-restart \\");
    log("    /usr/bin/systemctl --user restart dsh-web-agentrouter");
    if !cfg.apply {
        log("");
        log("dry-run 完了。書き込みは行っていません。実行するなら --apply を付けてください");
    }
    ExitCode::SUCCESS
}
