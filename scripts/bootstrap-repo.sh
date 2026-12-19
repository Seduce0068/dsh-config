#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="${1:?Usage: bootstrap-repo.sh <local-repo-dir> <owner/repo> <noreply-email>}"
SLUG="${2:?Usage: bootstrap-repo.sh <local-repo-dir> <owner/repo> <noreply-email>}"
NOREPLY_EMAIL="${3:?Usage: bootstrap-repo.sh <local-repo-dir> <owner/repo> <noreply-email>}"
TEMPLATE_DIR="${HYGIENE_TEMPLATE_DIR:-$HOME/.config/git-hygiene/templates}"

if [[ ! "$NOREPLY_EMAIL" =~ ^[0-9]+\+[^@]+@users\.noreply\.github\.com$ ]]; then
  echo "ERROR: NOREPLY_EMAIL must be a GitHub numeric noreply address (<id>+<login>@users.noreply.github.com): $NOREPLY_EMAIL" >&2
  exit 1
fi

cd "$REPO_DIR"

git config --local user.useConfigOnly true
git config --local user.email "$NOREPLY_EMAIL"
git config --local core.hooksPath .githooks

mkdir -p .githooks .github/workflows
cp "$TEMPLATE_DIR/pre-commit" .githooks/pre-commit
cp "$TEMPLATE_DIR/pre-push" .githooks/pre-push
chmod +x .githooks/pre-commit .githooks/pre-push
cp "$TEMPLATE_DIR/security-gates.yml" .github/workflows/security-gates.yml

cat <<'MD' > .github/pull_request_template.md
## 変更内容

## セキュリティ / プライバシー確認
- [ ] author / committer ともに noreply メールであることを確認した
- [ ] 実ホスト名・tailnet・IPv6・ローカル絶対パス・組織 ID が含まれていない
- [ ] 画像を追加/変更した場合、OS ユーザー名・実機スペックを目視でマスク確認した
MD

is_private="$(gh repo view "$SLUG" --json isPrivate -q .isPrivate)"
if [[ "$is_private" == "false" ]]; then
  echo "公開リポジトリのため Ruleset を適用します: $SLUG"
  gh api --method POST "repos/${SLUG}/rulesets" --input "$TEMPLATE_DIR/ruleset-public.json" >/dev/null
else
  echo "[WARN] ${SLUG} は private です。GitHub 無料プランでは private リポの Ruleset が利用できません。"
  echo "       代替策: ローカルフック + 週次 repo-hygiene-audit + public 昇格前チェックを適用してください。"
fi

echo "Bootstrap 完了: $SLUG"
