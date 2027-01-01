//! リポジトリ初期設定（git config / hooks / PR テンプレート / Ruleset）を適用する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const USAGE: &str = "Usage: bootstrap-repo.rs <local-repo-dir> <owner/repo> <noreply-email>";

const PR_TEMPLATE: &str = "## 変更内容

## セキュリティ / プライバシー確認
- [ ] author / committer ともに noreply メールであることを確認した
- [ ] 実ホスト名・tailnet・IPv6・ローカル絶対パス・組織 ID が含まれていない
- [ ] 画像を追加/変更した場合、OS ユーザー名・実機スペックを目視でマスク確認した
";

fn valid_noreply(email: &str) -> bool {
    let (local, domain) = match email.split_once('@') {
        Some(v) => v,
        None => return false,
    };
    if domain != "users.noreply.github.com" {
        return false;
    }
    let (id, login) = match local.split_once('+') {
        Some(v) => v,
        None => return false,
    };
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && !login.is_empty()
        && !login.contains('@')
}

fn run_checked(cmd: &mut Command) -> Result<(), i32> {
    match cmd.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(status.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("command spawn failed: {e}");
            Err(127)
        }
    }
}

fn copy_template(src: &Path, dst: &Path, executable: bool) -> Result<(), String> {
    if !src.is_file() {
        return Err(format!("copy failed: source not found: {}", src.display()));
    }
    fs::copy(src, dst)
        .map_err(|e| format!("copy failed: {} -> {}: {e}", src.display(), dst.display()))?;
    #[cfg(unix)]
    {
        let mut mode = fs::metadata(src)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o644);
        if executable {
            mode |= 0o111;
        }
        let perm = fs::Permissions::from_mode(mode);
        fs::set_permissions(dst, perm).map_err(|e| format!("chmod failed: {}: {e}", dst.display()))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    let repo_dir = PathBuf::from(&args[0]);
    let slug = &args[1];
    let noreply_email = &args[2];
    let mut template_dir = match env::var_os("HYGIENE_TEMPLATE_DIR").filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => match env::var_os("HOME").filter(|v| !v.is_empty()) {
            Some(h) => PathBuf::from(h).join(".config/git-hygiene/templates"),
            None => {
                eprintln!("HOME is not set");
                return ExitCode::from(1);
            }
        },
    };

    if !valid_noreply(noreply_email) {
        eprintln!(
            "ERROR: NOREPLY_EMAIL must be a GitHub numeric noreply address (<id>+<login>@users.noreply.github.com): {noreply_email}"
        );
        return ExitCode::from(1);
    }
    if !repo_dir.is_dir() {
        eprintln!("not a directory: {}", repo_dir.display());
        return ExitCode::from(1);
    }
    if template_dir.is_relative() {
        template_dir = repo_dir.join(&template_dir);
    }

    for (key, value) in [
        ("user.useConfigOnly", "true"),
        ("user.email", noreply_email.as_str()),
        ("core.hooksPath", ".githooks"),
    ] {
        if let Err(code) = run_checked(
            Command::new("git")
                .current_dir(&repo_dir)
                .args(["config", "--local", key, value]),
        ) {
            return ExitCode::from(code as u8);
        }
    }

    if let Err(e) = fs::create_dir_all(repo_dir.join(".githooks")) {
        eprintln!("mkdir failed: {e}");
        return ExitCode::from(1);
    }
    if let Err(e) = fs::create_dir_all(repo_dir.join(".github/workflows")) {
        eprintln!("mkdir failed: {e}");
        return ExitCode::from(1);
    }
    for (name, executable) in [("pre-commit", true), ("pre-push", true)] {
        if let Err(e) = copy_template(
            &template_dir.join(name),
            &repo_dir.join(".githooks").join(name),
            executable,
        ) {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    }
    if let Err(e) = copy_template(
        &template_dir.join("security-gates.yml"),
        &repo_dir.join(".github/workflows/security-gates.yml"),
        false,
    ) {
        eprintln!("{e}");
        return ExitCode::from(1);
    }
    if let Err(e) = fs::write(
        repo_dir.join(".github/pull_request_template.md"),
        PR_TEMPLATE,
    ) {
        eprintln!("write failed: {e}");
        return ExitCode::from(1);
    }

    let gh_out = Command::new("gh")
        .current_dir(&repo_dir)
        .args([
            "repo",
            "view",
            slug,
            "--json",
            "isPrivate",
            "-q",
            ".isPrivate",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output();
    let is_private = match gh_out {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        Ok(out) => return ExitCode::from(out.status.code().unwrap_or(1) as u8),
        Err(e) => {
            eprintln!("gh spawn failed: {e}");
            return ExitCode::from(127);
        }
    };
    if is_private == "false" {
        println!("公開リポジトリのため Ruleset を適用します: {slug}");
        let ruleset = template_dir.join("ruleset-public.json");
        let status = Command::new("gh")
            .current_dir(&repo_dir)
            .args(["api", "--method", "POST"])
            .arg(format!("repos/{slug}/rulesets"))
            .arg("--input")
            .arg(&ruleset)
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => return ExitCode::from(s.code().unwrap_or(1) as u8),
            Err(e) => {
                eprintln!("gh spawn failed: {e}");
                return ExitCode::from(127);
            }
        }
    } else {
        println!("[WARN] {slug} は private です。GitHub 無料プランでは private リポの Ruleset が利用できません。");
        println!("       代替策: ローカルフック + 週次 repo-hygiene-audit + public 昇格前チェックを適用してください。");
    }

    println!("Bootstrap 完了: {slug}");
    ExitCode::SUCCESS
}
