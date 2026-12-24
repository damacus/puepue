#!/usr/bin/env bash
set -euo pipefail
src=$(cd "$(dirname "$0")" && pwd)
test -f .swamp.yaml || { echo "Run inside a Swamp checkout" >&2; exit 1; }
for path in extensions/behaviors/puepue.ts extensions/puepue/client.ts models/@damacus/puepue/puepue.yaml .swamp/puepue-target/release/puepue; do
  if [[ -e $path || -L $path ]]; then echo "Already exists: $path" >&2; exit 1; fi
done
mkdir -p extensions/behaviors extensions/puepue models/@damacus/puepue .swamp/puepue-target/release
install -m 755 "$src/bin/puepue" .swamp/puepue-target/release/
install -m 644 "$src/extensions/behaviors/puepue.ts" extensions/behaviors/
install -m 644 "$src/extensions/puepue/client.ts" extensions/puepue/
install -m 644 "$src/examples/puepue.yaml" models/@damacus/puepue/
