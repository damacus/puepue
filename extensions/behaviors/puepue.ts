import { z } from "npm:zod@4";
import {
  actions,
  id,
  inspect,
  manage,
  options,
  owner,
  report,
  submit,
  summary,
  template,
  tracking,
  transfer,
} from "../puepue/client.ts";
type Job = z.infer<typeof report>;
type Context = {
  writeResource: (
    spec: string,
    name: string,
    data: Job | z.infer<typeof summary>,
  ) => Promise<{ name: string }>;
};
async function save(ctx: Context, job: Job) {
  return {
    dataHandles: [await ctx.writeResource("job", "job-" + job.jobId, job)],
  };
}
function operation(action: Parameters<typeof inspect>[0], description: string) {
  return {
    description,
    arguments: z.object({ jobId: id }),
    execute: async ({ jobId }: { jobId: string }, ctx: Context) =>
      save(ctx, await inspect(action, jobId)),
  };
}
function admin(action: keyof typeof actions, description: string) {
  return {
    description,
    arguments: actions[action],
    execute: async (input: unknown, ctx: Context) => ({
      dataHandles: [
        await ctx.writeResource(
          "summary",
          action,
          await manage(action, input),
        ),
      ],
    }),
  };
}
const cwd = z.string().startsWith("/").refine((v) => !v.includes("\0"));
const args = options.extend({
  cwd,
  argv: z.array(z.string().refine((v) => !v.includes("\0"))).min(1).refine(
    (a) => a[0]?.startsWith("/"),
  ),
});
/** Schedule and inspect local jobs, with optional sharing across trusted Swamp checkouts. */
export const behavior = {
  type: "@damacus/puepue",
  version: "2026.12.22.1",
  globalArguments: z.object({}),
  resources: {
    summary: {
      description: "Queue policy, filtered jobs or aggregate metrics",
      schema: summary,
      lifetime: "infinite" as const,
      garbageCollection: 12,
    },
    job: {
      description: "Local worker job snapshot",
      schema: report,
      lifetime: "infinite" as const,
      garbageCollection: 12,
    },
  },
  methods: {
    explain: admin(
      "explain",
      "Explain queue placement and estimated start",
    ),
    tree: admin("tree", "List this job and descendants"),
    cancelTree: admin("cancelTree", "Cancel generic jobs in this tree"),
    session: admin("session", "Refresh or end a session heartbeat"),
    prune: admin("prune", "Preview or remove expired job records"),
    retry: operation("retry", "Retry a failed replayable job"),
    requeue: operation(
      "requeue",
      "Submit a completed replayable job again",
    ),
    transfer: {
      description: "Update job ownership without changing ancestry",
      arguments: z.object({ jobId: id, owner }),
      execute: async (
        input: { jobId: string; owner: z.infer<typeof owner> },
        ctx: Context,
      ) => save(ctx, await transfer(input.jobId, input.owner)),
    },
    template: {
      description: "Submit a trusted local template",
      arguments: options.extend({ name: z.string().min(1) }),
      execute: async (
        input: z.infer<typeof options> & { name: string },
        ctx: Context,
      ) => save(ctx, await template(input.name, input)),
    },

    configure: admin(
      "configure",
      "Set concurrency and resource thresholds",
    ),
    pause: admin("pause", "Pause new starts in a named queue"),
    resume: admin("resume", "Resume new starts"),
    list: admin(
      "list",
      "Find work by queue, group, source, owner or state",
    ),
    events: admin("events", "Read local completion notifications"),
    metrics: admin(
      "metrics",
      "Aggregate queue times, retries and outcomes",
    ),
    attach: operation(
      "attach",
      "Return an existing job without transferring ownership",
    ),

    submit: {
      description: "Submit a trusted local command",
      arguments: args,
      execute: async (input: z.infer<typeof args>, ctx: Context) =>
        save(ctx, await submit(input.cwd, input.argv, false, input)),
    },
    check: {
      description: "Submit MedTracker verification through the shared launcher",
      arguments: tracking.extend({ cwd }),
      execute: async (
        { cwd, ...metadata }:
          & { cwd: string }
          & z.input<typeof tracking>,
        ctx: Context,
      ) =>
        save(
          ctx,
          await submit(cwd, [], true, metadata),
        ),
    },
    status: operation("status", "Refresh task state"),
    wait: operation("wait", "Wait up to 30 seconds for completion"),
    cancel: operation(
      "cancel",
      "Request SIGTERM for a local command",
    ),
    result: operation("result", "Read the current outcome without waiting"),
    logs: operation("logs", "Locate the private output log"),
  },
};
