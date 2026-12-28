//! Tests for export-instructions.rs（--apply 時の秘密スキャン）。
//! Run: rust-script tools/test-export-instructions.rs
//! Overrides: EXPORT_RS=/path/to/export-instructions.rs (default: alongside this script)

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

// ダミー秘密。ソースに完全な形を残さないよう実行時に連結する。
const SECRET_SUFFIX: &str = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8";
const LARGE: usize = 600_000;

struct WorkDir {
    path: PathBuf,
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_work_dir() -> Result<WorkDir, String> {
    let base = env::temp_dir();
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0u32..64 {
        let path = base.join(format!("dsh-test-export-{pid}-{nanos}-{attempt}"));
        match create_work_dir(&path) {
            Ok(()) => return Ok(WorkDir { path }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("mktemp failed: {e}")),
        }
    }
    Err("mktemp failed".to_string())
}

#[cfg(unix)]
fn create_work_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(path)
}

#[cfg(not(unix))]
fn create_work_dir(path: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().create(path)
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

fn preserve_toolchain_env(cmd: &mut Command) {
    let Some(real_home) = env::var_os("HOME").filter(|v| !v.is_empty()) else {
        return;
    };
    if env::var_os("RUSTUP_HOME").is_none() {
        let candidate = PathBuf::from(&real_home).join(".rustup");
        if candidate.is_dir() {
            cmd.env("RUSTUP_HOME", candidate);
        }
    }
    if env::var_os("CARGO_HOME").is_none() {
        let candidate = PathBuf::from(&real_home).join(".cargo");
        if candidate.is_dir() {
            cmd.env("CARGO_HOME", candidate);
        }
    }
}

struct Res {
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run_export_args(export_rs: &Path, home: &Path, args: &[&str], envs: &[(&str, &str)]) -> Res {
    let mut cmd = Command::new("rust-script");
    cmd.arg(export_rs);
    cmd.args(args);
    preserve_toolchain_env(&mut cmd);
    cmd.env("HOME", home);
    cmd.env_remove("SKILLS_SRC_DIR");
    cmd.env_remove("EXPORT_SANITIZE_RULES");
    cmd.env_remove("WORKSPACE_AGENTS_MD");
    cmd.env_remove("DSH_WORKSPACE_AGENTS_MD");
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Res {
                code: 127,
                stdout: Vec::new(),
                stderr: format!("rust-script spawn failed: {e}\n").into_bytes(),
            };
        }
    };
    match child.wait_with_output() {
        Ok(Output {
            status,
            stdout,
            stderr,
        }) => Res {
            code: status.code().unwrap_or(-1),
            stdout,
            stderr,
        },
        Err(e) => Res {
            code: 127,
            stdout: Vec::new(),
            stderr: format!("rust-script wait failed: {e}\n").into_bytes(),
        },
    }
}

fn run_export(export_rs: &Path, home: &Path) -> Res {
    run_export_args(export_rs, home, &["--apply"], &[])
}

// 一時リポジトリを用意する。repo はスクリプト自身の位置から決まるため、
// export-instructions.rs を tools/ へコピーし、instructions/AGENTS を作る。
fn setup_repo(work: &Path, export_rs: &Path, name: &str) -> Result<(PathBuf, PathBuf), String> {
    let dir = work.join(name);
    let repo = dir.join("repo");
    let home = dir.join("home");
    fs::create_dir_all(repo.join("tools"))
        .and_then(|_| fs::create_dir_all(repo.join("instructions/AGENTS")))
        .and_then(|_| fs::create_dir_all(home.join(".config/opencode")))
        .map_err(|e| format!("setup failed: {e}"))?;
    fs::copy(export_rs, repo.join("tools/export-instructions.rs"))
        .map_err(|e| format!("copy failed: {e}"))?;
    let mut check_script = script_dir().join("check-agents-sync.sh");
    if !check_script.is_file() {
        if let Some(parent) = export_rs.parent() {
            let candidate = parent.join("check-agents-sync.sh");
            if candidate.is_file() {
                check_script = candidate;
            }
        }
    }
    if check_script.is_file() {
        fs::copy(&check_script, repo.join("tools/check-agents-sync.sh"))
            .map_err(|e| format!("copy check script failed: {e}"))?;
    }
    Ok((repo, home))
}

fn write_large_file(path: &Path, needle: Option<&str>, byte: u8) -> Result<usize, String> {
    let mut data = vec![byte; LARGE];
    if let Some(needle) = needle {
        data.extend_from_slice(needle.as_bytes());
        data.push(b'\n');
    }
    fs::write(path, &data).map_err(|e| format!("write failed: {e}"))?;
    Ok(data.len())
}

struct Runner {
    pass: usize,
    fail: usize,
}

impl Runner {
    fn new() -> Self {
        Self { pass: 0, fail: 0 }
    }

    fn check(&mut self, desc: &str, cond: bool) {
        if cond {
            self.pass += 1;
            println!("ok   - {desc}");
        } else {
            self.fail += 1;
            println!("FAIL - {desc}");
        }
    }
}

fn dummy_secret() -> String {
    format!("ghp_{SECRET_SUFFIX}")
}

fn contains_sub(bytes: &[u8], pat: &str) -> bool {
    String::from_utf8_lossy(bytes).contains(pat)
}

fn check_exit(r: &mut Runner, res: &Res, expected: i32) {
    let ok = res.code == expected;
    r.check(&format!("exit code is {expected} (got {})", res.code), ok);
    if !ok {
        eprintln!(
            "  stderr: {}",
            String::from_utf8_lossy(&res.stderr).trim_end()
        );
    }
}

fn write_sync_manifest(repo: &Path) -> Result<(), String> {
    let manifest = r#"{
  "canonical_repo": "<private-repo>",
  "canonical_path": "AGENTS.md",
  "public_template": "Seduce0068/agents-template",
  "mirror_path": "instructions/AGENTS/agents-AGENTS.md",
  "source_sha256": "0000000000000000000000000000000000000000000000000000000000000000",
  "mirror_sha256": "0000000000000000000000000000000000000000000000000000000000000000",
  "synced_at": "2000-01-01T00:00:00+00:00",
  "sanitized_replacements": [
    "<private-notes-repo>",
    "<private-hub-repo>"
  ],
  "max_age_days_warn": 30
}
"#;
    fs::write(
        repo.join("instructions/AGENTS/agents-AGENTS.sync.json"),
        manifest,
    )
    .map_err(|e| format!("write manifest failed: {e}"))
}

fn file_contains(path: &Path, needle: &str) -> bool {
    fs::read_to_string(path)
        .map(|text| text.contains(needle))
        .unwrap_or(false)
}

fn run_check_script(repo: &Path, args: &[&str]) -> bool {
    Command::new("bash")
        .arg(repo.join("tools/check-agents-sync.sh"))
        .args(args)
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn main() -> ExitCode {
    let work = match make_work_dir() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let export_rs = env::var_os("EXPORT_RS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| script_dir().join("export-instructions.rs"));
    let mut r = Runner::new();

    println!("== 1. 512 KiB 未満の秘密は従来どおり検出する ==");
    match setup_repo(&work.path, &export_rs, "small-secret") {
        Ok((repo, home)) => {
            let src = home.join(".config/opencode/AGENTS.md");
            let _ = fs::write(&src, format!("{}\n", dummy_secret()));
            let res = run_export(&repo.join("tools/export-instructions.rs"), &home);
            check_exit(&mut r, &res, 2);
            r.check(
                "hit count is 1",
                contains_sub(&res.stdout, "secret/private hits: 1"),
            );
            r.check(
                "hit names the file",
                contains_sub(&res.stdout, "config-opencode-AGENTS.md:github-token"),
            );
        }
        Err(e) => r.check(&e, false),
    }

    println!("== 2. 512 KiB 超のファイル内の秘密も検出する ==");
    match setup_repo(&work.path, &export_rs, "large-secret") {
        Ok((repo, home)) => {
            let src = home.join(".config/opencode/AGENTS.md");
            match write_large_file(&src, Some(&dummy_secret()), b'a') {
                Ok(size) => r.check(
                    &format!("file is larger than 512 KiB (got {size})"),
                    size > 512 * 1024,
                ),
                Err(e) => r.check(&e, false),
            }
            let res = run_export(&repo.join("tools/export-instructions.rs"), &home);
            check_exit(&mut r, &res, 2);
            r.check(
                "hit count is 1",
                contains_sub(&res.stdout, "secret/private hits: 1"),
            );
            r.check(
                "hit names the large file",
                contains_sub(&res.stdout, "config-opencode-AGENTS.md:github-token"),
            );
        }
        Err(e) => r.check(&e, false),
    }

    println!("== 3. 512 KiB 超の無害なテキストは誤検出しない ==");
    match setup_repo(&work.path, &export_rs, "large-clean") {
        Ok((repo, home)) => {
            let src = home.join(".config/opencode/AGENTS.md");
            let _ = write_large_file(&src, None, b'a');
            let res = run_export(&repo.join("tools/export-instructions.rs"), &home);
            check_exit(&mut r, &res, 0);
            r.check(
                "hit count is 0",
                contains_sub(&res.stdout, "secret/private hits: 0"),
            );
        }
        Err(e) => r.check(&e, false),
    }

    println!("== 4. 512 KiB 超のバイナリは誤検出しない ==");
    match setup_repo(&work.path, &export_rs, "large-binary") {
        Ok((repo, home)) => {
            let src = home.join(".config/opencode/AGENTS.md");
            let _ = write_large_file(&src, None, 0xFF);
            let res = run_export(&repo.join("tools/export-instructions.rs"), &home);
            check_exit(&mut r, &res, 0);
            r.check(
                "hit count is 0",
                contains_sub(&res.stdout, "secret/private hits: 0"),
            );
        }
        Err(e) => r.check(&e, false),
    }

    println!("== 5. 非公開リポジトリ名を決定論的にサニタイズしマニフェストを更新する ==");
    match setup_repo(&work.path, &export_rs, "sanitize") {
        Ok((repo, home)) => {
            let mirror = repo.join("instructions/AGENTS/agents-AGENTS.md");
            let rules = r#"{
  "<private-notes-repo>": ["dummy-private-notes"],
  "<private-hub-repo>": ["dummy-private-hub"]
}
"#;
            let setup_ok = fs::write(&mirror, "old mirror\n").is_ok()
                && write_sync_manifest(&repo).is_ok()
                && fs::write(
                    repo.join("tools/export-instructions.sanitize.local.json"),
                    rules,
                )
                .is_ok()
                && fs::create_dir_all(home.join(".agents")).is_ok()
                && fs::write(
                    home.join(".agents/AGENTS.md"),
                    "notes repo: dummy-private-notes\nhub repo: dummy-private-hub/memory\n",
                )
                .is_ok();
            r.check("sanitize setup", setup_ok);
            if setup_ok {
                let res = run_export(&repo.join("tools/export-instructions.rs"), &home);
                check_exit(&mut r, &res, 0);
                r.check(
                    "mirror has notes placeholder",
                    file_contains(&mirror, "<private-notes-repo>"),
                );
                r.check(
                    "mirror has hub placeholder",
                    file_contains(&mirror, "<private-hub-repo>"),
                );
                r.check(
                    "mirror has no dummy notes repo",
                    !file_contains(&mirror, "dummy-private-notes"),
                );
                r.check(
                    "mirror has no dummy hub repo",
                    !file_contains(&mirror, "dummy-private-hub"),
                );
                let manifest_text =
                    fs::read_to_string(repo.join("instructions/AGENTS/agents-AGENTS.sync.json"))
                        .unwrap_or_default();
                r.check(
                    "manifest hashes and synced_at updated",
                    !manifest_text.contains("2000-01-01T00:00:00+00:00")
                        && !manifest_text.contains(
                            "0000000000000000000000000000000000000000000000000000000000000000",
                        ),
                );
                let canonical = home.join(".agents/AGENTS.md");
                let canonical_arg = canonical.to_string_lossy().into_owned();
                r.check(
                    "check-agents-sync --check-local passes",
                    run_check_script(&repo, &["--check-local", &canonical_arg]),
                );
            }
        }
        Err(e) => r.check(&e, false),
    }

    println!("== 6. ルールは env で指定でき、未設定時は fail-closed になる ==");
    match setup_repo(&work.path, &export_rs, "env-rules") {
        Ok((repo, home)) => {
            let mirror = repo.join("instructions/AGENTS/agents-AGENTS.md");
            let setup_ok = fs::write(&mirror, "old mirror\n").is_ok()
                && write_sync_manifest(&repo).is_ok()
                && fs::create_dir_all(home.join(".agents")).is_ok()
                && fs::write(home.join(".agents/AGENTS.md"), "notes repo: dummynotes\n").is_ok();
            r.check("env rules setup", setup_ok);
            if setup_ok {
                let res = run_export_args(
                    &repo.join("tools/export-instructions.rs"),
                    &home,
                    &["--apply"],
                    &[(
                        "EXPORT_SANITIZE_RULES",
                        r#"{"<private-notes-repo>":["dummynotes"]}"#,
                    )],
                );
                check_exit(&mut r, &res, 0);
                r.check(
                    "env rules sanitize mirror",
                    file_contains(&mirror, "<private-notes-repo>"),
                );
                r.check(
                    "env rules leave no source identifier",
                    !file_contains(&mirror, "dummynotes"),
                );
            }
        }
        Err(e) => r.check(&e, false),
    }
    match setup_repo(&work.path, &export_rs, "rules-missing") {
        Ok((repo, home)) => {
            let mirror = repo.join("instructions/AGENTS/agents-AGENTS.md");
            let setup_ok = fs::write(&mirror, "old mirror\n").is_ok()
                && write_sync_manifest(&repo).is_ok()
                && fs::create_dir_all(home.join(".agents")).is_ok()
                && fs::write(
                    home.join(".agents/AGENTS.md"),
                    "notes repo: dummy-unsanitized\n",
                )
                .is_ok();
            r.check("missing rules setup", setup_ok);
            if setup_ok {
                let res = run_export(&repo.join("tools/export-instructions.rs"), &home);
                r.check("missing rules exit code is non-zero", res.code != 0);
                r.check(
                    "missing rules explains failure",
                    contains_sub(&res.stderr, "sanitization rules are not configured"),
                );
                r.check(
                    "missing rules leaves mirror untouched",
                    !file_contains(&mirror, "dummy-unsanitized"),
                );
            }
        }
        Err(e) => r.check(&e, false),
    }

    println!("== 7. check-agents-sync ゲート失敗時はコミットしない ==");
    match setup_repo(&work.path, &export_rs, "gate-fail") {
        Ok((repo, home)) => {
            let setup_ok = fs::write(
                repo.join("instructions/AGENTS/agents-AGENTS.md"),
                "safe canonical\n",
            )
            .is_ok()
                && write_sync_manifest(&repo).is_ok()
                && fs::write(
                    repo.join("tools/export-instructions.sanitize.local.json"),
                    r#"{"<private-notes-repo>":["unused-identifier"]}"#,
                )
                .is_ok()
                && fs::create_dir_all(home.join(".agents")).is_ok()
                && fs::write(home.join(".agents/AGENTS.md"), "safe canonical\n").is_ok()
                && Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(["init", "-q"])
                    .status()
                    .map(|status| status.success())
                    .unwrap_or(false)
                && fs::write(
                    repo.join("tools/check-agents-sync.sh"),
                    "#!/usr/bin/env bash\nexit 1\n",
                )
                .is_ok();
            r.check("gate fail setup", setup_ok);
            if setup_ok {
                let res = run_export_args(
                    &repo.join("tools/export-instructions.rs"),
                    &home,
                    &["--commit"],
                    &[],
                );
                r.check("gate failure exit code is non-zero", res.code != 0);
                let commits = Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(["rev-list", "--count", "--all"])
                    .output()
                    .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                    .unwrap_or_default();
                r.check("gate failure makes no commit", commits == "0");
            }
        }
        Err(e) => r.check(&e, false),
    }

    println!("== 8. workspace AGENTS は統一後パスまたは env override を使う ==");
    match setup_repo(&work.path, &export_rs, "workspace-default") {
        Ok((repo, home)) => {
            let setup_ok = fs::create_dir_all(home.join("work/repos")).is_ok()
                && fs::write(home.join("work/repos/AGENTS.md"), "workspace default\n").is_ok();
            r.check("workspace default setup", setup_ok);
            if setup_ok {
                let res = run_export(&repo.join("tools/export-instructions.rs"), &home);
                check_exit(&mut r, &res, 0);
                r.check(
                    "unified workspace path copied",
                    file_contains(
                        &repo.join("instructions/AGENTS/workspace-AGENTS.md"),
                        "workspace default",
                    ),
                );
            }
        }
        Err(e) => r.check(&e, false),
    }
    match setup_repo(&work.path, &export_rs, "workspace-env") {
        Ok((repo, home)) => {
            let custom_dir = work.path.join("custom");
            let custom = custom_dir.join("AGENTS.md");
            let setup_ok = fs::create_dir_all(&custom_dir).is_ok()
                && fs::write(&custom, "workspace custom\n").is_ok();
            r.check("workspace env setup", setup_ok);
            if setup_ok {
                let custom_arg = custom.to_string_lossy().into_owned();
                let res = run_export_args(
                    &repo.join("tools/export-instructions.rs"),
                    &home,
                    &["--apply"],
                    &[("WORKSPACE_AGENTS_MD", custom_arg.as_str())],
                );
                check_exit(&mut r, &res, 0);
                r.check(
                    "workspace env override copied",
                    file_contains(
                        &repo.join("instructions/AGENTS/workspace-AGENTS.md"),
                        "workspace custom",
                    ),
                );
            }
        }
        Err(e) => r.check(&e, false),
    }

    println!();
    println!("passed={} failed={}", r.pass, r.fail);
    if r.fail == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
