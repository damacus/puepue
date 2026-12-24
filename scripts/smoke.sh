#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
src=$PWD
unset PUEPUE_HOME
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/pkg" "$tmp/repo/workflows"
(cd .swamp/dist && shasum -a 256 -c ./*.tar.gz.sha256)
tar -xzf .swamp/dist/*.tar.gz -C "$tmp/pkg"
cd "$tmp/repo"
cat > .swamp.yaml <<YAML
swampVersion: 20261220.202409.0
initializedAt: "2026-12-22T00:00:00.000Z"
repoId: $(deno eval 'console.log(crypto.randomUUID())')
tools: []
datastore:
  type: filesystem
  path: .swamp/commits
  format: 3
YAML
"$tmp/pkg/install.sh"
cp "$tmp/pkg/examples/workflow-medtracker-check.yaml" workflows/
bin=.swamp/puepue-target/release/puepue
id=$("$bin" submit '{}' "$PWD" /bin/echo installed | jq -er .jobId)
"$bin" wait "$id" | jq -e '.state=="succeeded" and .exitCode==0'
grep -qx installed ".swamp/puepue/$id/output.log"
if [[ ${1:-} == --offline ]]; then
  deno check --node-modules-dir=none extensions/behaviors/puepue.ts
  exit
fi
swamp extension fmt "$src/manifest.yaml" --extensions-dir "$src" --check --no-telemetry
swamp extension quality "$src/manifest.yaml" --extensions-dir "$src" --json --no-telemetry | jq -e '.status=="passed" and (.gateFailures|length)==0'
swamp workflow validate medtracker-check --no-telemetry
cat > workflows/workflow-puepue-smoke.yaml <<'YAML'
id: c4e3d254-12d9-4a29-8521-69352ed8671a
name: puepue-smoke
description: Execute a disposable command in the installed extension.
tags: {}
jobs:
  - name: verify
    steps:
      - name: submit
        task:
          type: behavior
          behavior: puepue
          methodName: submit
          inputs: {cwd: /tmp, argv: [/bin/echo, smoke]}
YAML
swamp workflow run puepue-smoke --json --no-telemetry | jq -e '.status=="succeeded"'
id=$(swamp data query 'workflowRunId == latestRun("puepue-smoke")' --single --select content --json --no-telemetry | jq -er .jobId)
swamp behavior run puepue wait --input "jobId=$id" --json --no-telemetry | jq -e '.dataArtifacts[0].attributes.exitCode==0'
