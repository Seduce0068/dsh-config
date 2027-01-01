//! Tests for spill.rs (dsh-spill). Run: rust-script tools/test-spill.rs
//! Overrides: SPILL_RS=/path/to/spill.rs (default: alongside this script)

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::time::{Duration, SystemTime};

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
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0u32..64 {
        let path = base.join(format!("dsh-test-spill-{pid}-{nanos}-{attempt}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        match builder.create(&path) {
            Ok(()) => return Ok(WorkDir { path }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("mktemp failed: {e}")),
        }
    }
    Err("mktemp failed".to_string())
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

struct Res {
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[derive(Clone, Copy)]
enum EnvSetting<'a> {
    Keep,
    Remove,
    Set(&'a Path),
}

fn apply_env(cmd: &mut Command, name: &str, setting: EnvSetting<'_>) {
    match setting {
        EnvSetting::Keep => {}
        EnvSetting::Remove => {
            cmd.env_remove(name);
        }
        EnvSetting::Set(value) => {
            cmd.env(name, value);
        }
    }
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

fn run_spill_env(
    spill_rs: &Path,
    args: &[String],
    input: Option<&[u8]>,
    dsh_spill_dir: EnvSetting<'_>,
    xdg_cache_home: EnvSetting<'_>,
    home: EnvSetting<'_>,
) -> Res {
    let mut cmd = Command::new("rust-script");
    cmd.arg(spill_rs).args(args);
    preserve_toolchain_env(&mut cmd);
    apply_env(&mut cmd, "DSH_SPILL_DIR", dsh_spill_dir);
    apply_env(&mut cmd, "XDG_CACHE_HOME", xdg_cache_home);
    apply_env(&mut cmd, "HOME", home);
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Res {
                code: 127,
                stdout: Vec::new(),
                stderr: format!("rust-script spawn failed: {e}\n").into_bytes(),
            };
        }
    };
    if let Some(data) = input {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data);
        }
    }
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

fn run_spill(spill_rs: &Path, spill_dir: &Path, args: &[String], input: Option<&[u8]>) -> Res {
    run_spill_env(
        spill_rs,
        args,
        input,
        EnvSetting::Set(spill_dir),
        EnvSetting::Keep,
        EnvSetting::Keep,
    )
}

fn to_args(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

struct Runner {
    pass: usize,
    fail: usize,
}

impl Runner {
    fn new() -> Self {
        Self { pass: 0, fail: 0 }
    }

    fn ok(&mut self, desc: &str) {
        self.pass += 1;
        println!("ok {} - {}", self.pass, desc);
    }

    fn bad(&mut self, desc: &str) {
        self.fail += 1;
        println!("FAIL - {desc}");
    }

    fn check(&mut self, desc: &str, cond: bool) {
        if cond {
            self.ok(desc);
        } else {
            self.bad(desc);
        }
    }
}

fn contains_line(bytes: &[u8], line: &str) -> bool {
    String::from_utf8_lossy(bytes).lines().any(|l| l == line)
}

fn contains_sub(bytes: &[u8], pat: &str) -> bool {
    String::from_utf8_lossy(bytes).contains(pat)
}

fn spill_path_from(stderr: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stderr);
    let start = text.find("full-output=")? + "full-output=".len();
    let rest = &text[start..];
    let end = rest
        .find(|c: char| c == ' ' || c == '\n' || c == '\r' || c == '\t')
        .unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(rest[..end].to_string())
    }
}

fn files_in_dir(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_string());
            }
        }
    }
    names.sort();
    names
}

fn assert_no_spill_files(r: &mut Runner, spill_dir: &Path, desc: &str) {
    let names = files_in_dir(spill_dir);
    if spill_dir.is_dir() && !names.is_empty() {
        r.bad(&format!(
            "{desc} (spill dir not empty: {})",
            names.join(" ")
        ));
    } else {
        r.ok(desc);
    }
}

fn set_age_25h(path: &Path) -> Result<(), String> {
    let now = SystemTime::now();
    let old = now
        .checked_sub(Duration::from_secs(25 * 3600))
        .ok_or_else(|| "time arithmetic failed".to_string())?;
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| format!("open failed: {e}"))?;
    let times = fs::FileTimes::new().set_modified(old);
    file.set_times(times)
        .map_err(|e| format!("set_times failed: {e}"))
}

fn input_seq(upto: usize, marker_line: usize, marker: &str) -> Vec<u8> {
    let mut s = String::new();
    for i in 1..=upto {
        if i == marker_line {
            s.push_str(marker);
        } else {
            s.push_str(&i.to_string());
        }
        s.push('\n');
    }
    s.into_bytes()
}

fn main() -> ExitCode {
    let work = match make_work_dir() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let spill_rs = env::var_os("SPILL_RS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| script_dir().join("spill.rs"));
    let spill_dir = work.path.join("spill");
    let input_path = work.path.join("in.txt");
    let mut r = Runner::new();

    let spill = |args: &[&str], input: Option<&[u8]>| -> Res {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        run_spill(&spill_rs, &spill_dir, &owned, input)
    };

    let _ = spill(&["--filter", "--label", "warm"], Some(b"warm\n"));

    println!("== 1. under-threshold filter passthrough ==");
    let input = b"hello\nworld\n";
    let _ = fs::write(&input_path, input);
    let res = spill(&["--filter", "--label", "small"], Some(input));
    r.check("filter exit 0", res.code == 0);
    r.check("filter stdout verbatim", res.stdout == input);
    r.check("filter stderr empty", res.stderr.is_empty());
    assert_no_spill_files(&mut r, &spill_dir, "no spill file under threshold");

    println!("== 2. under-threshold run mode: passthrough + exit code ==");
    let res = spill(
        &[
            "--label",
            "ok",
            "--",
            "bash",
            "-c",
            "echo hi; echo err >&2; exit 3",
        ],
        None,
    );
    r.check("child exit 3 propagated", res.code == 3);
    r.check("stdout passthrough", contains_line(&res.stdout, "hi"));
    r.check(
        "stderr passthrough (no footer)",
        contains_line(&res.stderr, "err"),
    );
    assert_no_spill_files(&mut r, &spill_dir, "no spill file in run passthrough");

    println!("== 3. over-threshold run mode (500 lines): bounded return + spill file ==");
    let script = "seq 1 500 | sed \"s/^250$/UNIQUE-MIDDLE-LINE-250/\"\necho \"NEEDLE-ERROR-MARKER\" >&2\nexit 7";
    let res = spill(&["--label", "demo", "--", "bash", "-c", script], None);
    r.check("child exit 7 propagated", res.code == 7);
    let total = res.stdout.len() + res.stderr.len();
    r.check(
        &format!("returned bytes within 8192 (got {total})"),
        total <= 8192,
    );
    r.check("head line retained", contains_line(&res.stdout, "1"));
    r.check("tail line retained", contains_line(&res.stdout, "500"));
    r.check(
        "middle line NOT in returned output",
        !contains_sub(&res.stdout, "UNIQUE-MIDDLE-LINE-250")
            && !contains_sub(&res.stderr, "UNIQUE-MIDDLE-LINE-250"),
    );
    r.check(
        "stderr line retained",
        contains_sub(&res.stderr, "NEEDLE-ERROR-MARKER"),
    );
    r.check(
        "footer carries exit code",
        contains_sub(&res.stderr, "[dsh-spill] exit=7"),
    );
    let spill_path = spill_path_from(&res.stderr);
    r.check(
        "footer carries spill path",
        spill_path.as_ref().map(|p| !p.is_empty()).unwrap_or(false),
    );
    let spill_path = spill_path.unwrap_or_default();
    let spill_path_obj = PathBuf::from(&spill_path);
    r.check(
        "spill path under spill dir",
        spill_path_obj.parent() == Some(spill_dir.as_path()),
    );
    r.check("spill file exists", spill_path_obj.is_file());
    let spill_text = fs::read(&spill_path_obj).unwrap_or_default();
    r.check(
        "middle line re-fetchable from spill file",
        contains_sub(&spill_text, "UNIQUE-MIDDLE-LINE-250"),
    );
    r.check(
        "error line re-fetchable from spill file",
        contains_sub(&spill_text, "NEEDLE-ERROR-MARKER"),
    );
    r.check(
        "spill file has full 500 lines worth",
        contains_sub(&spill_text, "500"),
    );

    println!("== 4. over-threshold filter mode (pipe) ==");
    let pipe_input = input_seq(600, 599, "PIPE-MIDDLE-MARKER-599");
    let res = spill(&["--filter", "--label", "pipe-test"], Some(&pipe_input));
    r.check("filter exit 0 on spill", res.code == 0);
    let total = res.stdout.len() + res.stderr.len();
    r.check(
        &format!("filter returned bytes within 8192 (got {total})"),
        total <= 8192,
    );
    let spill_path = spill_path_from(&res.stderr).unwrap_or_default();
    let spill_path_obj = PathBuf::from(&spill_path);
    r.check("filter spill file exists", spill_path_obj.is_file());
    let spill_text = fs::read(&spill_path_obj).unwrap_or_default();
    r.check(
        "filter marker re-fetchable",
        contains_sub(&spill_text, "PIPE-MIDDLE-MARKER-599"),
    );

    println!("== 5. byte-threshold spill (1 huge line) ==");
    let big_input = vec![b'x'; 9000];
    let res = spill(&["--filter", "--label", "bigline"], Some(&big_input));
    let total = res.stdout.len() + res.stderr.len();
    r.check(
        &format!("big-line returned bytes within 8192 (got {total})"),
        total <= 8192,
    );
    let spill_path = spill_path_from(&res.stderr).unwrap_or_default();
    let spill_path_obj = PathBuf::from(&spill_path);
    r.check("big-line spill file exists", spill_path_obj.is_file());
    let size = fs::metadata(&spill_path_obj).map(|m| m.len()).unwrap_or(0);
    r.check(
        &format!("big-line spill holds >=9000 bytes (got {size})"),
        size >= 9000,
    );

    println!("== 6. cleanup: only >24h files removed ==");
    let _ = fs::create_dir_all(&spill_dir);
    let _ = fs::write(spill_dir.join("old.log"), b"old\n");
    let _ = fs::write(spill_dir.join("new.log"), b"new\n");
    if let Err(e) = set_age_25h(&spill_dir.join("old.log")) {
        eprintln!("warning: {e}");
    }
    let _ = spill(&["--cleanup-only"], None);
    r.check("25h-old file removed", !spill_dir.join("old.log").exists());
    r.check("fresh file kept", spill_dir.join("new.log").exists());

    println!("== 7. cleanup runs best-effort on ordinary startup ==");
    let _ = fs::write(spill_dir.join("old2.log"), b"old2\n");
    if let Err(e) = set_age_25h(&spill_dir.join("old2.log")) {
        eprintln!("warning: {e}");
    }
    let _ = spill(&["--filter", "--label", "small2"], Some(b"x\n"));
    r.check(
        "startup cleanup removed old2",
        !spill_dir.join("old2.log").exists(),
    );
    r.check(
        "startup cleanup kept new.log",
        spill_dir.join("new.log").exists(),
    );

    println!("== 8. label sanitization (no path traversal, no secrets in name) ==");
    let label_input = input_seq(200, 0, "");
    let res = spill(
        &["--filter", "--label", "../../evil-secret"],
        Some(&label_input),
    );
    let spill_path = spill_path_from(&res.stderr).unwrap_or_default();
    let spill_path_obj = PathBuf::from(&spill_path);
    r.check(
        "traversal label still spilled inside dir",
        spill_path_obj.parent() == Some(spill_dir.as_path()),
    );
    r.check(
        "no traversal in returned path",
        !contains_sub(&res.stderr, "../"),
    );
    let base_name = spill_path_obj
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    r.check("filename has no leading dot", !base_name.starts_with('.'));
    let after_last_slash = spill_path.rsplit('/').next().unwrap_or("");
    r.check(
        "filename is a single path component",
        !base_name.is_empty() && base_name == after_last_slash,
    );

    println!("== 9. signal exit propagation ==");
    let res = spill(
        &["--label", "sig", "--", "bash", "-c", "kill -TERM $$"],
        None,
    );
    r.check("SIGTERM child -> exit 143", res.code == 143);

    println!("== 10. missing command -> 127 ==");
    let res = spill(
        &["--label", "nf", "--", "dsh-spill-nonexistent-cmd-xyz"],
        None,
    );
    r.check("not-found exit 127", res.code == 127);

    println!("== 11. default spill dir: XDG_CACHE_HOME ==");
    let xdg_root = work.path.join("xdg-root");
    let expected_xdg = xdg_root.join("dsh-spill");
    let xdg_input = input_seq(200, 199, "XDG-MIDDLE-MARKER");
    let res = run_spill_env(
        &spill_rs,
        &to_args(&["--filter", "--label", "xdg-default"]),
        Some(&xdg_input),
        EnvSetting::Remove,
        EnvSetting::Set(&xdg_root),
        EnvSetting::Keep,
    );
    r.check("XDG default exit 0", res.code == 0);
    let xdg_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "XDG_CACHE_HOME/dsh-spill used",
        xdg_path.parent() == Some(expected_xdg.as_path()),
    );
    r.check("XDG spill file exists", xdg_path.is_file());
    let res = run_spill_env(
        &spill_rs,
        &to_args(&["--filter", "--label", "xdg-empty-env"]),
        Some(&xdg_input),
        EnvSetting::Set(Path::new("")),
        EnvSetting::Set(&xdg_root),
        EnvSetting::Keep,
    );
    let empty_env_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "empty DSH_SPILL_DIR falls through to XDG_CACHE_HOME",
        empty_env_path.parent() == Some(expected_xdg.as_path()),
    );
    let precedence_dir = work.path.join("dsh-precedence-spill");
    let res = run_spill_env(
        &spill_rs,
        &to_args(&["--filter", "--label", "dsh-precedence"]),
        Some(&xdg_input),
        EnvSetting::Set(&precedence_dir),
        EnvSetting::Set(&xdg_root),
        EnvSetting::Keep,
    );
    let precedence_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "DSH_SPILL_DIR takes precedence over XDG_CACHE_HOME",
        precedence_path.parent() == Some(precedence_dir.as_path()),
    );
    r.check("DSH_SPILL_DIR spill file exists", precedence_path.is_file());

    println!("== 12. default spill dir: HOME/.cache/dsh-spill ==");
    let fake_home = work.path.join("fake-home");
    let _ = fs::create_dir_all(&fake_home);
    let expected_home_cache = fake_home.join(".cache").join("dsh-spill");
    let home_input = input_seq(200, 198, "HOME-MIDDLE-MARKER");
    let res = run_spill_env(
        &spill_rs,
        &to_args(&["--filter", "--label", "home-default"]),
        Some(&home_input),
        EnvSetting::Remove,
        EnvSetting::Remove,
        EnvSetting::Set(&fake_home),
    );
    r.check("HOME default exit 0", res.code == 0);
    let home_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "HOME/.cache/dsh-spill used",
        home_path.parent() == Some(expected_home_cache.as_path()),
    );
    r.check("HOME cache spill file exists", home_path.is_file());
    let res = run_spill_env(
        &spill_rs,
        &to_args(&["--filter", "--label", "home-empty-xdg"]),
        Some(&home_input),
        EnvSetting::Remove,
        EnvSetting::Set(Path::new("")),
        EnvSetting::Set(&fake_home),
    );
    let empty_xdg_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "empty XDG_CACHE_HOME falls through to HOME cache",
        empty_xdg_path.parent() == Some(expected_home_cache.as_path()),
    );

    println!("== 13. --spill-dir supports ~ and ~/ expansion ==");
    let expected_tilde_dir = fake_home.join("tilde-flag-spill");
    let res = run_spill_env(
        &spill_rs,
        &to_args(&[
            "--filter",
            "--label",
            "tilde-flag",
            "--spill-dir",
            "~/tilde-flag-spill",
        ]),
        Some(&home_input),
        EnvSetting::Remove,
        EnvSetting::Remove,
        EnvSetting::Set(&fake_home),
    );
    let tilde_flag_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "--spill-dir ~/dir expanded",
        tilde_flag_path.parent() == Some(expected_tilde_dir.as_path()),
    );
    r.check("tilde-flag spill file exists", tilde_flag_path.is_file());
    let res = run_spill_env(
        &spill_rs,
        &to_args(&["--filter", "--label", "tilde-bare", "--spill-dir", "~"]),
        Some(&home_input),
        EnvSetting::Remove,
        EnvSetting::Remove,
        EnvSetting::Set(&fake_home),
    );
    let tilde_bare_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "--spill-dir ~ expanded to HOME",
        tilde_bare_path.parent() == Some(fake_home.as_path()),
    );
    let expected_eq_dir = fake_home.join("tilde-eq-spill");
    let res = run_spill_env(
        &spill_rs,
        &to_args(&[
            "--filter",
            "--label",
            "tilde-eq",
            "--spill-dir=~/tilde-eq-spill",
        ]),
        Some(&home_input),
        EnvSetting::Remove,
        EnvSetting::Remove,
        EnvSetting::Set(&fake_home),
    );
    let tilde_eq_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "--spill-dir=~/dir expanded",
        tilde_eq_path.parent() == Some(expected_eq_dir.as_path()),
    );

    println!("== 14. DSH_SPILL_DIR supports ~ expansion ==");
    let expected_env_tilde = fake_home.join("dsh-env-tilde");
    let res = run_spill_env(
        &spill_rs,
        &to_args(&["--filter", "--label", "env-tilde"]),
        Some(&home_input),
        EnvSetting::Set(Path::new("~/dsh-env-tilde")),
        EnvSetting::Remove,
        EnvSetting::Set(&fake_home),
    );
    r.check("DSH_SPILL_DIR exit 0", res.code == 0);
    let env_tilde_path = PathBuf::from(spill_path_from(&res.stderr).unwrap_or_default());
    r.check(
        "DSH_SPILL_DIR ~/dir expanded",
        env_tilde_path.parent() == Some(expected_env_tilde.as_path()),
    );
    r.check("env-tilde spill file exists", env_tilde_path.is_file());

    println!("== 15. spill write failure is fail-open ==");
    let not_a_dir = work.path.join("not-a-dir");
    let _ = fs::write(&not_a_dir, b"file\n");
    let not_a_dir_arg = not_a_dir.to_string_lossy().into_owned();
    let write_fail_args = vec![
        "--filter",
        "--label",
        "write-fail",
        "--spill-dir",
        not_a_dir_arg.as_str(),
    ];
    let res = run_spill_env(
        &spill_rs,
        &to_args(&write_fail_args),
        Some(&home_input),
        EnvSetting::Remove,
        EnvSetting::Remove,
        EnvSetting::Set(&fake_home),
    );
    r.check("write failure filter exit 0", res.code == 0);
    let total = res.stdout.len() + res.stderr.len();
    r.check(
        &format!("write failure returned bytes within 8192 (got {total})"),
        total <= 8192,
    );
    r.check(
        "write failure footer marks spill-write-failed",
        contains_sub(&res.stderr, "spill-write-failed"),
    );
    r.check(
        "write failure head line retained",
        contains_line(&res.stdout, "1"),
    );
    r.check(
        "write failure tail line retained",
        contains_line(&res.stdout, "200"),
    );

    println!();
    println!("passed={} failed={}", r.pass, r.fail);
    if r.fail == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
