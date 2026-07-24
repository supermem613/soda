import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { registerDiff } from "../../src/commands/diff.js";
import { ExitSignal, makeCaptureHost } from "../../src/platform/host.js";

describe("diff from-dpk flag guard", () => {
  it("sd diff rejects --from-dpk combined with -c or --stream", async () => {
    const r = new TestRepo({ seed: [["a.txt", "line1\nline2\nline3\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "line1\nCHANGED\nline3\n" });

      const packPath = path.join(r.cwd, "change.dpk");
      const pack = await r.runSd(["pack", "default", "-o", packPath]);
      assert.equal(pack.status, 0, pack.stderr || pack.stdout);

      const runGuard = async (extra: { c?: string; stream?: string }) => {
        const cap = makeCaptureHost({ homeDir: r.home });
        const handler = registerDiff({ workingDir: r.cwd, host: cap.host });
        let signal: ExitSignal | undefined;
        try {
          await handler([], { fromDpk: packPath, ...extra });
        } catch (err) {
          if (err instanceof ExitSignal) {
            signal = err;
          } else {
            throw err;
          }
        }
        return { cap, signal };
      };

      const withCommit = await runGuard({ c: "default" });
      assert.ok(withCommit.signal, "--from-dpk combined with -c should trigger an error exit");
      assert.notEqual(withCommit.signal.code, 0, "--from-dpk combined with -c should exit non-zero");
      assert.match(withCommit.cap.stdout(), /--from-dpk cannot be combined/, "diagnostic names the --from-dpk conflict");

      const withStream = await runGuard({ stream: "default" });
      assert.ok(withStream.signal, "--from-dpk combined with --stream should trigger an error exit");
      assert.notEqual(withStream.signal.code, 0, "--from-dpk combined with --stream should exit non-zero");
      assert.match(withStream.cap.stdout(), /--from-dpk cannot be combined/, "diagnostic names the --from-dpk conflict");
    } finally {
      r.destroy();
    }
  });
});
