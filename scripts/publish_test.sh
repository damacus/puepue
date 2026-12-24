#!/usr/bin/env bash
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/scripts" "$tmp/bin"
cp "$(dirname "$0")/publish.sh" "$tmp/scripts/"
cd "$tmp"
git init -q -b main
git config commit.gpgsign false
git config user.name tester
git config user.email tester@example.invalid
git remote add origin https://example.invalid/wrong.git
git commit --allow-empty -qm base
git rev-parse HEAD > .git/base
git switch -qc codex/feat-test
cat > bin/gh <<'EOF'
#!/usr/bin/env bash
set -eu
case "$1 $2" in
  'auth status') exit 0 ;;
  'api repos/damacus/puepue/commits/main') cat .git/base ;;
  'pr list')
    if test -f .git/pr; then
      echo '[{"state":"OPEN","number":42,"headRepositoryOwner":{"login":"damacus"}}]'
    else echo '[]'; fi ;;
  'pr create') echo created >> .git/pr; echo 42 ;;
  'pr view') jq -n --arg sha "$(git rev-parse HEAD)" '{headRefOid:$sha,state:"OPEN",isDraft:false,headRefName:"codex/feat-test",baseRefName:"main"}' ;;
  *) exit 2 ;;
esac
EOF
export REAL_GIT
REAL_GIT=$(command -v git)
cat > bin/git <<'EOF'
#!/usr/bin/env bash
set -eu
case " $* " in
  *" push "*) echo pushed >> .git/pushed ;;
  *) exec "$REAL_GIT" "$@" ;;
esac
EOF
chmod +x bin/*
export PATH="$PWD/bin:$PATH" GIT_ALLOW_PROTOCOL=file
for name in check package smoke; do
  printf '#!/bin/sh\nexit 0\n' > "scripts/$name.sh"
  chmod +x "scripts/$name.sh"
done
echo body > .git/body
echo 'Test licence file' > LICENSE
echo 'root = true' > .editorconfig
git add .editorconfig LICENSE scripts
echo "bin/" >> .git/info/exclude
git commit -qm 'feat: test branch'
reject() {
  if scripts/publish.sh --apply .git/body > .git/out 2>&1; then exit 1; fi
  grep -F "$1" .git/out
}
reject "Unexpected push destination"
git remote set-url origin https://github.com/damacus/puepue.git
scripts/publish.sh > .git/out
test ! -f .git/pushed
scripts/publish.sh --apply .git/body > .git/out
scripts/publish.sh --apply .git/body > .git/out
test "$(wc -l < .git/pushed)" -eq 1
test "$(wc -l < .git/pr)" -eq 1
echo unrelated > swamp.yaml
reject "Commit reviewed changes first"
git add swamp.yaml
git commit -qm unrelated
reject "Expected one reviewed commit"
git rev-parse HEAD^ > .git/base
reject "Unexpected extension path"
