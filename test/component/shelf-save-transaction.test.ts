import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("sd shelf save transactional one-way", () => {
  it("reverts the working tree and drains the CL after save", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      const opened = await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal(opened.status, 0, opened.stderr);

      const saved = await r.runSd(["shelf", "save", src]);
      assert.equal(saved.status, 0, saved.stderr);

      const id = (/* SAFETY: asserted as { data: Array<{ id: string }> }. */ JSON.parse(saved.stdout) as { data: Array<{ id: string }> }).data[0].id;
      assert.match(id, /^s-[0-9a-hjkmnp-tv-z]{10}$/, `expected minted shelf id, got ${saved.stdout}`);

      const openedAfter = /* SAFETY: asserted as { data?: { changelists?: Array<{ cl: string }> } }. */ JSON.parse((await r.runSd(["opened"])).stdout) as { data?: { changelists?: Array<{ cl: string }> } };
      assert.equal((openedAfter.data?.changelists ?? []).some((c) => c.cl === src), false, `expected ${src} drained: ${JSON.stringify(openedAfter)}`);

      assert.equal(r.readFile("a.txt"), "base\n", "shelf save must revert the working tree to have-rev with no manual revert");
    } finally {
      r.destroy();
    }
  });
});
