import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { structured } from "../../src/domain/StructuredResult.js";
import { makeCaptureHost } from "../../src/platform/host.js";
import { fs } from "../../src/platform/hostFs.js";
import { runCommand } from "../../src/runtime.js";
import { TestRepo } from "./harness.js";

async function duringOrdinaryCommand<T>(repo: TestRepo, action: () => Promise<T>): Promise<T> {
  const capture = makeCaptureHost({ homeDir: repo.home });
  let result: { value: T } | undefined;
  await runCommand("revert", { host: capture.host, workingDir: repo.cwd }, async () => {
    result = { value: await action() };
    return structured("revert", { completed: true });
  });
  if (!result) {
    throw new Error(`ordinary command did not enter its body: ${capture.stdout()} ${capture.stderr()}`);
  }
  return result.value;
}

test("sidequest list returns its result while an ordinary command is active", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    await repo.runSd(["opened"]);
    const result = await duringOrdinaryCommand(repo, () =>
      repo.runCliHarness(["sidequest", "list"], { skipJournalContract: true }));

    assert.match(
      result.stdout,
      /"ok":true,"command":"sidequest"/,
      `sidequest list must return its JSON result during ordinary work: ${result.stderr}`,
    );
  } finally {
    repo.destroy();
  }
});

test("revert restores a sidequest file while an ordinary command is active in its origin", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    const started = await repo.runSd(["sidequest", "start", "sibling", "-r", repo.home, "-s", "off"]);
    assert.equal(started.status, 0, started.stdout || started.stderr);
    const data: { data: Array<{ path: string }> } = JSON.parse(started.stdout);
    const sibling = data.data[0].path;
    const file = path.join(sibling, "a.txt");
    const base = fs.readFileSync(file, "utf8");
    fs.writeFileSync(file, "pending sibling edit\n");

    const result = await duringOrdinaryCommand(repo, () =>
      repo.runCliHarness(["revert", "."], { cwd: sibling, skipJournalContract: true }));

    assert.equal(
      fs.readFileSync(file, "utf8"),
      base,
      `revert must restore the independent worktree during ordinary origin work: ${result.stdout} ${result.stderr}`,
    );
  } finally {
    repo.destroy();
  }
});
