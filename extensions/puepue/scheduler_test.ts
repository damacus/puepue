import { isolatedTest } from "./fixture.ts";
import { inspect, manage, submit } from "./client.ts";
function assert(v: unknown) {
	if (!v) throw Error("unexpected scheduler result");
}
const queue = "test-" + crypto.randomUUID();
const owner = {
	threadId: crypto.randomUUID(),
	agentId: "build",
	parentAgentId: "root",
	subagentId: "unit",
	rootThreadId: crypto.randomUUID(),
};
const fire = (argv: string[], opts = {}) =>
	submit("/tmp", argv, false, { queue, owner, ...opts });
const wait = (id: string) => inspect("wait", id);
isolatedTest(
	"persistent pause, ownership, dedupe, priority, dependencies and attachment",
	async () => {
		await manage("pause", { queue });
		try {
			const a = await fire(["/bin/sleep", "0.3"], {
				idempotencyKey: "first",
			});
			const b = await fire(["/bin/echo", "high"], { priority: 5 });
			assert(a.state === "queued");
			assert(
				(await fire(["/bin/sleep", "0.3"], { idempotencyKey: "first" }))
					.jobId === a.jobId,
			);
			assert(
				(await fire(["/bin/echo", "high"], { priority: 5 })).jobId ===
					b.jobId,
			);
			const c = await fire(["/bin/echo", "after"], {
				dependsOn: [a.jobId],
				priority: 10,
			});
			const list = await manage("list", {
				threadId: owner.threadId,
				queue,
			});
			assert(list.jobs?.length === 3);
			assert(
				(await inspect("attach", a.jobId)).schedule?.owner
					?.subagentId ===
					"unit",
			);
			await manage("resume", { queue });
			const result = await wait(c.jobId);
			const first = await wait(a.jobId);
			const high = await wait(b.jobId);
			assert(
				result.state === "succeeded" &&
					high.schedule!.finishedMs! <= first.schedule!.startedMs! &&
					first.schedule!.finishedMs! <= result.schedule!.startedMs!,
			);
			assert((await manage("events", { queue })).jobs?.length === 3);
			assert(
				(await manage("metrics", { queue })).metrics?.succeeded === 3,
			);
		} finally {
			await manage("resume", { queue });
		}
	},
);
isolatedTest(
	"retry after backoff without polling, block failed dependencies and enforce timeout",
	async () => {
		const job = await fire(["/bin/sh", "-c", "exit 13"], {
			retries: 1,
			backoffSeconds: 1,
		});
		await new Promise((r) => setTimeout(r, 1900));
		const done = await inspect("result", job.jobId);
		assert(done.state === "failed" && done.schedule?.attempt === 2);
		const b = await fire(["/usr/bin/true"], { dependsOn: [job.jobId] });
		assert((await wait(b.jobId)).state === "blocked");
		const timed = await fire([
			"/bin/sh",
			"-c",
			"trap '' TERM; exec /bin/sleep 10",
		], { timeoutSeconds: 1, graceSeconds: 0 });
		assert((await wait(timed.jobId)).state === "timedOut");
	},
);
isolatedTest("resource gate, queued cancel and concurrency", async () => {
	await manage("configure", { queue, minFreeMib: 999999999 });
	const a = await fire(["/bin/sleep", "1"]);
	assert(a.state === "queued");
	assert((await inspect("cancel", a.jobId)).state === "cancelled");
	await manage("configure", { queue, concurrency: 2 });
	const [b, c] = await Promise.all([
		fire(["/bin/sleep", "1"]),
		fire(["/bin/sleep", "1.1"]),
	]);
	const [x, y] = await Promise.all([wait(b.jobId), wait(c.jobId)]);
	assert(
		Math.max(x.schedule!.startedMs!, y.schedule!.startedMs!) <
			Math.min(x.schedule!.finishedMs!, y.schedule!.finishedMs!),
	);
});

isolatedTest(
	"filtered stream and opt-in local callback preserve ownership",
	async () => {
		const cwd = await Deno.makeTempDir();
		const old = Deno.env.get("PATH")!;
		try {
			await Deno.writeTextFile(
				cwd + "/swamp",
				`#!/bin/sh
printf '%s\\n' "$@" > "${cwd}/callback"
`,
				{ mode: 0o700 },
			);
			Deno.env.set("PATH", cwd);
			const job = await fire([
				"/bin/sh",
				"-c",
				"echo started; echo password=fixture; /bin/sleep 0.5; echo finished",
			], { callback: "test-handler" });
			const follow = new Deno.Command(
				".swamp/puepue-target/release/puepue",
				{
					args: ["follow", job.jobId],
					stdout: "piped",
				},
			).spawn();
			const log = await new Response(follow.stdout).text();
			assert(
				(await follow.status).success &&
					log === "started\n[REDACTED]\nfinished\n",
			);
			let result = await wait(job.jobId);
			for (
				let i = 0;
				i < 30 && result.callbackState !== "succeeded";
				i++
			) {
				await new Promise((r) => setTimeout(r, 100));
				result = await inspect("attach", job.jobId);
			}
			assert(
				result.callbackState === "succeeded" &&
					result.schedule?.owner.threadId === owner.threadId,
			);
			const args = await Deno.readTextFile(cwd + "/callback");
			assert(
				args.includes("jobId=" + job.jobId) &&
					args.includes("state=succeeded") &&
					args.includes("test-handler"),
			);
		} finally {
			Deno.env.set("PATH", old);
			await Deno.remove(cwd, { recursive: true });
		}
	},
);
isolatedTest(
	"concurrent duplicate requests keep original owner and reject conflicting keys",
	async () => {
		const key = crypto.randomUUID();
		const jobs = await Promise.all(
			[0, 1, 2].map((i) =>
				fire(["/bin/sleep", "0.3"], {
					owner: { ...owner, agentId: "agent" + i },
					idempotencyKey: key,
				})
			),
		);
		assert(new Set(jobs.map((j) => j.jobId)).size === 1);
		const done = await wait(jobs[0].jobId);
		assert(
			(await fire(["/bin/sleep", "0.3"], { idempotencyKey: key }))
				.schedule
				?.owner.agentId === done.schedule?.owner.agentId,
		);
		let rejected = false;
		try {
			await fire(["/usr/bin/false"], { idempotencyKey: key });
		} catch {
			rejected = true;
		}
		assert(rejected);
	},
);

isolatedTest(
	"submissions track git content changes between enqueue and execution",
	async () => {
		const cwd = await Deno.makeTempDir();
		const git = async (...args: string[]) =>
			assert(
				(await new Deno.Command("/usr/bin/git", { cwd, args }).output())
					.success,
			);
		try {
			await git("init", "-q");
			await git(
				"-c",
				"user.name=Puepue fixture",
				"-c",
				"user.email=puepue@example.invalid",
				"-c",
				"commit.gpgsign=false",
				"-c",
				"core.hooksPath=/dev/null",
				"commit",
				"-q",
				"--allow-empty",
				"-m",
				"fixture",
			);
			await manage("pause", { queue });
			const job = await submit(cwd, ["/usr/bin/true"], false, { queue });
			assert(
				job.schedule?.source.commit && job.schedule.source.fingerprint,
			);
			await Deno.writeTextFile(cwd + "/changed", "new file");
			await manage("resume", { queue });
			const result = await wait(job.jobId);
			assert(
				result.schedule?.executionSource?.fingerprint &&
					result.schedule.executionSource.fingerprint !==
						job.schedule?.source.fingerprint,
			);
		} finally {
			await manage("resume", { queue });
			await Deno.remove(cwd, { recursive: true });
		}
	},
);
isolatedTest(
	"equal priority is FIFO, paused requests survive worker exit, and attachment is read-only",
	async () => {
		await manage("configure", { queue, concurrency: 1 });
		await manage("pause", { queue });
		try {
			const first = await fire(["/bin/sleep", "0.25"], {
				group: "batch",
				labels: { project: "example" },
			});
			const second = await fire(["/usr/bin/true"], { group: "batch" });
			const handle = await inspect("attach", second.jobId);
			assert(
				handle.followCommand?.[2] === second.jobId &&
					handle.schedule?.owner.agentId === owner.agentId,
			);
			const items = await manage("list", {
				queue,
				group: "batch",
				parentAgentId: "root",
				state: "queued",
			});
			assert(items.jobs?.length === 2);
			await manage("resume", { queue });
			const done = await wait(second.jobId);
			const previous = await wait(first.jobId);
			assert(
				previous.schedule?.labels.project === "example" &&
					done.schedule!.startedMs! >= previous.schedule!.finishedMs!,
			);
		} finally {
			await manage("resume", { queue });
		}
	},
);

isolatedTest(
	"interrupted submission cannot stall unrelated queues",
	async () => {
		const broken = ".swamp/puepue/" + crypto.randomUUID();
		await Deno.mkdir(broken, { recursive: true });
		await Deno.writeTextFile(broken + "/request", "{}");
		await manage("pause", { queue });
		const valid = await fire(["/usr/bin/true"]);
		assert((await manage("list", { queue })).jobs?.length === 1);
		await manage("resume", { queue });
		assert((await wait(valid.jobId)).state === "succeeded");
		assert(await Deno.readTextFile(broken + "/request") === "{}");
	},
);
