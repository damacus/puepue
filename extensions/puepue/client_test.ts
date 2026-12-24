import { isolatedTest } from "./fixture.ts";
import { inspect, submit } from "./client.ts";
function assert(ok: unknown) {
	if (!ok) throw Error("unexpected job result");
}
isolatedTest("literal argv, private logs and terminal replay", async () => {
	const literal = "$(false) ; $HOME ' \"";
	const job = await submit("/tmp", ["/bin/echo", literal]);
	const done = await inspect("wait", job.jobId);
	assert(done.state === "succeeded" && done.exitCode === 0);
	const logs = await inspect("logs", job.jobId);
	assert(await Deno.readTextFile(logs.logPath!) === literal + "\n");
	assert(!JSON.stringify(done).includes(literal));
	assert((await inspect("result", job.jobId)).state === "succeeded");
});
isolatedTest("exit failure and spawn failure are distinct", async () => {
	for (
		const [argv, code] of [[["/bin/sh", "-c", "exit 7"], 7], [[
			"/bin/sh",
			"-c",
			"exit 127",
		], 127], [[
			"/no/such/program",
		], null]] as const
	) {
		const job = await submit("/tmp", [...argv]);
		const done = await inspect("wait", job.jobId);
		assert(
			done.state === "failed" && done.exitCode === code && done.failure,
		);
	}
});
isolatedTest("cancel only the requested job", async () => {
	const job = await submit("/tmp", ["/bin/sleep", "30"]);
	await inspect("cancel", job.jobId);
	assert((await inspect("wait", job.jobId)).state === "cancelled");
});
isolatedTest("reject traversal and unknown jobs", async () => {
	for (const key of ["../x", crypto.randomUUID()]) {
		try {
			await inspect("status", key);
		} catch {
			continue;
		}
		throw Error("unexpected job");
	}
});
isolatedTest("omit unrelated environment values from the child", async () => {
	Deno.env.set("PUEPUE_TEST_MARKER", "should-not-propagate");
	try {
		const job = await submit("/tmp", [
			"/bin/sh",
			"-c",
			'test -z "$PUEPUE_TEST_MARKER"',
		]);
		assert((await inspect("wait", job.jobId)).exitCode === 0);
	} finally {
		Deno.env.delete("PUEPUE_TEST_MARKER");
	}
});
isolatedTest(
	"unowned active records are unknown and never signalled",
	async () => {
		const jobId = crypto.randomUUID();
		const dir = ".swamp/puepue/" + jobId;
		await Deno.mkdir(dir, { recursive: true, mode: 0o700 });
		await Deno.writeTextFile(
			dir + "/state",
			JSON.stringify({
				schemaVersion: 1,
				jobId,
				kind: "command",
				state: "running",
				exitCode: null,
				failure: null,
			}),
		);
		try {
			assert((await inspect("cancel", jobId)).state === "unknown");
		} finally {
			await Deno.remove(dir + "/state");
			await Deno.remove(dir);
		}
	},
);

isolatedTest(
	"MedTracker uses the launcher and refuses cancellation",
	async () => {
		const cwd = await Deno.makeTempDir();
		const old = Deno.env.get("PATH")!;
		try {
			await Deno.writeTextFile(
				cwd + "/fish",
				`#!/bin/sh
printf '%s\\n' "$PWD" "$@"
/bin/sleep 1
`,
				{ mode: 0o700 },
			);
			Deno.env.set("PATH", cwd);
			const job = await submit(cwd, [], true);
			assert(job.kind === "medtracker" && job.state === "running");
			let refused = false;
			try {
				await inspect("cancel", job.jobId);
			} catch (error) {
				refused = String(error).includes("launcher control");
			}
			assert(refused);
			assert((await inspect("wait", job.jobId)).state === "succeeded");
			const logs = await inspect("logs", job.jobId);
			const lines = (await Deno.readTextFile(logs.logPath!)).trim().split(
				"\n",
			);
			assert(await Deno.realPath(lines[0]) === await Deno.realPath(cwd));
			assert(
				lines.slice(1).join("\n") ===
					"--no-config\n-c\nrtk proxy node ~/.local/lib/medtracker-verification/slots.mjs check",
			);
		} finally {
			Deno.env.set("PATH", old);
			await Deno.remove(cwd + "/fish");
			await Deno.remove(cwd);
		}
	},
);

isolatedTest(
	"filter split credentials before persistence and preserve ordinary lines",
	async () => {
		const job = await submit("/tmp", [
			"/bin/sh",
			"-c",
			`printf 'progress\\nAuthoriz'; sleep 0.1; printf 'ation: Bearer fixture1\\n' >&2; printf 'password=fixture2\\nhttps://user:fixture3@example.org\\n-----BEGIN PRIVATE KEY-----\\nfixture4\\n-----END PRIVATE KEY-----\\nready\\n'`,
		]);
		assert((await inspect("wait", job.jobId)).exitCode === 0);
		const logs = await inspect("logs", job.jobId);
		const text = await Deno.readTextFile(logs.logPath!);
		assert(
			!text.includes("fixture") && text.includes("[REDACTED]") &&
				text.startsWith("progress\n") && text.endsWith("ready\n"),
		);
	},
);
isolatedTest(
	"recover missing or damaged state without rerunning a command",
	async () => {
		const job = await submit("/tmp", ["/bin/sh", "-c", "exit 9"]);
		assert((await inspect("wait", job.jobId)).exitCode === 9);
		const path = ".swamp/puepue/" + job.jobId + "/state";
		await Deno.remove(path);
		assert((await inspect("result", job.jobId)).exitCode === 9);
		assert(JSON.parse(await Deno.readTextFile(path)).state === "failed");
		await Deno.writeTextFile(path, "{");
		assert((await inspect("status", job.jobId)).exitCode === 9);
	},
);

isolatedTest(
	"expire only completed, unlocked new logs and keep results",
	async () => {
		const job = await submit("/tmp", ["/bin/echo", "temporary"]);
		await inspect("wait", job.jobId);
		const dir = ".swamp/puepue/" + job.jobId;
		const expired = new Date(Date.now() - 8 * 86400000);
		await Deno.utime(dir + "/completion", expired, expired);
		using owner = await Deno.open(dir + "/owner", { write: true });
		await owner.lock();
		try {
			assert((await inspect("logs", job.jobId)).logAvailable === true);
		} finally {
			await owner.unlock();
		}
		const result = await inspect("logs", job.jobId);
		assert(
			result.logAvailable === false && !result.logPath &&
				result.exitCode === 0,
		);
		assert((await inspect("result", job.jobId)).state === "succeeded");
	},
);

isolatedTest("legacy logs survive expiry", async () => {
	const jobId = crypto.randomUUID();
	const dir = ".swamp/puepue/" + jobId;
	await Deno.mkdir(dir, { recursive: true, mode: 0o700 });
	try {
		await Deno.writeTextFile(
			dir + "/state",
			JSON.stringify({
				schemaVersion: 1,
				jobId,
				kind: "command",
				state: "succeeded",
				exitCode: 0,
				failure: null,
			}),
		);
		await Deno.writeTextFile(dir + "/output.log", "old");
		await Deno.utime(dir + "/output.log", 0, 0);
		assert((await inspect("logs", jobId)).logAvailable === true);
	} finally {
		await Deno.remove(dir, { recursive: true });
	}
});

isolatedTest("large output drains after the 10 MiB cap", async () => {
	const job = await submit("/tmp", [
		"/bin/sh",
		"-c",
		"/usr/bin/yes 123456789012345678901234567890123456789012345678901234567890123 | /usr/bin/head -n 170000",
	]);
	const done = await inspect("wait", job.jobId);
	assert(done.exitCode === 0 && done.logIncomplete);
	const log = (await inspect("logs", job.jobId)).logPath!;
	const size = (await Deno.stat(log)).size;
	assert(size > 10000000 && size <= 10 * 1024 * 1024);
});

isolatedTest(
	"completion takes precedence over a stale running snapshot",
	async () => {
		const job = await submit("/tmp", ["/bin/echo", "ok"]);
		await inspect("wait", job.jobId);
		const path = ".swamp/puepue/" + job.jobId + "/state";
		await Deno.writeTextFile(
			path,
			JSON.stringify({ ...job, state: "running", exitCode: null }),
		);
		const recovered = await inspect("cancel", job.jobId);
		assert(recovered.state === "succeeded" && recovered.exitCode === 0);
		assert(JSON.parse(await Deno.readTextFile(path)).state === "succeeded");
	},
);
