import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";
import { testGitBackend } from "../support/testBackend.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  diff?: string;
  readOnly?: boolean;
}

const PYTHON_SOURCE = [
  "class Thing:",
  "    def outer(self):",
  "        return 1",
  "",
  "    def inner(self):",
  "        a = 1",
  "        b = 2",
  "        c = 3",
  "        d = 4",
  "        e = 5",
  "        f = 6",
  "        return OLD",
  "",
].join("\n");

function writeHostFile(r: TestRepo, rel: string, content: string): void {
  const full = path.join(r.cwd, rel);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, content);
}

function fileRecord(records: DiffRecord[], name: string): DiffRecord {
  const found = records.find((d) => d.kind === "file" && d.path === name);
  assert.ok(found, `diff record for ${name} is present`);
  return found!;
}

function diffNoIndexCalls(calls: string[][]): string[][] {
  return calls.filter((args) => args[0] === "diff" && args.includes("--no-index"));
}

describe("sd diff honours .gitattributes materialization under MemoryPal", () => {
  it("keeps attribute-matched paths when rendering opened files", async () => {
    const r = new TestRepo({ autoInit: false });
    try {
      writeHostFile(r, ".gitattributes", "*.py diff=python\n*.lock -diff\n");
      writeHostFile(r, "src/thing.py", PYTHON_SOURCE);
      writeHostFile(r, "deps.lock", "alpha\nbeta\n");
      assert.equal(r.runGit(["add", "."]).status, 0);
      assert.equal(r.runGit(["commit", "-qm", "seed"]).status, 0);

      const init = await r.runSd(["init"]);
      assert.equal(init.status, 0, init.stderr || init.stdout);

      writeHostFile(r, "src/thing.py", PYTHON_SOURCE.replace("return OLD", "return NEW"));
      writeHostFile(r, "deps.lock", "alpha\ngamma\n");
      const assign = await r.runSd(["assign", "-c", "default", "src/thing.py", "deps.lock"]);
      assert.equal(assign.status, 0, assign.stderr || assign.stdout);

      testGitBackend.drainCalls();
      const out = await r.runSd(["diff"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const calls = testGitBackend.drainCalls();
      const payload = /* SAFETY: asserted as { data: DiffRecord[] }. */ JSON.parse(out.stdout) as { data: DiffRecord[] };

      const python = fileRecord(payload.data, "src/thing.py");
      const lock = fileRecord(payload.data, "deps.lock");
      assert.equal(python.kind, "file");
      assert.equal(python.path, "src/thing.py");
      assert.equal(lock.kind, "file");
      assert.equal(lock.path, "deps.lock");

      assert.ok(
        calls.some((args) => args[0] === "check-attr" && args.includes("--stdin")),
        "sd diff probes attributes before choosing blob reads",
      );

      const patchCalls = diffNoIndexCalls(calls);
      assert.equal(patchCalls.length, 1, "one materialized diff invocation renders both paths");
      const dash = patchCalls[0].indexOf("--");
      assert.ok(dash >= 0, "diff --no-index separates options from filespecs");
      const filespecs = patchCalls[0].slice(dash + 1);
      assert.equal(filespecs.length, 2, "diff --no-index receives both materialized sides");
      // One batched render is split per target, so each changed path must come back with its own distinct patch.
      const pythonBody = python.diff ?? "";
      const lockBody = lock.diff ?? "";
      assert.ok(pythonBody.trim().length > 0, `src/thing.py patch body is non-empty: ${JSON.stringify(pythonBody)}`);
      assert.ok(lockBody.trim().length > 0, `deps.lock patch body is non-empty: ${JSON.stringify(lockBody)}`);
      assert.notEqual(
        pythonBody,
        lockBody,
        `src/thing.py and deps.lock patch bodies are distinct: src/thing.py=${JSON.stringify(pythonBody)} deps.lock=${JSON.stringify(lockBody)}`,
      );
    } finally {
      r.destroy();
    }
  });

  it("uses the attribute-aware git render path for revision ranges", async () => {
    const r = new TestRepo({ autoInit: false });
    try {
      writeHostFile(r, ".gitattributes", "*.py diff=python\n*.lock -diff\n");
      writeHostFile(r, "src/thing.py", PYTHON_SOURCE);
      writeHostFile(r, "deps.lock", "alpha\nbeta\n");
      assert.equal(r.runGit(["add", "."]).status, 0);
      assert.equal(r.runGit(["commit", "-qm", "seed"]).status, 0);
      const from = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const init = await r.runSd(["init"]);
      assert.equal(init.status, 0, init.stderr || init.stdout);

      writeHostFile(r, "src/thing.py", PYTHON_SOURCE.replace("return OLD", "return NEW"));
      writeHostFile(r, "deps.lock", "alpha\ngamma\n");
      assert.equal(r.runGit(["add", "."]).status, 0);
      assert.equal(r.runGit(["commit", "-qm", "change"]).status, 0);
      const to = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      testGitBackend.drainCalls();
      const out = await r.runSd(["diff", "-i", from, "-t", to]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const calls = testGitBackend.drainCalls();
      const payload = /* SAFETY: asserted as { data: DiffRecord[] }. */ JSON.parse(out.stdout) as { data: DiffRecord[] };
      const python = fileRecord(payload.data, "src/thing.py");
      const lock = fileRecord(payload.data, "deps.lock");
      assert.equal(python.readOnly, true, "the python range record remains read-only");
      assert.equal(lock.readOnly, true, "the lock range record remains read-only");
      assert.ok(
        diffNoIndexCalls(calls).length > 0,
        "revision-range rendering uses the attribute-aware git path",
      );
    } finally {
      r.destroy();
    }
  });
});
