#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
case "$(uname -sm)" in
  "Darwin arm64") platform=darwin-aarch64 ;;
  "Linux x86_64") platform=linux-x86_64 ;;
  *) echo "Unsupported host" >&2; exit 1 ;;
esac
out="$PWD/.swamp/dist"
staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
mkdir -p "$out" "$staging/extensions/behaviors" "$staging/extensions/puepue" "$staging/bin"
cp .swamp/puepue-target/release/puepue "$staging/bin/"
cp extensions/behaviors/puepue.ts "$staging/extensions/behaviors/"
cp extensions/puepue/client.ts "$staging/extensions/puepue/"
cp -R LICENSE README.md manifest.yaml examples scripts/install.sh "$staging/"
COPYFILE_DISABLE=1 tar -czf "$out/puepue-$platform.tar.gz" -C "$staging" .
(cd "$out" && shasum -a 256 "puepue-$platform.tar.gz" >"puepue-$platform.tar.gz.sha256")
