import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { RealSdRepo } from "../../support/realSdRepo.js";

interface FilelogPayload {
  data?: {
    files?: Array<{
      path?: string;
      revisions?: Array<{ description?: string }>;
    }>;
  };
}

async function filelogSearch(r: RealSdRepo, args: string[]): Promise<{
  status: number;
  payload: FilelogPayload;
}> {
  const out = await r.runSd(["filelog", "-s", "needle", ...args]);
  return {
    status: out.status,
    payload: out.status === 0
      ? /* SAFETY: asserted as the filelog success envelope. */ JSON.parse(out.stdout) as FilelogPayload
      : {},
  };
}

function commitTrackedFile(r: RealSdRepo, rel: string, content: string, message: string): string {
  r.writeFile(rel, content);
  r.git(["commit", "-qam", message]);
  return r.headSha();
}

describe("sd filelog pickaxe search", () => {
  it("returns only revisions where the literal occurrence count changes", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "plain\n", "initial");
      commitTrackedFile(r, "a.txt", "plain\nneedle\n", "add needle");
      commitTrackedFile(r, "a.txt", "needle\nplain\n", "move needle without changing count");
      commitTrackedFile(r, "a.txt", "plain\n", "remove needle");
      await r.adopt();

      const { status, payload } = await filelogSearch(r, ["a.txt"]);
      const descriptions = payload.data?.files?.[0]?.revisions?.map((revision) => revision.description) ?? [];

      assert.deepEqual(
        { status, descriptions },
        { status: 0, descriptions: ["remove needle", "add needle"] },
      );
    } finally {
      r.destroy();
    }
  });

  it("follows renames and applies the limit after pickaxe filtering", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("old.txt", "plain\n", "initial");
      commitTrackedFile(r, "old.txt", "plain\nneedle\n", "add needle before rename");
      r.git(["mv", "old.txt", "new.txt"]);
      r.git(["commit", "-qm", "rename file"]);
      commitTrackedFile(r, "new.txt", "needle\nplain\n", "move needle without changing count");
      commitTrackedFile(r, "new.txt", "plain\n", "remove needle after rename");
      await r.adopt();

      const { status, payload } = await filelogSearch(r, ["-m", "1", "new.txt"]);
      const descriptions = payload.data?.files?.[0]?.revisions?.map((revision) => revision.description) ?? [];

      assert.deepEqual(
        { status, descriptions },
        { status: 0, descriptions: ["remove needle after rename"] },
      );
    } finally {
      r.destroy();
    }
  });

  it("searches only the requested file", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "plain\n", "initial a");
      r.commit("b.txt", "plain\n", "initial b");
      commitTrackedFile(r, "a.txt", "needle\n", "add needle to a");
      commitTrackedFile(r, "b.txt", "needle\n", "add needle to b");
      await r.adopt();

      const { status, payload } = await filelogSearch(r, ["a.txt"]);
      const files = payload.data?.files ?? [];

      assert.deepEqual(
        {
          status,
          paths: files.map((file) => file.path),
          descriptions: files[0]?.revisions?.map((revision) => revision.description) ?? [],
        },
        { status: 0, paths: ["a.txt"], descriptions: ["add needle to a"] },
      );
    } finally {
      r.destroy();
    }
  });
});
