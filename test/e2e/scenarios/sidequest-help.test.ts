import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../harness.js";

const VERBS = ["start", "list", "finish", "refresh", "history", "inspect", "review", "abandon", "path", "diagnose", "recover"];

describe("sd sidequest — help and bare behavior", () => {
  it("sd sidequest --help enumerates every subcommand", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const help = await r.runSd(["sidequest", "--help"]);
      const text = help.stderr + help.stdout;
      for (const verb of VERBS) {
        assert.ok(text.includes(`sd sidequest ${verb}`), `--help lists ${verb}`);
      }
    } finally {
      r.destroy();
    }
  });

  it("sd help sidequest enumerates subcommands including inspect, history, review", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const help = await r.runSd(["help", "sidequest"]);
      const text = help.stderr + help.stdout;
      assert.ok(text.includes("sd sidequest inspect"), "help lists inspect");
      assert.ok(text.includes("sd sidequest history"), "help lists history");
      assert.ok(text.includes("sd sidequest review"), "help lists review");
    } finally {
      r.destroy();
    }
  });

  it("bare sd sidequest prints help on stderr and no JSON list on stdout", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const bare = await r.runSd(["sidequest"]);
      assert.equal(bare.status, 1, "bare sidequest is a usage surface and exits non-zero like bare sd");
      assert.ok(bare.stderr.includes("sd sidequest inspect"), "bare prints the subcommand help on stderr");
      assert.equal(bare.stdout.trim(), "", "bare prints no JSON on stdout");
    } finally {
      r.destroy();
    }
  });

  it("sd sidequest list returns the JSON list with a data array", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const list = await r.runSd(["sidequest", "list"]);
      assert.equal(list.status, 0, `list failed: ${list.stderr || list.stdout}`);
      const parsed = JSON.parse(list.stdout) as { ok: boolean; data: Array<{ name: string }> };
      assert.ok(Array.isArray(parsed.data), "list stdout has a data array");
      assert.ok(parsed.data.some((d) => d.name === "feat"), "list includes the started sidequest");
    } finally {
      r.destroy();
    }
  });
});
