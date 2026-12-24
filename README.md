# @damacus/puepue

Puepue runs local background jobs for Swamp. This repository contains the
extension, Rust runner, tests and optional integration examples.

## Install in a Swamp checkout

For a source install on macOS ARM64 or Linux x86-64, set PUEPUE to the absolute path of this repository. In your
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
  A failed dependency leaves its dependants `blocked`. If a MedTracker
  supervisor disappears, dependants stay queued until a validated launcher
  result arrives or you cancel them.
- Matching active requests share a job across agents. Set `deduplicate` to
  false to request a separate run. A queue-scoped `idempotencyKey` also
  reuses a completed result. Changing the request or source under the same
  key fails. The effective environment and parent job affect reuse. Labels and other
  descriptive owner fields do not. Keys created before environment and
  checkout tracking retain their original matching rules. New reservations
  or replay settings require a new key.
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

By default, queue records live under `.swamp/puepue`. Pending requests retain the working
directory, argument vector and selected environment until the last attempt
starts or the job finishes. Replay is an explicit retention exception. Keep secrets and clinical data out of metadata,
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
with SIGTERM. It also cancels generic descendants. It refuses active MedTracker jobs to protect verification leases.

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

## Shared scheduling

For queues shared by trusted checkouts on the same machine, export
`PUEPUE_HOME` to the same absolute, private directory outside the worktrees
in each shell. Use a local filesystem with file locks. The runner creates
the directory with mode 0700 and rejects a shared directory owned by another
user or accessible by the group or others. All participants can inspect and
cancel generic work. Use the same runner version everywhere. Unsetting the
variable returns to the checkout's own store. Existing records stay in place.

The dispatcher uses each job’s submitting runner and checkout. A missing
checkout fails its job and leaves the rest of the queue running. Supervisors
refresh their ownership file every five seconds. Check
`schedule.heartbeatAgeSeconds` alongside state. A stale timestamp alone never
revokes a lock. An abandoned job stays unknown and holds capacity while
its recorded process group is alive.

```sh
swamp behavior run puepue configure --json \
  --input '{"queue":"builds","concurrency":4,"cpu":8,"memoryMib":4096,"perAgent":2,"ageSeconds":60}'
swamp behavior run puepue submit --json --literal-inputs \
  --input '{"queue":"builds","cwd":"/tmp","argv":["/bin/echo","hello"],"cpu":2,"memoryMib":256,"owner":{"agentId":"worker"}}'
swamp behavior run puepue explain --json --input jobId=YOUR_JOB_ID
```

Reservations account for declared usage within a queue. They do not enforce
OS resource limits. A request larger than the budget waits for a policy
change. Agent quotas use agent ID, then thread ID, then session ID, with a
shared fallback for unidentified callers. Waiting jobs gain one priority
point per `ageSeconds` (default 60, zero disables ageing). The `decision`
in an explanation lists holds and jobs ahead. Its optional `estimatedStartMs`
is an approximate Unix timestamp based on mean runtime and queue capacity.

## Lineage and sessions

Submit children with `owner.parentJobId`. They inherit the parent's ownership
with caller fields taking precedence. Identical requests in distinct trees
stay separate. Inspect descendants with `tree` and request cancellation with
`cancelTree`, both taking `jobId`. Generic cancellation propagates to current
generic descendants. A MedTracker root is valid for `cancelTree`. The
returned IDs identify only generic jobs asked to stop. Direct cancellation
of a MedTracker job remains disabled.

```sh
swamp behavior run puepue transfer --json \
  --input '{"jobId":"YOUR_JOB_ID","owner":{"agentId":"worker-2","sessionId":"session-2"}}'
swamp behavior run puepue session --json --input sessionId=session-2
swamp behavior run puepue session --json --input '{"sessionId":"session-2","ended":true}'
```

Transfer updates a generic job's owner fields while preserving its ancestry.
Agents can send explicit heartbeats via `session`. After 90 seconds without
a refresh, `schedule.sessionState` changes from live to stale. Ended requires
an explicit signal. Session state never triggers automatic cancellation.

## Templates, history and live output

Save trusted commands in the submitting checkout's
`.swamp/puepue-templates.json`, for example
`{"hello":{"cwd":"/tmp","argv":["/bin/echo","hello"]}}`.
Run `swamp behavior run puepue template --input name=hello --json`.
Only set `allowReplay` on templates or submissions if the working directory
and arguments can be retained until pruning. In the original checkout,
`retry` accepts a failed or timed-out generic job ID and `requeue` accepts a
known finished generic job ID. Both create a fresh job using the current
environment and source, recording the old ID in `labels.replayOf`.

```sh
runner=.swamp/puepue-target/release/puepue
"$runner" watch '{"queue":"builds"}'
"$runner" dashboard '{"queue":"builds","once":true}'
swamp behavior run puepue prune --json --input '{"queue":"builds","days":30}'
```

Watch prints changed snapshots as newline-delimited JSON. Independent
readers sample once per second and may miss intermediate transitions.
The dashboard includes a short escaped tail of filtered output. Treat the
terminal as sensitive. Both commands accept list filters and `once`.
Prune previews eligible IDs. Add `"apply":true` to permanently delete those
job directories, including logs and replay arguments. Minimum age is one
day. Active, unknown, locked, referenced and idempotency records and pending
callbacks are protected. Swamp data artifacts are managed separately.

## Verification and releases

Run `scripts/check.sh` with Rust, Clippy, rustfmt and Deno. Follow with
`scripts/package.sh` and `scripts/smoke.sh --offline` to test the installed
binary and behaviour. Run `scripts/smoke.sh` with an authenticated Swamp CLI
for manifest checks, workflow validation and a disposable workflow run.
The MedTracker example is validated without launching a verification job.

For a binary install, verify the matching archive in the download directory
with `shasum -a 256 -c puepue-darwin-aarch64.tar.gz.sha256` (substitute
`linux-x86_64` on Linux). Extract into an empty directory. From the target
Swamp checkout run the extracted `install.sh` by absolute path. It refuses to
overwrite existing files. Use the archive for the native runner. The Swamp
manifest alone does not install it.

If you already pulled the extension from the Swamp registry, extract the
matching runner archive and install just its binary from your Swamp checkout.
Use the GitHub release linked in that registry version's release notes.

```sh
mkdir -p .swamp/puepue-target/release
install -m 755 "$PUEPUE_ARCHIVE_DIR/bin/puepue" .swamp/puepue-target/release/
```

Set `PUEPUE_ARCHIVE_DIR` to the absolute path of the verified, extracted archive.

GitHub Actions builds both platforms and audits dependencies. Authenticated
workflow tests run on pushes to main when both `SWAMP_API_KEY` and
`SWAMP_SIGNIN_TOKEN` are configured. Keep these out of pull request jobs.
Enable Renovate for this repository to receive update PRs. After a successful
main run, preview the required check with `scripts/require-checks.sh`. Only
use `--apply` when authorised to create the GitHub ruleset.

Release automation is off by default. Configure `RELEASE_PLEASE_TOKEN` for
release PRs and tags and set repository variable `PUEPUE_RELEASES=true` to
enable it. Conventional Commits drive the archive version in `version.txt`.
The Swamp date version and internal crate version are independent. Merging
a release PR triggers archive checksums, provenance and GitHub release
uploads. Swamp registry publication is separate.

### Rollout checklist

Use Ruby 3.1 or later, GitHub CLI, Git and jq from the standalone Puepue
checkout. Run `ruby scripts/rollout.rb` to inspect GitHub without writing.
The JSON reports the main commit, check and ruleset status, missing secret
names, release switch, Renovate config and any open onboarding PR. Review
overlapping Renovate proposals before merging. The local configuration
keeps automatic merging off.

1. Run `ruby scripts/rollout_test.rb` with Minitest and
   `scripts/publish_test.sh` to exercise the rollout controls offline.
   Review the diff and commit the extension as a single commit on a
   `codex/` feature branch based directly on current main.
2. Run `scripts/publish.sh` to preview the destination and scope. After
   authorisation, supply `scripts/publish.sh --apply /path/to/reviewed-body.md`.
   Keep the PR body outside the checkout. The script checks origin, history
   and changed paths, then tests, packages and runs the authenticated smoke
   test before pushing the branch and opening a ready PR. It reuses an
   existing matching PR. It never merges. Check both native runners with
   `gh pr checks NUMBER --watch -R damacus/puepue`.
3. After merge and a green main run, preview `ruby scripts/rollout.rb protect`.
   Add `--apply` only to create the reviewed ruleset. A conflicting ruleset
   needs manual review. The policy lives in `.github/main-ruleset.json`.
4. Configure the three repository secrets through GitHub's secret settings
   or interactive `gh secret set NAME -R damacus/puepue`. Never pass values
   in arguments. The status check can confirm presence only.
5. Preview `ruby scripts/rollout.rb enable`. With release approval, add
   `--apply` to enable release automation for future main pushes. This
   requires green checks, active protection and all three secrets.
   When enabled, missing Swamp credentials fail the main build. Set
   `PUEPUE_RELEASES=false` to pause subsequent release runs.
6. The release job checks the tag against the build commit before fetching
   CI artifacts and again before upload. A mismatch stops the workflow and
   may leave a release without archives. After upload, it downloads both
   published packages and checks their
   SHA-256 files and GitHub attestations against the tagged commit, main
   ref and release workflow. Recheck using `ruby scripts/rollout.rb verify v0.2.0`
   with the actual tag. A failed check after upload requires investigation.
   It does not remove the published assets.
