# @damacus/puepue

Puepue runs local background jobs for Swamp. This repository contains the
extension, Rust runner, tests and optional integration examples.

## Install in a Swamp checkout

On macOS, set PUEPUE to the absolute path of this repository. In your
existing Swamp checkout, copy the behaviour and runner sources and install
the example model if the name is available. Check for local changes first.

```sh
mkdir -p extensions/behaviors models/@damacus/puepue
cp -n "$PUEPUE/extensions/behaviors/puepue.ts" extensions/behaviors/
cp -Rn "$PUEPUE/extensions/puepue" extensions/
cp -n "$PUEPUE/examples/puepue.yaml" models/@damacus/puepue/
```

Build from the Swamp checkout root. The build and tests also work in the
standalone extension repository with Rust and Deno installed.
Build the Rust runner once and rebuild after
source changes. The TypeScript behaviour validates inputs and saves typed job
snapshots. A temporary worker starts ready jobs from persistent queues.
Each running job has its own supervisor. No service installation is needed.

```sh
env CARGO_BUILD_BUILD_DIR="$PWD/.swamp/puepue-build" \
  cargo build --locked --release -j 1 --manifest-path extensions/puepue/Cargo.toml \
  --target-dir .swamp/puepue-target
deno test -A extensions/puepue/
```

Only submit trusted commands and trusted source directories. Use an absolute
executable and pass each argument separately. Swamp may retain inputs.
Keep credentials and clinical data out of arguments and output. Children
inherit only PATH, HOME, USER, LANG and TMPDIR from the behaviour. They run
as your user and can still access local files. Treat all logs as sensitive.

```sh
swamp behavior run puepue submit --no-telemetry --json --literal-inputs \
  --input '{"cwd":"/tmp","argv":["/bin/echo","hello world"]}' \
  | jq '.dataArtifacts[0].attributes'
```

## Ownership, lookup and attachment

The job resource has a stable `jobId`. Its `schedule.owner` records the
submitter. Codex supplies `CODEX_THREAD_ID`, `CODEX_SESSION_ID` and
`CODEX_TOOL_CALL_ID` when available. The adapter also reads the corresponding
Codex agent, subagent, parent and root IDs if the caller exports them. Pass
missing lineage explicitly. The following example uses illustrative IDs.

```sh
swamp behavior run puepue submit --json --no-telemetry --literal-inputs \
  --input '{"cwd":"/tmp","argv":["/bin/echo","ready"],"queue":"builds","group":"smoke","owner":{"rootThreadId":"root-thread","parentThreadId":"parent-thread","parentAgentId":"coordinator","agentId":"worker-2","subagentId":"unit","agentPath":"/root/unit","role":"tester"},"labels":{"project":"example"}}' \
  | jq '.dataArtifacts[0].attributes | {jobId,state,owner:.schedule.owner}'
swamp behavior run puepue list --input "threadId=$CODEX_THREAD_ID" --json --no-telemetry \
  | jq '.dataArtifacts[0].attributes.jobs[] | {jobId,state,owner:.schedule.owner}'
swamp behavior run puepue attach --input jobId=YOUR_JOB_ID --json --no-telemetry \
  | jq '.dataArtifacts[0].attributes | {jobId,state,logPath,followCommand}'
.swamp/puepue-target/release/puepue follow YOUR_JOB_ID
```

Explicit fields override detected values. You can also set `agentName`,
`parentJobId`, `workflowRunId` and `task`. Ownership is descriptive. Anyone
with access to the checkout can manage its jobs. Attachment reads the same
job without transferring ownership. The native follow command streams
filtered lines until the job finishes. It keeps Swamp's behaviour lock free.

Use `list`, `events` or `metrics` with any combination of owner fields at the
top level, queue, group, state or repository path. Lists show up to 100
records by default. Set `limit` up to 1000. Events are local completion
records sorted by finish time. Metrics aggregate all matches, including
outcome counts, retries, runMs and queueMs. Queue time includes retry delays.
For an optional local callback, supply `callback` with a trusted Swamp workflow
name accepting string inputs `jobId` and `state`. Check `callbackState` on
the job. A failed callback leaves the job outcome unchanged. No external
notification service is configured.

## Queues and retries

```sh
swamp behavior run puepue configure --no-telemetry --json \
  --input '{"queue":"builds","concurrency":2,"minFreeMib":1024,"minMemoryPercent":20,"maxLoad":8}'
swamp behavior run puepue pause --input queue=builds --no-telemetry
swamp behavior run puepue resume --input queue=builds --no-telemetry
swamp behavior run puepue metrics --input queue=builds --json --no-telemetry \
  | jq '.dataArtifacts[0].attributes.metrics'
```

Each named queue runs one job at a time by default. The default queue is
`default`. Groups label related jobs within or across queues. Configure
replaces the queue policy. Omitted thresholds are disabled. The worker
checks disk space at the working directory, macOS memory availability and
one-minute system load. If a required reading is unavailable, the job waits.
Pause holds new starts and leaves running processes alone. The worker exits
when queues drain or only paused work remains. After an interruption,
`resume`, `list` or inspection of a pending job wakes the worker.

- Higher `priority` runs first among ready jobs. Ties use submission order.
  Set `dependsOn` to an array of existing job IDs. All must succeed.
  A failed dependency leaves its dependants `blocked`.
- Matching active requests share a job across agents. Set `deduplicate` to
  false to request a separate run. A queue-scoped `idempotencyKey` also
  reuses a completed result. Changing the request or source under the same
  key fails. Labels and owner metadata do not change request identity.
- Generic jobs have no timeout or retries by default. Set `timeoutSeconds`
  per attempt. Cancellation and timeouts send SIGTERM to the process group,
  then SIGKILL after `graceSeconds` (default 5) if the leader is still running.
  Only enable `retries` for safe-to-repeat commands. Failed or timed-out
  attempts use exponential delays from `backoffSeconds` (default 1), capped
  at one hour. The latest attempt replaces the previous log.
- `schedule.source` records the repository, Git commit and a fingerprint of
  the index and local changes including non-ignored untracked files. If a
  checkout changes while queued, `executionSource` records the latest start.
  This records provenance without freezing the checkout. Outside Git, commit
  and fingerprint are null. MedTracker's launcher validates its own snapshot.

Queue records live under `.swamp/puepue`. Pending requests retain the working
directory, argument vector and selected environment until the last attempt
starts or the job finishes. Keep secrets and clinical data out of metadata,
keys and command arguments. Result history persists after log expiry.

## Optional MedTracker check

Copy examples/workflow-medtracker-check.yaml into the Swamp workflows directory before using this example.

This workflow submits one check from a trusted source root. It requires Fish,
RTK, Node and the existing local verification launcher. The launcher owns
the FIFO queue, slot selection, sccache and source validation. The reserved
`medtracker` queue bypasses generic capacity limits and disables cancellation,
timeouts and retries. The launcher receives the job's thread ID. To include
lineage add `--input 'owner:json={"agentId":"worker","parentAgentId":"root"}'`
to the workflow command. Leave the source stable until completion. A successful workflow means submission worked.
Check the returned job separately. Use the workflow run ID for concurrent runs.

```sh
swamp workflow run medtracker-check --input "source=$HOME/repos/damacus/med-tracker" --no-telemetry
swamp data query 'workflowRunId == latestRun("medtracker-check")' \
  --single --select content --json --no-telemetry
```

Copy the returned jobId into the following command. Replace `wait` with
`status` or `result` for an immediate snapshot, or `logs` for the local
logPath. The `cancel` method asks a generic command's process group to stop
with SIGTERM. It refuses active MedTracker jobs to protect verification leases.

```sh
swamp behavior run puepue wait --input jobId=YOUR_JOB_ID --json --no-telemetry \
  | jq '.dataArtifacts[0].attributes'
```

Wait returns after at most 30 seconds of polling. Repeat with the same ID
if still running. Swamp serialises calls on this behaviour during a wait.
Check for state `succeeded` and exitCode 0. A signal can leave exitCode null.
If state is `unknown`, check the original process or launcher before retrying.
Swamp resources reflect the last observation. Each method refreshes the
snapshot from local files in `.swamp/puepue/<jobId>/`.

## Recovery and logs

On the next read, the runner restores a missing, stale or damaged snapshot
from the job's completion record. If a MedTracker supervisor stopped early,
it checks the launcher history on this Mac for one validated record matching
the ticket, slot, task, commit and source digest. A recovered result sets
`recoveredFromLauncher` and flags the log as potentially incomplete. The
runner never resubmits a command or releases a launcher lease. Without
reliable evidence an abandoned job stays `unknown`.

A separate process filters merged stdout and stderr before writing new
logs. It replaces matching lines with `[REDACTED]`, including common
credential assignments, authorisation headers, URL credentials, recognised
token formats and PEM private keys. Binary and oversized lines are suppressed.
The filter can miss unfamiliar formats and cannot identify clinical data.
It does not sanitise Swamp inputs, process arguments or older logs.

New logs keep up to 10 MiB per job. After the limit the reader continues
draining output. Check `logIncomplete` for truncation or capture errors.
Submitting a job checks for completed logs older than seven days. Requesting
`logs` also checks that job. No background timer runs while idle. The
`logs` response sets `logAvailable` and includes `logPath` only when present.
Cleanup preserves results, active jobs and logs without completion records.

Run the Rust checks from the repository root with the same build directories.

```sh
env CARGO_BUILD_BUILD_DIR="$PWD/.swamp/puepue-build" \
  cargo test --locked --release -j 1 --manifest-path extensions/puepue/Cargo.toml \
  --target-dir .swamp/puepue-target
```
