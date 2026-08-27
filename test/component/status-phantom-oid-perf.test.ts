import { strict as assert } from "node:assert";
import fs from "node:fs";
import { after, before, describe, it } from "node:test";
import { ChildCliHarness } from "./childCli.js";

describe("status phantom OID classification", { timeout: 900_000 }, () => {
  let harness: ChildCliHarness | undefined;

  before(() => {
    // Seeded template: git seed + sd init + shared bundle copy (~0.3s SETUP).
    // Then one seedCommit for the two tracked paths this card dirties.
    harness = ChildCliHarness.createSeeded();

    fs.writeFileSync(`${harness.worktreeRoot}/eligible-a.txt`, "a\n", "utf8");
    fs.writeFileSync(`${harness.worktreeRoot}/eligible-b.txt`, "b\n", "utf8");
    harness.seedCommit(["eligible-a.txt", "eligible-b.txt"], "seed");

    fs.writeFileSync(`${harness.worktreeRoot}/eligible-a.txt`, "a changed\n", "utf8");
    fs.writeFileSync(`${harness.worktreeRoot}/eligible-b.txt`, "b changed\n", "utf8");
  });

  after(async () => {
    await harness?.destroy();
    harness = undefined;
  });

  it("classifies ordinary edits without full diff or hash-object git spawns", async () => {
    const result = await harness!.runStatus({
      heapMb: 256,
      args: ["-s", "-z"],
      collectOutput: true,
    });
    assert.equal(result.status, 0, result.stderr || result.stdout);

    const payload = /* SAFETY: asserted as { data: { summary: { opened: number; added: number; changed: number; deleted: number; clean: boolean; }; }; }. */ JSON.parse(result.stdout) as {
      data: {
        summary: {
          opened: number;
          added: number;
          changed: number;
          deleted: number;
          clean: boolean;
        };
      };
    };
    assert.deepEqual(payload.data.summary, {
      ...payload.data.summary,
      opened: 2,
      added: 0,
      changed: 2,
      deleted: 0,
      clean: false,
    });

    const reportLine = result.stderr
      .split(/\r?\n/)
      .find((line) => line.startsWith("perf report: "));
    assert.ok(reportLine, `expected a perf report path, got: ${result.stderr}`);
    const report = /* SAFETY: asserted as { phases: Array<{ name: string; payload?: { argv?: string[] } }>; }. */ JSON.parse(fs.readFileSync(reportLine!.slice("perf report: ".length), "utf8")) as {
      phases: Array<{ name: string; payload?: { argv?: string[] } }>;
    };
    assert.equal(
      report.phases.some((phase) => phase.name === "git:diff"),
      false,
      "eligible ordinary edits must not use the full git:diff oracle",
    );
    // Phantom OID classification hashes worktree bytes in-process (no git:hash-object).
    const hashPhases = report.phases.filter((phase) => phase.name === "git:hash-object");
    assert.equal(hashPhases.length, 0, "expected no git:hash-object phase on the FS path");
  });
});
