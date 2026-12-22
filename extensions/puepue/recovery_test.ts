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
