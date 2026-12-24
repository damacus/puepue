import { isolatedTest } from "./fixture.ts";
import { inspect, manage, submit } from "./client.ts";
const check = (v: unknown) => {
	if (!v) throw Error("expected recovery invariant");
};
isolatedTest(
	"reuse includes PATH and Git content before first commit",
	async () => {
		const cwd = await Deno.makeTempDir(), path = Deno.env.get("PATH")!;
		try {
			check(
				(await new Deno.Command("/usr/bin/git", {
					args: ["init", "-q"],
					cwd,
				}).output()).success,
			);
			await manage("pause", { queue: "default" });
			const fire = () => submit(cwd, ["/bin/true"]);
			const a = await fire();
			Deno.env.set("PATH", path + ":/new");
			const b = await fire();
			await Deno.writeTextFile(cwd + "/new", "change");
			const c = await fire();
			check(new Set([a, b, c].map((j) => j.jobId)).size === 3);
			check(
				a.schedule?.source.fingerprint &&
					b.schedule?.source.fingerprint !==
						c.schedule?.source.fingerprint,
			);
		} finally {
			Deno.env.set("PATH", path);
			await Deno.remove(cwd, { recursive: true });
		}
	},
);
isolatedTest(
	"failed launches retry and late writes cannot contaminate a new attempt",
	async () => {
		const a = await submit("/tmp", ["/not/an/executable"], false, {
			retries: 1,
			backoffSeconds: 0,
		});
		check((await inspect("wait", a.jobId)).schedule?.attempt === 2);
		const b = await submit(
			Deno.cwd(),
			[
				"/bin/sh",
				"-c",
				"if test ! -f tried; then touch tried; (sleep 3; echo earlier) & exit 3; fi; echo latest; sleep 1.4",
			],
			false,
			{ retries: 1, backoffSeconds: 0 },
		);
		check((await inspect("wait", b.jobId)).exitCode === 0);
		check(
			await Deno.readTextFile(
				(await inspect("logs", b.jobId)).logPath!,
			) === "latest\n",
		);
	},
);
isolatedTest("abandoned jobs release capacity without replay", async () => {
	await manage("pause", { queue: "default" });
	const a = await submit("/tmp", ["/bin/echo", "orphan"]);
	const dir = ".swamp/puepue/" + a.jobId;
	const job = JSON.parse(await Deno.readTextFile(dir + "/state"));
	job.state = "running";
	await Deno.writeTextFile(dir + "/state", JSON.stringify(job));
	const b = await submit("/tmp", ["/bin/echo", "next"]);
	await manage("resume", { queue: "default" });
	await new Promise((r) => setTimeout(r, 900));
	check((await inspect("status", b.jobId)).state === "succeeded");
	check((await inspect("status", a.jobId)).state === "unknown");
});
async function pendingLauncher() {
	await manage("pause", { queue: "default" });
	const a = await submit("/tmp", ["/bin/true"]);
	const dir = ".swamp/puepue/" + a.jobId;
	const job = JSON.parse(await Deno.readTextFile(dir + "/state"));
	job.kind = "medtracker";
	job.state = "running";
	job.schedule.queue = "medtracker";
	await Deno.writeTextFile(dir + "/state", JSON.stringify(job));
	return { dir, job };
}
isolatedTest(
	"dependants wait for a missing launcher receipt and follow its outcome",
	async () => {
		for (const state of ["succeeded", "failed"]) {
			const { dir, job } = await pendingLauncher();
			const child = await submit("/tmp", ["/usr/bin/true"], false, {
				dependsOn: [job.jobId],
			});
			await manage("resume", { queue: "default" });
			await new Promise((r) => setTimeout(r, 650));
			const before = await inspect("status", child.jobId);
			await Deno.writeTextFile(
				dir + "/receipt",
				JSON.stringify({
					...job,
					state,
					exitCode: state === "failed" ? 1 : 0,
					recoveredFromLauncher: true,
				}),
			);
			await Deno.rename(dir + "/receipt", dir + "/completion");
			check(before.state === "queued");
			check(
				(await inspect("wait", child.jobId)).state ===
					(state === "failed" ? "blocked" : "succeeded"),
			);
		}
	},
);
isolatedTest(
	"cancelTree skips a MedTracker root and cancels generic descendants",
	async () => {
		const { dir, job } = await pendingLauncher();
		const child = await submit("/tmp", ["/bin/true"], false, {
			owner: { parentJobId: job.jobId },
		});
		const result = await manage("cancelTree", { jobId: job.jobId });
		check(result.ids?.length === 1 && result.ids[0] === child.jobId);
		check((await inspect("wait", child.jobId)).state === "cancelled");
		for await (const e of Deno.readDir(dir)) check(e.name !== "cancel");
	},
);
isolatedTest(
	"existing keys reuse pre-upgrade results but reject different commands",
	async () => {
		const options = { idempotencyKey: "old" };
		const first = await submit("/tmp", ["/bin/true"], false, options);
		await inspect("wait", first.jobId);
		const path = ".swamp/puepue/" + first.jobId + "/completion";
		const job = JSON.parse(await Deno.readTextFile(path));
		for (
			const key of [
				"checkout",
				"cpu",
				"memoryMib",
				"allowReplay",
				"runner",
			]
		) delete job.schedule[key];
		// Captured from the original runner at 900fc75 for this exact submission.
		job.schedule.signature =
			"38f5e7491edf01c519850fa6ae47dffee76d7be5f5d2df30395b51614c74ff5e";
		await Deno.writeTextFile(path, JSON.stringify(job));
		check(
			(await submit("/tmp", ["/bin/true"], false, options)).jobId ===
				first.jobId,
		);
		for (
			const [exe, cpu] of [["/bin/false", 1], ["/bin/true", 2]] as const
		) {
			let rejected = false;
			try {
				await submit("/tmp", [exe], false, { ...options, cpu });
			} catch (e) {
				rejected = String(e).includes("Idempotency key");
			}
			check(rejected);
		}
	},
);
isolatedTest(
	"execution commit is checked even without a submission fingerprint",
	async () => {
		const cwd = await Deno.makeTempDir();
		const git = async (...args: string[]) =>
			check(
				(await new Deno.Command("/usr/bin/git", { cwd, args }).output())
					.success,
			);
		const commit = () =>
			git(
				"-c",
				"user.name=Fixture",
				"-c",
				"user.email=test@example.invalid",
				"-c",
				"commit.gpgsign=false",
				"-c",
				"core.hooksPath=/dev/null",
				"commit",
				"-qm",
				"fixture",
				"--allow-empty",
			);
		try {
			await git("init", "-q");
			await commit();
			await manage("pause", { queue: "default" });
			const a = await submit(cwd, ["/bin/true"]);
			const path = ".swamp/puepue/" + a.jobId + "/state";
			const job = JSON.parse(await Deno.readTextFile(path));
			job.schedule.source.fingerprint = null;
			await Deno.writeTextFile(path, JSON.stringify(job));
			await commit();
			await manage("resume", { queue: "default" });
			const actual = (await inspect("wait", a.jobId)).schedule
				?.executionSource;
			check(
				actual?.commit && actual.commit !== a.schedule?.source.commit,
			);
		} finally {
			await Deno.remove(cwd, { recursive: true });
		}
	},
);
