// Exercise the release binary without sharing queues or job history with the checkout.
export function isolatedTest(name: string, run: () => Promise<void>) {
	Deno.test(name, async () => {
		const original = Deno.cwd();
		const root = await Deno.makeTempDir({ prefix: "puepue-test-" });
		const bin = ".swamp/puepue-target/release";
		try {
			await Deno.mkdir(root + "/" + bin, { recursive: true });
			await Deno.copyFile(bin + "/puepue", root + "/" + bin + "/puepue");
			Deno.chdir(root);
			await run();
		} finally {
			Deno.chdir(original);
			await Deno.remove(root, { recursive: true });
		}
	});
}
