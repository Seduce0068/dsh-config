#!/usr/bin/env bash
# root-helper: ゲート運用に必要な固定操作だけを提供する。
# sudoers では本スクリプト1本のみ許可する想定（引数は検証する）。
set -euo pipefail
UUID="<disk-uuid>"   # <diskpart> ext4 (<label>)
MNT="/mnt/timeshift"
DEV="/dev/disk/by-uuid/$UUID"
BKROOT="dsh-passkey-backup"
KEEP=10

die() { echo "dsh-root-helper: $*" >&2; exit 1; }

MOUNTED_BY_US=0
ensure_mounted_rw() {
	[ -e "$DEV" ] || die "device not present"
	mkdir -p "$MNT"
	if ! mountpoint -q "$MNT"; then
		mount "$DEV" "$MNT"; MOUNTED_BY_US=1
	fi
}
ensure_mounted_ro() {
	[ -e "$DEV" ] || die "device not present"
	mkdir -p "$MNT"
	if ! mountpoint -q "$MNT"; then
		mount -o ro,nosuid,nodev,noexec "$DEV" "$MNT"; MOUNTED_BY_US=1
	fi
}
umount_if_mounted() { [ "$MOUNTED_BY_US" = 1 ] && mountpoint -q "$MNT" && umount "$MNT" || true; }

case "${1:-}" in
mount-disk) ensure_mounted_rw ;;
umount-disk) umount_if_mounted ;;
block-tailnet)
	iptables -C INPUT -i tailscale0 -p tcp --dport 49374 -j DROP 2>/dev/null || \
		iptables -I INPUT 1 -i tailscale0 -p tcp --dport 49374 -j DROP
	ip6tables -C INPUT -i tailscale0 -p tcp --dport 49374 -j DROP 2>/dev/null || \
		ip6tables -I INPUT 1 -i tailscale0 -p tcp --dport 49374 -j DROP
	;;
publish-backup)
	# 使い方: publish-backup <stage-dir> <name>
	src="${2:?stage-dir required}"
	name="${3:?name required}"
	[[ "$name" =~ ^[A-Za-z0-9._-]+$ ]] && [[ "$name" != "." ]] && [[ "$name" != ".." ]] || die "invalid name"
	[ ! -L "$src" ] || die "symlink stage dir not allowed"
	[ -d "$src" ] || die "stage dir missing"
	ensure_mounted_rw
	trap umount_if_mounted EXIT
	dest="$MNT/$BKROOT/$name"
	mkdir -p "$dest"
	cp -a "$src"/. "$dest"/
	sync
	( cd "$dest" && sha256sum -c SHA256SUMS >/dev/null ) || die "hash mismatch"
	# 世代管理（auto-* のみ）
	find "$MNT/$BKROOT" -mindepth 1 -maxdepth 1 -name 'auto-*' -printf '%T@\t%p\0' 2>/dev/null \
		| sort -znr | cut -zf2- | tail -zn +"$((KEEP+1))" | xargs -0 -r rm -rf --
	;;
collect-sudoers)
	# 使い方: collect-sudoers <dest-dir>   sudoers方針を復旧用に退避
	dest="${2:?dest required}"
	TARGET_USER="${SUDO_USER:-$(id -un)}"
	[ ! -L "$dest" ] || die "symlink dest not allowed"
	[ -d "$dest" ] || die "dest dir missing"
	[ ! -L "$dest/sudoers.d" ] || die "symlink sudoers.d not allowed"
	mkdir -p "$dest/sudoers.d"
	chown -h "$TARGET_USER:$TARGET_USER" "$dest/sudoers.d"
	for f in 50-dsh-root-helper 51-system-update 99-nopasswd 99-nopasswd.disabled; do
		[ -f "/etc/sudoers.d/$f" ] || continue
		install -o "$TARGET_USER" -g "$TARGET_USER" -m 0600 "/etc/sudoers.d/$f" "$dest/sudoers.d/$f"
	done
	;;
restart-stack)
	systemctl restart dsh-passkey-stack.service
	;;
check-block)
	iptables -C INPUT -i tailscale0 -p tcp --dport 49374 -j DROP 2>/dev/null
	;;
ufw-status)
	ufw status numbered
	;;
verify-backup)
	dir="${2:?dir required}"
	[[ "$dir" =~ ^[A-Za-z0-9._/-]+$ ]] || die "invalid dir"
	[[ "$dir" != /* ]] || die "absolute dir not allowed"
	[[ "$dir" != "." ]] && [[ "$dir" != ".." ]] || die "invalid dir"
	case "/$dir/" in
		*/../*|*/./*) die "path traversal not allowed" ;;
	esac
	ensure_mounted_ro
	trap umount_if_mounted EXIT
	resolved_mnt="$(realpath -m -- "$MNT")"
	resolved_target="$(realpath -m -- "$MNT/$dir")"
	case "$resolved_target" in
		"$resolved_mnt"/*) ;;
		*) die "dir escapes mount point" ;;
	esac
	[ -d "$resolved_target" ] || die "backup dir missing"
	( cd -- "$resolved_target" && sha256sum -c SHA256SUMS )
	;;
*) die "usage: $0 <mount-disk|umount-disk|block-tailnet|publish-backup DIR NAME|verify-backup DIR>" ;;
esac
