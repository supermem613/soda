import { strict as assert } from "node:assert";
import { it } from "node:test";
import { TestRepo } from "./harness.js";
import { captureOwnershipIndex } from "../../src/git/ownershipIndex.js";

it("submits quoted and control-byte filenames through the batched hash and scratch-index protocols", async () => {
  const names = [
    "line\nname.txt",
    "carriage\rname.txt",
    "tab\tname.txt",
    "control\u0001name.txt",
    'quote" café.txt',
  ];
  const repo = new TestRepo({ seed: names.map((name): [string, string, string] => [name, "before\n", "seed"]) });
  try {
    const cl = await repo.newCl("literal-path");
    const opened = await repo.open("edit", names, { cl, content: "after\n" });
    assert.equal(opened.status, 0, opened.stderr || opened.stdout);
    const submitted = await repo.runSd(["submit", "-c", cl]);
    assert.deepEqual([
      submitted.status,
      ...names.map((name) => [
        repo.runGit(["show", `HEAD:${name}`]).stdout,
        captureOwnershipIndex(repo.cwd, [name])[name],
      ]),
    ], [
      0,
      ...names.map((name) => [
        "after\n",
        [{ mode: "100644", oid: repo.runGit(["hash-object", name]).stdout.trim(), stage: 0 }],
      ]),
    ], submitted.stderr || submitted.stdout);
  } finally {
    repo.destroy();
  }
});
