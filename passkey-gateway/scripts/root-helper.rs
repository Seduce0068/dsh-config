//! root-helper: ゲート運用に必要な固定操作だけを提供する。
//!
//! sudoers では本スクリプト 1 本のみ許可する想定（引数は検証する）。
//! 元のシェル版と同じコマンド群を実行するが、シェルを介さず引数を直接検証する。
//! `--dry-run` は mount/iptables/install などの外部コマンドを実行せず計画のみ表示する。

#![forbid(unsafe_code)]
#![deny(warnings)]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "Usage: root-helper.rs [--dry-run] <command> [ARGS]

Commands:
  mount-disk                              バックアップディスクを RW でマウント
  umount-disk                             このプロセスがマウントした場合のみアンマウント
  block-tailnet                           tailscale0 の tcp/49374 を DROP するルールを追加
  publish-backup <stage-dir> <name>       ステージをディスクへコピーしハッシュ検証・世代管理
  collect-sudoers <dest-dir>              sudoers.d の対象ファイルを退避
  restart-stack                           dsh-passkey-stack.service を再起動
  check-block                             block-tailnet ルールの有無を確認
  ufw-status                              ufw status numbered を表示
  verify-backup <dir>                     マウント先配下のバックアップをハッシュ検証

Options:
  --dry-run    外部コマンドを実行せず計画のみ表示
  -h, --help   このヘルプ

環境変数（テスト・上書き用）:
  DSH_ROOT_HELPER_DRY_RUN  1/true で --dry-run と同等
  DSH_ROOT_HELPER_MNT      マウント先（既定: /mnt/timeshift）
  DSH_ROOT_HELPER_DEV      デバイス（既定: /dev/disk/by-uuid/<disk-uuid>）
  DSH_ROOT_HELPER_BKROOT   バックアップ親ディレクトリ名（既定: dsh-passkey-backup）
";

const DEFAULT_UUID: &str = "<disk-uuid>";
const DEFAULT_MNT: &str = "/mnt/timeshift";
const DEFAULT_BKROOT: &str = "dsh-passkey-backup";
const KEEP: usize = 10;
const BLOCK_PORT: &str = "49374";
const SUDOERS_FILES: [&str; 4] = [
    "50-dsh-root-helper",
    "51-system-update",
    "99-nopasswd",
    "99-nopasswd.disabled",
];

fn to_os(value: &str) -> OsString {
    OsString::from(value)
}

fn path_arg(path: &Path) -> OsString {
    path.as_os_str().to_os_string()
}

fn env_path(name: &str, default: &str) -> PathBuf {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn raw_status(
    program: &str,
    args: &[OsString],
    stdout_null: bool,
    stderr_null: bool,
) -> Result<i32, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if stdout_null {
        cmd.stdout(Stdio::null());
    }
    if stderr_null {
        cmd.stderr(Stdio::null());
    }
    match cmd.status() {
        Ok(status) => Ok(status.code().unwrap_or(1)),
        Err(e) => Err(format!("{program} failed: {e}")),
    }
}

fn valid_backup_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn valid_relative_dir(dir: &str) -> bool {
    if dir.is_empty() || dir.starts_with('/') || dir == "." || dir == ".." {
        return false;
    }
    if !dir
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
    {
        return false;
    }
    !dir.split('/').any(|segment| segment == "." || segment == "..")
}

struct Helper {
    mnt: PathBuf,
    dev: PathBuf,
    bkroot: String,
    dry_run: bool,
    mounted_by_us: bool,
}

impl Helper {
    fn print_plan(&self, program: &str, args: &[OsString], cwd: Option<&Path>) {
        let mut line = String::new();
        if let Some(dir) = cwd {
            line.push_str(&format!("(cd {} && ", dir.display()));
        }
        line.push_str(program);
        for arg in args {
            line.push(' ');
            line.push_str(&arg.to_string_lossy());
        }
        if cwd.is_some() {
            line.push(')');
        }
        println!("[dry-run] {line}");
    }

    fn run_cmd(
        &self,
        program: &str,
        args: &[OsString],
        cwd: Option<&Path>,
        stdout_null: bool,
        stderr_null: bool,
    ) -> Result<i32, String> {
        if self.dry_run {
            self.print_plan(program, args, cwd);
            return Ok(0);
        }
        let mut cmd = Command::new(program);
        cmd.args(args);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        if stdout_null {
            cmd.stdout(Stdio::null());
        }
        if stderr_null {
            cmd.stderr(Stdio::null());
        }
        match cmd.status() {
            Ok(status) => Ok(status.code().unwrap_or(1)),
            Err(e) => Err(format!("{program} failed: {e}")),
        }
    }

    fn require_ok(
        &self,
        program: &str,
        args: &[OsString],
        cwd: Option<&Path>,
        stdout_null: bool,
        stderr_null: bool,
    ) -> Result<(), String> {
        let code = self.run_cmd(program, args, cwd, stdout_null, stderr_null)?;
        if code != 0 {
            return Err(format!("{program} exited with {code}"));
        }
        Ok(())
    }

    fn ensure_mounted(&mut self, ro: bool) -> Result<(), String> {
        if fs::metadata(&self.dev).is_err() {
            return Err("device not present".to_string());
        }
        if self.dry_run {
            println!("[dry-run] mkdir -p {}", self.mnt.display());
            println!("[dry-run] mountpoint -q {}", self.mnt.display());
            let mut args: Vec<OsString> = Vec::new();
            if ro {
                args.push(to_os("-o"));
                args.push(to_os("ro,nosuid,nodev,noexec"));
            }
            args.push(path_arg(&self.dev));
            args.push(path_arg(&self.mnt));
            self.print_plan("mount", &args, None);
            self.mounted_by_us = true;
            return Ok(());
        }
        fs::create_dir_all(&self.mnt)
            .map_err(|e| format!("mkdir failed {}: {e}", self.mnt.display()))?;
        let mounted = raw_status(
            "mountpoint",
            &[to_os("-q"), path_arg(&self.mnt)],
            false,
            false,
        )? == 0;
        if !mounted {
            let mut args: Vec<OsString> = Vec::new();
            if ro {
                args.push(to_os("-o"));
                args.push(to_os("ro,nosuid,nodev,noexec"));
            }
            args.push(path_arg(&self.dev));
            args.push(path_arg(&self.mnt));
            self.require_ok("mount", &args, None, false, false)
                .map_err(|e| format!("mount failed: {e}"))?;
            self.mounted_by_us = true;
        }
        Ok(())
    }

    fn umount_if_mounted(&mut self) -> Result<(), String> {
        if !self.mounted_by_us {
            return Ok(());
        }
        if self.dry_run {
            println!(
                "[dry-run] mountpoint -q {} && umount {}",
                self.mnt.display(),
                self.mnt.display()
            );
            self.mounted_by_us = false;
            return Ok(());
        }
        let mounted = raw_status(
            "mountpoint",
            &[to_os("-q"), path_arg(&self.mnt)],
            false,
            false,
        )
        .map(|code| code == 0)
        .unwrap_or(false);
        if mounted {
            let _ = raw_status("umount", &[path_arg(&self.mnt)], false, false);
        }
        self.mounted_by_us = false;
        Ok(())
    }

    fn prune_old_backups(&self) -> Result<(), String> {
        let root = self.mnt.join(&self.bkroot);
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(_) => return Ok(()),
        };
        let mut items: Vec<(SystemTime, PathBuf)> = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("auto-") {
                continue;
            }
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            items.push((mtime, path));
        }
        items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        for (_, path) in items.into_iter().skip(KEEP) {
            if self.dry_run {
                println!("[dry-run] rm -rf -- {}", path.display());
                continue;
            }
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("stat failed {}: {e}", path.display()))?;
            let file_type = meta.file_type();
            if file_type.is_dir() && !file_type.is_symlink() {
                fs::remove_dir_all(&path)
                    .map_err(|e| format!("rm failed {}: {e}", path.display()))?;
            } else {
                fs::remove_file(&path)
                    .map_err(|e| format!("rm failed {}: {e}", path.display()))?;
            }
        }
        Ok(())
    }

    fn publish_backup_inner(&self, src: &Path, name: &str) -> Result<(), String> {
        let dest = self.mnt.join(&self.bkroot).join(name);
        if self.dry_run {
            println!("[dry-run] mkdir -p {}", dest.display());
        } else {
            fs::create_dir_all(&dest)
                .map_err(|e| format!("mkdir failed {}: {e}", dest.display()))?;
        }
        let mut src_dot = src.as_os_str().to_os_string();
        src_dot.push("/.");
        let mut dest_slash = dest.as_os_str().to_os_string();
        dest_slash.push("/");
        self.require_ok(
            "cp",
            &[to_os("-a"), src_dot, dest_slash],
            None,
            false,
            false,
        )?;
        self.require_ok("sync", &[], None, false, false)?;
        let hash_args = [to_os("-c"), to_os("SHA256SUMS")];
        self.require_ok("sha256sum", &hash_args, Some(&dest), true, false)
            .map_err(|_| "hash mismatch".to_string())?;
        self.prune_old_backups()?;
        Ok(())
    }

    fn publish_backup(&mut self, cmd_args: &[OsString]) -> Result<i32, String> {
        let src = match cmd_args.first() {
            Some(value) if !value.is_empty() => PathBuf::from(value),
            _ => return Err("stage-dir required".to_string()),
        };
        let name_os = match cmd_args.get(1) {
            Some(value) if !value.is_empty() => value,
            _ => return Err("name required".to_string()),
        };
        let name = name_os
            .to_str()
            .filter(|name| valid_backup_name(name))
            .ok_or_else(|| "invalid name".to_string())?;
        let is_symlink = fs::symlink_metadata(&src)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if is_symlink {
            return Err("symlink stage dir not allowed".to_string());
        }
        let is_dir = fs::metadata(&src)
            .map(|meta| meta.is_dir())
            .unwrap_or(false);
        if !is_dir {
            return Err("stage dir missing".to_string());
        }
        self.ensure_mounted(false)?;
        let inner = self.publish_backup_inner(&src, name);
        let umount = self.umount_if_mounted();
        inner?;
        umount?;
        Ok(0)
    }

    fn collect_sudoers(&mut self, cmd_args: &[OsString]) -> Result<i32, String> {
        let dest = match cmd_args.first() {
            Some(value) if !value.is_empty() => PathBuf::from(value),
            _ => return Err("dest required".to_string()),
        };
        let target_user = match env::var("SUDO_USER") {
            Ok(value) if !value.is_empty() => value,
            _ => {
                let out = Command::new("id")
                    .arg("-un")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .map_err(|e| format!("id failed: {e}"))?;
                if !out.status.success() {
                    return Err("cannot determine target user".to_string());
                }
                let user = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if user.is_empty() {
                    return Err("cannot determine target user".to_string());
                }
                user
            }
        };
        let dest_symlink = fs::symlink_metadata(&dest)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if dest_symlink {
            return Err("symlink dest not allowed".to_string());
        }
        let dest_is_dir = fs::metadata(&dest).map(|meta| meta.is_dir()).unwrap_or(false);
        if !dest_is_dir {
            return Err("dest dir missing".to_string());
        }
        let sudoers_d = dest.join("sudoers.d");
        let sudoers_symlink = fs::symlink_metadata(&sudoers_d)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if sudoers_symlink {
            return Err("symlink sudoers.d not allowed".to_string());
        }
        if self.dry_run {
            println!("[dry-run] mkdir -p {}", sudoers_d.display());
        } else {
            fs::create_dir_all(&sudoers_d)
                .map_err(|e| format!("mkdir failed {}: {e}", sudoers_d.display()))?;
        }
        self.require_ok(
            "chown",
            &[
                to_os("-h"),
                to_os(&format!("{target_user}:{target_user}")),
                path_arg(&sudoers_d),
            ],
            None,
            false,
            false,
        )?;
        for file in SUDOERS_FILES {
            let source = Path::new("/etc/sudoers.d").join(file);
            if !fs::metadata(&source).map(|meta| meta.is_file()).unwrap_or(false) {
                continue;
            }
            let dest_file = sudoers_d.join(file);
            self.require_ok(
                "install",
                &[
                    to_os("-o"),
                    to_os(&target_user),
                    to_os("-g"),
                    to_os(&target_user),
                    to_os("-m"),
                    to_os("0600"),
                    path_arg(&source),
                    path_arg(&dest_file),
                ],
                None,
                false,
                false,
            )?;
        }
        Ok(0)
    }

    fn ensure_drop_rule(&self, program: &str) -> Result<(), String> {
        let check_args = [
            to_os("-C"),
            to_os("INPUT"),
            to_os("-i"),
            to_os("tailscale0"),
            to_os("-p"),
            to_os("tcp"),
            to_os("--dport"),
            to_os(BLOCK_PORT),
            to_os("-j"),
            to_os("DROP"),
        ];
        if self.dry_run {
            self.print_plan(program, &check_args, None);
            let insert_args = [
                to_os("-I"),
                to_os("INPUT"),
                to_os("1"),
                to_os("-i"),
                to_os("tailscale0"),
                to_os("-p"),
                to_os("tcp"),
                to_os("--dport"),
                to_os(BLOCK_PORT),
                to_os("-j"),
                to_os("DROP"),
            ];
            self.print_plan(program, &insert_args, None);
            return Ok(());
        }
        let exists = raw_status(program, &check_args, true, true)
            .map(|code| code == 0)
            .unwrap_or(false);
        if exists {
            return Ok(());
        }
        let insert_args = [
            to_os("-I"),
            to_os("INPUT"),
            to_os("1"),
            to_os("-i"),
            to_os("tailscale0"),
            to_os("-p"),
            to_os("tcp"),
            to_os("--dport"),
            to_os(BLOCK_PORT),
            to_os("-j"),
            to_os("DROP"),
        ];
        self.require_ok(program, &insert_args, None, false, false)
    }

    fn block_tailnet(&mut self) -> Result<i32, String> {
        if self.dry_run {
            println!("[dry-run] iptables -C ... || iptables -I ... (tcp/{BLOCK_PORT} on tailscale0)");
            println!("[dry-run] ip6tables -C ... || ip6tables -I ... (tcp/{BLOCK_PORT} on tailscale0)");
            return Ok(0);
        }
        self.ensure_drop_rule("iptables")?;
        self.ensure_drop_rule("ip6tables")?;
        Ok(0)
    }

    fn check_block(&self) -> Result<i32, String> {
        let check_args = [
            to_os("-C"),
            to_os("INPUT"),
            to_os("-i"),
            to_os("tailscale0"),
            to_os("-p"),
            to_os("tcp"),
            to_os("--dport"),
            to_os(BLOCK_PORT),
            to_os("-j"),
            to_os("DROP"),
        ];
        if self.dry_run {
            self.print_plan("iptables", &check_args, None);
            return Ok(0);
        }
        raw_status("iptables", &check_args, true, true)
    }

    fn realpath(&self, path: &Path) -> Result<String, String> {
        let out = Command::new("realpath")
            .args(["-m", "--"])
            .arg(path)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("realpath failed: {e}"))?;
        if !out.status.success() {
            return Err("realpath failed".to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn verify_backup_inner(&self, dir: &str) -> Result<i32, String> {
        let resolved_mnt = self.realpath(&self.mnt)?;
        let joined = self.mnt.join(dir);
        let resolved_target = self.realpath(&joined)?;
        let prefix = format!("{}/", resolved_mnt.trim_end_matches('/'));
        if !resolved_target.starts_with(&prefix) {
            return Err("dir escapes mount point".to_string());
        }
        if !Path::new(&resolved_target).is_dir() {
            return Err("backup dir missing".to_string());
        }
        if self.dry_run {
            println!(
                "[dry-run] (cd {} && sha256sum -c SHA256SUMS)",
                resolved_target
            );
            return Ok(0);
        }
        self.run_cmd(
            "sha256sum",
            &[to_os("-c"), to_os("SHA256SUMS")],
            Some(Path::new(&resolved_target)),
            false,
            false,
        )
    }

    fn verify_backup(&mut self, cmd_args: &[OsString]) -> Result<i32, String> {
        let dir_os = match cmd_args.first() {
            Some(value) if !value.is_empty() => value,
            _ => return Err("dir required".to_string()),
        };
        let dir = dir_os
            .to_str()
            .filter(|dir| valid_relative_dir(dir))
            .ok_or_else(|| "invalid dir".to_string())?;
        self.ensure_mounted(true)?;
        let inner = self.verify_backup_inner(dir);
        let umount = self.umount_if_mounted();
        let code = inner?;
        umount?;
        Ok(code)
    }
}

fn run_command(
    helper: &mut Helper,
    subcommand: &str,
    args: &[OsString],
    arg0: &str,
) -> Result<i32, String> {
    match subcommand {
        "mount-disk" => {
            helper.ensure_mounted(false)?;
            Ok(0)
        }
        "umount-disk" => {
            helper.umount_if_mounted()?;
            Ok(0)
        }
        "block-tailnet" => helper.block_tailnet(),
        "publish-backup" => helper.publish_backup(args),
        "collect-sudoers" => helper.collect_sudoers(args),
        "restart-stack" => {
            if helper.dry_run {
                helper.print_plan("systemctl", &[to_os("restart"), to_os("dsh-passkey-stack.service")], None);
                Ok(0)
            } else {
                helper.run_cmd(
                    "systemctl",
                    &[to_os("restart"), to_os("dsh-passkey-stack.service")],
                    None,
                    false,
                    false,
                )
            }
        }
        "check-block" => helper.check_block(),
        "ufw-status" => {
            if helper.dry_run {
                helper.print_plan("ufw", &[to_os("status"), to_os("numbered")], None);
                Ok(0)
            } else {
                helper.run_cmd(
                    "ufw",
                    &[to_os("status"), to_os("numbered")],
                    None,
                    false,
                    false,
                )
            }
        }
        "verify-backup" => helper.verify_backup(args),
        _ => Err(format!(
            "usage: {arg0} <mount-disk|umount-disk|block-tailnet|publish-backup DIR NAME|verify-backup DIR>"
        )),
    }
}

fn main() -> ExitCode {
    let mut raw_args: Vec<OsString> = env::args_os().skip(1).collect();
    let arg0 = env::args_os()
        .next()
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_else(|| "root-helper.rs".to_string());
    let mut dry_run = env::var("DSH_ROOT_HELPER_DRY_RUN")
        .map(|v| v == "1" || v == "true")
        .unwrap_or(false);
    let mut index = 0usize;
    while index < raw_args.len() {
        let arg = raw_args[index].to_string_lossy();
        match arg.as_ref() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--dry-run" => {
                dry_run = true;
                index += 1;
            }
            _ => break,
        }
    }
    if index >= raw_args.len() {
        eprintln!("dsh-root-helper: usage: {arg0} <mount-disk|umount-disk|block-tailnet|publish-backup DIR NAME|verify-backup DIR>");
        return ExitCode::from(1);
    }
    let rest = raw_args.split_off(index);
    let subcommand = match rest[0].to_str() {
        Some(value) => value.to_string(),
        None => {
            eprintln!("dsh-root-helper: invalid subcommand");
            return ExitCode::from(1);
        }
    };
    let cmd_args: Vec<OsString> = rest.into_iter().skip(1).collect();
    let default_dev = format!("/dev/disk/by-uuid/{DEFAULT_UUID}");
    let mnt = env_path("DSH_ROOT_HELPER_MNT", DEFAULT_MNT);
    let dev = env_path("DSH_ROOT_HELPER_DEV", &default_dev);
    let bkroot = env::var("DSH_ROOT_HELPER_BKROOT")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_BKROOT.to_string());
    let mut helper = Helper {
        mnt,
        dev,
        bkroot,
        dry_run,
        mounted_by_us: false,
    };
    match run_command(&mut helper, &subcommand, &cmd_args, &arg0) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(message) => {
            eprintln!("dsh-root-helper: {message}");
            ExitCode::from(1)
        }
    }
}
