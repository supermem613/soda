import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { RealSdRepo } from "../../support/realSdRepo.js";

interface LineHistoryPayload {
  data?: {
    file?: {
      path?: string;
      startCl?: string;
      range?: { start?: number; end?: number };
      revisions?: Array<{
        cl?: string;
        parents?: string[];
        date?: string;
        description?: string;
        diff?: string;
      }>;
    };
  };
  error?: string;
}

async function filelogLines(r: RealSdRepo, args: string[]): Promise<{
  status: number;
  payload: LineHistoryPayload;
}> {
  const out = await r.runSd(["filelog", "-l", ...args]);
  return {
    status: out.status,
    payload: /* SAFETY: asserted as a standard Soda success or error envelope. */ JSON.parse(out.stdout) as LineHistoryPayload,
  };
}

function commitTrackedFile(r: RealSdRepo, rel: string, content: string, message: string): void {
  r.writeFile(rel, content);
  r.git(["commit", "-qam", message]);
}

describe("sd filelog line history", () => {
  it("tracks an evolving range and applies the revision limit", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "zero\none\ntwo\nthree\nfour\n", "initial");
      commitTrackedFile(r, "a.txt", "zero\ninserted\none\ntwo changed\nthree\nfour\n", "edit range");
      commitTrackedFile(r, "a.txt", "zero\ninserted\none\ntwo changed again\nthree\nfour\n", "edit evolved range");
      await r.adopt();

      const result = await filelogLines(r, ["3,4", "-m", "2", "a.txt"]);
      const file = result.payload.data?.file;
      const revisions = file?.revisions ?? [];

      assert.deepEqual(
        {
          status: result.status,
          path: file?.path,
          startClIsFullSha: /^[0-9a-f]{40}$/.test(file?.startCl ?? ""),
          range: file?.range,
          descriptions: revisions.map((revision) => revision.description),
          parentsAreFullShas: revisions.every((revision) =>
            (revision.parents ?? []).every((parent) => /^[0-9a-f]{40}$/.test(parent))),
          firstDiffTracksEdit: revisions[0]?.diff?.includes("-two changed\n+two changed again") ?? false,
          secondDiffTracksMovedRange: revisions[1]?.diff?.includes("@@ -2,2 +3,2 @@") ?? false,
          usesLf: revisions.every((revision) => !(revision.diff ?? "").includes("\r")),
        },
        {
          status: 0,
          path: "a.txt",
          startClIsFullSha: true,
          range: { start: 3, end: 4 },
          descriptions: ["edit evolved range", "edit range"],
          parentsAreFullShas: true,
          firstDiffTracksEdit: true,
          secondDiffTracksMovedRange: true,
          usesLf: true,
        },
      );

      const outOfBounds = await filelogLines(r, ["99,100", "a.txt"]);
      assert.equal(outOfBounds.status, 1);
      assert.match(outOfBounds.payload.error ?? "", /cannot trace line history for a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("preserves Git merge order and traces a detected whole-file rename", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("old.txt", "one\ntwo\nthree\nfour\n", "initial old");
      r.git(["mv", "old.txt", "new.txt"]);
      r.git(["commit", "-qm", "rename file"]);
      r.git(["checkout", "-qb", "feature"]);
      commitTrackedFile(r, "new.txt", "one\ntwo feature\nthree\nfour\n", "feature edit");
      r.git(["checkout", "-q", "-"]);
      commitTrackedFile(r, "new.txt", "one\ntwo\nthree\nfour main\n", "main edit");
      r.git(["merge", "--no-ff", "feature", "-m", "merge feature"]);
      await r.adopt();

      const result = await filelogLines(r, ["2,4", "new.txt"]);
      const revisions = result.payload.data?.file?.revisions ?? [];

      assert.deepEqual(
        {
          status: result.status,
          descriptions: revisions.map((revision) => revision.description),
          mergeParents: revisions[0]?.parents?.length,
          mergeDiff: revisions[0]?.diff,
          initialUsesOldPath: revisions.at(-1)?.diff?.includes("a/old.txt") ?? false,
        },
        {
          status: 0,
          descriptions: ["merge feature", "feature edit", "main edit", "initial old"],
          mergeParents: 2,
          mergeDiff: "",
          initialUsesOldPath: true,
        },
      );
    } finally {
      r.destroy();
    }
  });
});
