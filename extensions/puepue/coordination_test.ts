import { isolatedTest } from "./fixture.ts";
import { inspect, manage, submit, template, transfer } from "./client.ts";
function check(v: unknown) {
	if (!v) throw Error("coordination invariant failed");
}
const queue = "shared";
const fire = (name: string, opts = {}) =>
	submit("/tmp", ["/bin/echo", name], false, { queue, ...opts });
const wait = (id: string) => inspect("wait", id);
const bin = ".swamp/puepue-target/release/puepue";
isolatedTest(
	"two checkouts share capacity and preserve source context",
	async () => {
		const here = Deno.cwd();
		Deno.env.set("PUEPUE_HOME", here + "/store");
		await manage("pause", { queue });
		const a = await fire("a");
		await Deno.mkdir("other/.swamp/puepue-target/release", {
			recursive: true,
		});
		await Deno.copyFile(bin, "other/" + bin);
		Deno.chdir("other");
		const b = await fire("b");
		check((await manage("list", { queue })).jobs?.length === 2);
		await manage("resume", { queue });
		const x = await wait(a.jobId), y = await wait(b.jobId);
		check(
			x.schedule?.checkout === here &&
				y.schedule?.checkout === Deno.cwd() && y.state === "succeeded",
		);
		check(x.schedule!.finishedMs! <= y.schedule!.startedMs!);
	},
);
isolatedTest(
	"owners inherit lineage, transfer, signal session end and cancel descendants",
	async () => {
		await manage("pause", { queue });
		const owner = {
			threadId: "parent",
			agentId: "agent",
			sessionId: "test",
		};
		const a = await fire("root", { owner });
		const b = await fire("child", {
			owner: { threadId: "worker", parentJobId: a.jobId },
		});
		check(
			b.schedule?.owner.parentThreadId === "parent" &&
				b.schedule.owner.parentAgentId === "agent",
		);
		check((await manage("tree", { jobId: a.jobId })).jobs?.length === 2);
		await transfer(b.jobId, { agentId: "new", sessionId: "child-session" });
		await manage("session", { sessionId: "child-session", ended: true });
		const j = await inspect("status", b.jobId);
		check(
			j.schedule?.owner.agentId === "new" &&
				j.schedule.sessionState === "ended",
		);
		await inspect("cancel", a.jobId);
		check((await wait(b.jobId)).state === "cancelled");
	},
);
isolatedTest(
	"reservations, ageing, quotas and estimates explain holds",
	async () => {
		const owner = { agentId: "one" };
		await manage("configure", {
			queue,
			concurrency: 3,
			cpu: 2,
			memoryMib: 32,
			perAgent: 1,
			ageSeconds: 1,
		});
		const a = await submit("/tmp", ["/bin/sleep", "2"], false, {
			queue,
			owner,
			cpu: 1,
			memoryMib: 24,
		});
		const b = await fire("quota", { owner });
		const c = await fire("memory", {
			owner: { agentId: "two" },
			memoryMib: 12,
		});
		const d = await fire("cpu", { owner: { agentId: "three" }, cpu: 2 });
		for (
			const [j, hold] of [[b, "agent quota"], [c, "memory reservation"], [
				d,
				"CPU reservation",
			]] as const
		) {
			check(
				(await manage("explain", { jobId: j.jobId })).decision?.reasons
					.includes(hold),
			);
		}
		await wait(a.jobId);
		for (const job of [b, c, d]) {
			check(
				(await wait(job.jobId)).state === "succeeded",
			);
		}
		await manage("pause", { queue });
		const old = await fire("old");
		await new Promise((r) => setTimeout(r, 1100));
		check(
			(await manage("explain", { jobId: old.jobId })).decision!
				.effectivePriority >= 1,
		);
		await manage("resume", { queue });
		await wait(old.jobId);
	},
);
isolatedTest(
	"templates, opt-in replay, independent streams and preview-first pruning",
	async () => {
		await Deno.writeTextFile(
			".swamp/puepue-templates.json",
			JSON.stringify({
				hello: { cwd: "/tmp", argv: ["/bin/echo", "hello"] },
			}),
		);
		const a = await template("hello", { queue, allowReplay: true });
		await wait(a.jobId);
		const b = await inspect("requeue", a.jobId);
		check(b.jobId !== a.jobId && (await wait(b.jobId)).exitCode === 0);
		const failure = await submit("/tmp", ["/usr/bin/false"], false, {
			queue,
			allowReplay: true,
		});
		await wait(failure.jobId);
		const retry = await inspect("retry", failure.jobId);
		await wait(retry.jobId);
		for (const op of ["watch", "watch", "dashboard"]) {
			const result = await new Deno.Command(bin, {
				args: [op, JSON.stringify({ queue, once: true })],
			}).output();
			const output = new TextDecoder().decode(result.stdout);
			check(result.success && output.includes(a.jobId));
			if (op === "watch") {
				check(
					output.trim().split("\n").every((line) =>
						JSON.parse(line).state
					),
				);
			}
		}
		const path = ".swamp/puepue/" + a.jobId + "/completion";
		const rec = JSON.parse(await Deno.readTextFile(path));
		rec.schedule.finishedMs = 1;
		await Deno.writeTextFile(path, JSON.stringify(rec));
		check((await manage("prune", { queue, days: 1 })).ids?.length === 1);
		await Deno.stat(path);
		await manage("prune", { queue, days: 1, apply: true });
		check((await manage("list", { queue })).jobs?.length === 3);
	},
);
isolatedTest("missing checkout cannot stall the next shared job", async () => {
	const here = Deno.cwd();
	Deno.env.set("PUEPUE_HOME", here + "/store");
	await manage("pause", { queue });
	await Deno.mkdir("gone/.swamp/puepue-target/release", { recursive: true });
	await Deno.copyFile(bin, "gone/" + bin);
	Deno.chdir("gone");
	const a = await fire("gone");
	Deno.chdir(here);
	await Deno.remove("gone", { recursive: true });
	const b = await fire("here");
	await manage("resume", { queue });
	check((await wait(a.jobId)).state === "failed");
	check((await wait(b.jobId)).state === "succeeded");
});
isolatedTest(
	"deduplication respects independent cancellation trees",
	async () => {
		await manage("pause", { queue });
		const a = await fire("a"), b = await fire("b");
		const child = (parentJobId: string) =>
			fire("same", { owner: { parentJobId } });
		const x = await child(a.jobId), y = await child(b.jobId);
		check(x.jobId !== y.jobId);
		await inspect("cancel", a.jobId);
		check((await wait(x.jobId)).state === "cancelled");
		await manage("resume", { queue });
		check((await wait(y.jobId)).state === "succeeded");
	},
);
isolatedTest(
	"a live dispatcher can lose its own checkout without failing another checkout",
	async () => {
		const here = Deno.cwd();
		Deno.env.set("PUEPUE_HOME", here + "/store");
		await Deno.mkdir("dispatcher/.swamp/puepue-target/release", {
			recursive: true,
		});
		await Deno.copyFile(bin, "dispatcher/" + bin);
		await manage("pause", { queue });
		const first = await submit("/tmp", ["/bin/sleep", "2"], false, {
			queue,
		});
		const second = await fire("survives");
		Deno.chdir("dispatcher");
		await manage("resume", { queue });
		Deno.chdir(here);
		for (
			let i = 0;
			i < 50 && (await inspect("status", first.jobId)).state === "queued";
			i++
		) {
			await new Promise((r) => setTimeout(r, 40));
		}
		check((await inspect("status", first.jobId)).state === "running");
		await Deno.remove("dispatcher", { recursive: true });
		check((await wait(second.jobId)).state === "succeeded");
	},
);
isolatedTest("shared store stays private to the runner", async () => {
	Deno.env.set("PUEPUE_HOME", Deno.cwd() + "/store");
	const j = await submit("/tmp", ["/bin/sh", "-c", 'test -z "$PUEPUE_HOME"']);
	check((await wait(j.jobId)).exitCode === 0);
});
