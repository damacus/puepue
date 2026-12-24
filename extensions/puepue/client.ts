import { z } from "npm:zod@4";
export const id = z.uuid();
const name = z.string().regex(/^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/);
const tag = z.string().min(1).max(256);
export const owner = z.object({
  threadId: tag.optional(),
  rootThreadId: tag.optional(),
  parentThreadId: tag.optional(),
  sessionId: tag.optional(),
  toolCallId: tag.optional(),
  agentId: tag.optional(),
  agentName: tag.optional(),
  parentAgentId: tag.optional(),
  subagentId: tag.optional(),
  agentPath: tag.optional(),
  role: tag.optional(),
  parentJobId: id.optional(),
  workflowRunId: tag.optional(),
  task: tag.optional(),
});
export const tracking = z.object({
  owner: owner.optional(),
  labels: z.record(name, tag).optional(),
  group: name.optional(),
  idempotencyKey: tag.optional(),
  deduplicate: z.boolean().optional(),
  callback: name.optional(),
});
export const options = tracking.extend({
  cpu: z.int().min(1).max(1000000).optional(),
  memoryMib: z.int().nonnegative().max(1000000000).optional(),
  allowReplay: z.boolean().optional(),
  queue: name.optional(),
  priority: z.int().min(-1000).max(1000).optional(),
  dependsOn: z.array(id).optional(),
  timeoutSeconds: z.int().min(0).max(604800).optional(),
  graceSeconds: z.int().min(0).max(300).optional(),
  retries: z.int().min(0).max(10).optional(),
  backoffSeconds: z.int().min(0).max(3600).optional(),
});
const schedule = z.object({
  cpu: z.number().optional(),
  memoryMib: z.number().optional(),
  allowReplay: z.boolean().optional(),
  checkout: z.string().optional(),
  sessionState: z.string().nullish(),
  heartbeatAgeSeconds: z.number().nullish(),
  owner,
  labels: z.record(z.string(), z.string()),
  queue: z.string(),
  group: z.string(),
  priority: z.number(),
  dependsOn: z.array(id),
  source: z.object({
    repository: z.string(),
    commit: z.string().nullable(),
    fingerprint: z.string().nullable(),
  }),
  executionSource: z.object({
    repository: z.string(),
    commit: z.string().nullable(),
    fingerprint: z.string().nullable(),
  }).optional(),
  submittedMs: z.number(),
  startedMs: z.number().nullable(),
  finishedMs: z.number().nullable(),
  attempt: z.number(),
  readyMs: z.number(),
  runMs: z.number(),
  sequence: z.number(),
  timeoutSeconds: z.number(),
  graceSeconds: z.number().nullable(),
  retries: z.number(),
  backoffSeconds: z.number().nullable(),
  callback: z.string().nullable(),
  idempotencyKey: z.string().nullable(),
  deduplicate: z.boolean().nullable(),
});
export const report = z.object({
  schemaVersion: z.literal(1),
  schedule: schedule.optional(),
  jobId: id,
  kind: z.enum(["command", "medtracker"]),
  state: z.enum([
    "queued",
    "retrying",
    "timedOut",
    "blocked",
    "running",
    "cancelling",
    "cancelled",
    "succeeded",
    "failed",
    "unknown",
  ]),
  exitCode: z.number().int().nullable(),
  failure: z.string().nullable(),
  callbackState: z.enum(["pending", "failed", "succeeded"]).optional(),
  followCommand: z.array(z.string()).optional(),
  logPath: z.string().optional(),
  logAvailable: z.boolean().optional(),
  recoveredFromLauncher: z.boolean().optional(),
  logIncomplete: z.boolean().optional(),
});
async function invoke(args: string[]): Promise<unknown> {
  const env: Record<string, string> = {};
  for (
    const name of ["PATH", "HOME", "USER", "LANG", "TMPDIR", "PUEPUE_HOME"]
  ) {
    const value = Deno.env.get(name);
    if (value) env[name] = value;
  }
  const result = await new Deno.Command(
    ".swamp/puepue-target/release/puepue",
    {
      args,
      clearEnv: true,
      env,
      stdin: "null",
    },
  ).output();
  const decode = (bytes: Uint8Array) => new TextDecoder().decode(bytes).trim();
  if (!result.success) throw Error(decode(result.stderr) || "Runner failed");
  return JSON.parse(decode(result.stdout));
}
const policy = z.object({
  cpu: z.int().positive().optional(),
  memoryMib: z.int().positive().optional(),
  perAgent: z.int().positive().optional(),
  ageSeconds: z.int().nonnegative().optional(),
  queue: name,
  concurrency: z.int().min(1).max(128).optional(),
  minFreeMib: z.int().nonnegative().optional(),
  minMemoryPercent: z.int().min(0).max(100).optional(),
  maxLoad: z.number().positive().optional(),
});
const filters = z.object({
  queue: name.optional(),
  group: name.optional(),
  repository: tag.optional(),
  state: report.shape.state.optional(),
  limit: z.int().min(1).max(1000).optional(),
  ...owner.shape,
});
export const actions = {
  explain: z.object({ jobId: id }),
  tree: z.object({ jobId: id }),
  cancelTree: z.object({ jobId: id }),
  session: z.object({ sessionId: tag, ended: z.boolean().optional() }),
  prune: z.object({
    days: z.int().positive(),
    queue: name.optional(),
    apply: z.boolean().optional(),
  }),
  configure: policy,
  pause: policy.pick({ queue: true }),
  resume: policy.pick({ queue: true }),
  list: filters,
  events: filters,
  metrics: filters,
};
export const summary = z.object({
  ids: z.array(id).optional(),
  applied: z.boolean().optional(),
  sessionState: z.string().optional(),
  decision: z.object({
    state: report.shape.state,
    ahead: z.number(),
    reasons: z.array(z.string()),
    effectivePriority: z.number(),
    estimatedStartMs: z.number().nullable(),
    samples: z.number(),
  }).optional(),
  jobs: z.array(report).optional(),
  metrics: z.record(z.string(), z.number()).optional(),
  policy: z.object({
    cpu: z.number().nullish(),
    memoryMib: z.number().nullish(),
    perAgent: z.number().nullish(),
    ageSeconds: z.number().nullish(),
    queue: name,
    paused: z.boolean(),
    concurrency: z.number().nullable(),
    minFreeMib: z.number().nullable(),
    minMemoryPercent: z.number().nullable(),
    maxLoad: z.number().nullable(),
  }).optional(),
});
export async function manage(action: keyof typeof actions, input: unknown) {
  return summary.parse(
    await invoke([action, JSON.stringify(actions[action].parse(input))]),
  );
}
function identify(settings: z.input<typeof tracking>) {
  const detected = Object.fromEntries(
    Object.entries({
      threadId: "CODEX_THREAD_ID",
      sessionId: "CODEX_SESSION_ID",
      toolCallId: "CODEX_TOOL_CALL_ID",
      agentId: "CODEX_AGENT_ID",
      parentAgentId: "CODEX_PARENT_AGENT_ID",
      subagentId: "CODEX_SUBAGENT_ID",
      parentThreadId: "CODEX_PARENT_THREAD_ID",
      rootThreadId: "CODEX_ROOT_THREAD_ID",
    }).map(([key, variable]) => [key, Deno.env.get(variable)]).filter((
      [, value],
    ) => value),
  );
  const metadata = {
    ...settings,
    owner: owner.parse({ ...detected, ...settings.owner }),
  };
  return metadata;
}
export async function submit(
  cwd: string,
  argv: string[],
  check = false,
  input: z.input<typeof options> = {},
) {
  const settings = (check ? tracking : options).parse(input);

  return report.parse(
    await invoke([
      check ? "check" : "submit",
      JSON.stringify(identify(settings)),
      cwd,
      ...(check ? [] : argv),
    ]),
  );
}
export async function inspect(
  action:
    | "status"
    | "result"
    | "logs"
    | "wait"
    | "cancel"
    | "attach"
    | "retry"
    | "requeue",
  jobId: string,
) {
  const job = report.parse(await invoke([action, id.parse(jobId)]));
  if (
    (action === "logs" || action === "attach") &&
    (job.logAvailable ||
      ["queued", "running", "retrying"].includes(job.state))
  ) {
    job.followCommand = [
      ".swamp/puepue-target/release/puepue",
      "follow",
      jobId,
    ];
  }
  return job;
}
export async function transfer(jobId: string, fields: z.input<typeof owner>) {
  return report.parse(
    await invoke([
      "transfer",
      JSON.stringify({
        jobId: id.parse(jobId),
        owner: owner.parse(fields),
      }),
    ]),
  );
}
export async function template(name: string, input: z.input<typeof options>) {
  return report.parse(
    await invoke([
      "template",
      JSON.stringify({ name, options: identify(options.parse(input)) }),
    ]),
  );
}
