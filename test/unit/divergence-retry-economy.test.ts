import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { setGitBackend, type GitBackend, type ProcResult, type ProcRunOpts } from "../../src/platform/proc.js";
import { reconcileBranch } from "../../src/git/divergence.js";

const OURS = "1111111111111111111111111111111111111111";
const THEIRS = "2222222222222222222222222222222222222222";
const BASE = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BLOB = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TREE = "dddddddddddddddddddddddddddddddddddddddd";
const MERGED = "cccccccccccccccccccccccccccccccccccccccc";

// A scripted git backend that simulates a compare-and-swap push storm: the
// remote rejects the fast-forward push `rejectPushes` times before accepting
// it. Every ref, tree, and merge query is answered from fixed values so the
// reconcile loop runs deterministically. base, ours, and theirs share one
// identical tree so the reconcile plan is empty and the loop's cost is pure
// git bookkeeping. Each git invocation is recorded so a test can count how many
// times an invariant read (the local tip and its tree) is issued across retries.
function scriptedContentionBackend(rejectPushes: number): { backend: GitBackend; calls: string[][] } {
  const calls: string[][] = [];
  let pushesSeen = 0;
  const ok = (stdout: string): ProcResult => ({ status: 0, stdout: Buffer.from(stdout, "utf8"), stderr: "" });
  const fail = (stderr: string): ProcResult => ({ status: 1, stdout: Buffer.alloc(0), stderr });
  const tree = `100644 blob ${BLOB}\tf\0`;

  const backend: GitBackend = {
    run(args: string[], _opts: ProcRunOpts): ProcResult {
      calls.push([...args]);
      const [a0, a1, a2, a3] = args;
      if (a0 === "fetch") {
        return ok("");
      }
      if (a0 === "rev-parse" && a1 === "--verify" && a2 === "--quiet" && a3 === "FETCH_HEAD^{commit}") {
        return ok(`${THEIRS}\n`);
      }
      if (a0 === "rev-parse" && a1 === "refs/heads/main") {
        return ok(`${OURS}\n`);
      }
      if (a0 === "merge-base" && a1 === "--is-ancestor") {
        return fail("");
      }
      if (a0 === "merge-base") {
        return ok(`${BASE}\n`);
      }
      if (a0 === "ls-tree") {
        return ok(tree);
      }
      if (a0 === "read-tree") {
        return ok("");
      }
      if (a0 === "write-tree") {
        return ok(`${TREE}\n`);
      }
      if (a0 === "commit-tree") {
        return ok(`${MERGED}\n`);
      }
      if (a0 === "push") {
        pushesSeen += 1;
        return pushesSeen <= rejectPushes ? fail("! [rejected] main -> main (fetch first)") : ok("");
      }
      if (a0 === "merge" && a1 === "--ff-only") {
        return ok("");
      }
      return ok("");
    },
    readHead: () => ({ sha: null, ref: null }),
  };
  return { backend, calls };
}

function countCalls(calls: string[][], pred: (args: string[]) => boolean): number {
  return calls.filter(pred).length;
}

describe("reconcileBranch (retry-loop spawn economy)", () => {
  it("reads the local tip and its tree exactly once across a multi-attempt push storm", async () => {
    const rejectPushes = 2;
    const { backend, calls } = scriptedContentionBackend(rejectPushes);
    setGitBackend(backend);
    try {
      const outcome = await reconcileBranch({
        repoRoot: path.join(os.tmpdir(), "sd-reconcile-econ-repo"),
        branch: "main",
        remote: "origin",
        publish: true,
        scratchIndex: path.join(os.tmpdir(), `sd-reconcile-econ-${process.pid}.idx`),
      });

      // The storm ran the full loop rejectPushes + 1 times.
      assert.equal(outcome.attempts, rejectPushes + 1);
      assert.equal(outcome.status, "reconciled");

      // The local tip and its tree never change while the loop spins, so each
      // must be read exactly once no matter how many retries the push storm
      // forced.
      const tipReads = countCalls(calls, (a) => a[0] === "rev-parse" && a[1] === "refs/heads/main");
      const oursTreeReads = countCalls(calls, (a) => a[0] === "ls-tree" && a[a.length - 1] === OURS);
      assert.equal(tipReads, 1, "local tip (rev-parse refs/heads/main) should be read once");
      assert.equal(oursTreeReads, 1, "ours tree (ls-tree of the local tip) should be read once");
    } finally {
      setGitBackend(null);
    }
  });
});
