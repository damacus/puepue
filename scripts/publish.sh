#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export GH_HOST=github.com GH_PROMPT_DISABLED=1
repo=damacus/puepue
branch=$(git branch --show-current)
sha=$(git rev-parse HEAD)
fail() { echo "$*" >&2; exit 1; }
[[ $branch =~ ^codex/[a-z0-9-]+$ ]] || fail "Select a codex feature branch"
[[ $(git remote get-url --push --all origin) == "https://github.com/$repo.git" ]] || fail "Unexpected push destination"
[[ -z $(git status --porcelain) ]] || fail "Commit reviewed changes first"
gh auth status --hostname github.com >/dev/null
base=$(gh api "repos/$repo/commits/main" --jq .sha)
[[ $(git show -s --format=%P "$sha") == "$base" ]] || fail "Expected one reviewed commit directly on current Puepue main"
git diff --check "$base" "$sha"
git diff --stat "$base" "$sha"
git diff --name-only "$base" "$sha" | while IFS= read -r path; do
  case "$path" in
    .github/*|extensions/puepue/*|extensions/behaviors/puepue.ts|scripts/*|examples/puepue.yaml|examples/workflow-medtracker-check.yaml) ;;
    .editorconfig|LICENSE|README.md|manifest.yaml|deno.lock|renovate.json|release-please-config.json|.release-please-manifest.json|version.txt) ;;
    *) fail "Unexpected extension path $path" ;;
  esac
done
existing() {
  local prs
  prs=$(gh pr list -R "$repo" --head "$branch" --state all --json number,state,headRepositoryOwner)
  if [[ $(jq 'length' <<<"$prs") != 0 ]]; then
    jq -e 'length==1 and .[0].state=="OPEN" and .[0].headRepositoryOwner.login=="damacus"' <<<"$prs" >/dev/null || fail "Review existing branch history"
    verify "$(jq -r '.[0].number' <<<"$prs")"
    exit 0
  fi
}
verify() {
  gh pr view "$1" -R "$repo" --json number,url,state,isDraft,baseRefName,headRefName,headRefOid,title |
    jq -e --arg sha "$sha" --arg branch "$branch" 'select(.state=="OPEN" and .isDraft==false and .baseRefName=="main" and .headRefName==$branch and .headRefOid==$sha)'
}
existing
if [[ $# == 0 ]]; then echo "Ready to test and publish $sha"; exit 0; fi
[[ $# == 2 && $1 == --apply && -s $2 ]] || fail "Usage: scripts/publish.sh [--apply REVIEWED_BODY_FILE]"
scripts/check.sh
scripts/package.sh
scripts/smoke.sh
[[ $(git rev-parse HEAD) == "$sha" && $(git branch --show-current) == "$branch" && -z $(git status --porcelain) ]] || fail "Source changed"
[[ $(gh api "repos/$repo/commits/main" --jq .sha) == "$base" ]] || fail "Main changed"
git -c push.followTags=false push -u origin "HEAD:refs/heads/$branch"
existing
url=$(gh pr create -R "$repo" --base main --head "$branch" --title "$(git show -s --format=%s "$sha")" --body-file "$2")
verify "$url"
