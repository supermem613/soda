import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema, type CommandSpec } from "../../src/registry.js";
import { TestRepo } from "./harness.js";

const VERBS = ["start", "list", "finish", "refresh", "sync", "status", "close", "history", "inspect", "review", "abandon", "path", "diagnose", "recover"];

describe("sd sidequest — help and bare behavior", () => {
  it("sd sidequest --help emits human help on stderr and no stdout", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const help = await r.runSd(["sidequest", "--help"]);
      assert.equal(help.status, 0);
      assert.equal(help.stdout, "", "sidequest help should be emitted on stderr");
      assert.match(help.stderr, /sd sidequest/);
      for (const verb of VERBS) {
        assert.ok(help.stderr.includes(`sd sidequest ${verb}`), `--help lists ${verb}`);
      }
    } finally {
      r.destroy();
    }
  });

  it("sd help sidequest emits human help on stderr and no stdout", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const help = await r.runSd(["help", "sidequest"]);
      assert.equal(help.status, 0);
      assert.equal(help.stdout, "", "sidequest help should be emitted on stderr");
      assert.match(help.stderr, /sd sidequest/);
      assert.ok(help.stderr.includes("sd sidequest inspect"), "help lists inspect");
      assert.ok(help.stderr.includes("sd sidequest history"), "help lists history");
      assert.ok(help.stderr.includes("sd sidequest review"), "help lists review");
      assert.ok(help.stderr.includes("sd sidequest status"), "help lists status");
      assert.ok(help.stderr.includes("sd sidequest close"), "help lists close");
    } finally {
      r.destroy();
    }
  });

  it("sd help status emits human help on stderr and no stdout", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const help = await r.runSd(["help", "status"]);
      assert.equal(help.status, 0);
      assert.equal(help.stdout, "", "status help should be emitted on stderr");
      assert.match(help.stderr, /sd status/);
    } finally {
      r.destroy();
    }
  });

  it("sd help status renders registry examples and see-also links", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const schema = buildSchema("0.1.0") as { commands: CommandSpec[] };
      const status = schema.commands.find((command) => command.path.join(" ") === "status");
      assert.ok(status, "status command missing from schema");
      const examples = Array.isArray(status.examples) ? status.examples : [];
      const seeAlso = Array.isArray(status.seeAlso) ? status.seeAlso : [];
      assert.ok(examples.length > 0, "status schema should expose examples");
      assert.ok(seeAlso.length > 0, "status schema should expose see-also links");

      const help = await r.runSd(["help", "status"]);
      assert.equal(help.status, 0, help.stderr || help.stdout);
      assert.equal(help.stdout, "", "status help should be emitted on stderr");
      assert.match(help.stderr, /Examples/);
      assert.match(help.stderr, /See also/);
      for (const example of examples.slice(0, 2)) {
        assert.ok(help.stderr.includes(example), `status help should render example ${example}`);
      }
      for (const link of seeAlso.slice(0, 2)) {
        const label = typeof link === "string" ? link : (link.label ?? link.command ?? "");
        assert.ok(label, "status schema should expose a see-also label");
        assert.ok(help.stderr.includes(label), `status help should render see-also link ${label}`);
      }
    } finally {
      r.destroy();
    }
  });

  it("bare sd sidequest returns a JSON error envelope on stdout and no stderr", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const bare = await r.runSd(["sidequest"]);
      assert.notEqual(bare.status, 0, "bare sidequest should be an error");
      assert.equal(bare.stderr, "", "bare sidequest should not print help on stderr");
      const parsed = JSON.parse(bare.stdout) as { ok: boolean; command: string; missingParameter?: string; "missing-parameter"?: string; schema?: string; help?: string; };
      assert.equal(parsed.ok, false);
      assert.equal(parsed.command, "sidequest");
      const missing = parsed.missingParameter ?? parsed["missing-parameter"];
      assert.equal(typeof missing, "string");
      const pointer = parsed.schema ?? parsed.help ?? "";
      assert.match(pointer, /sd schema sidequest/i);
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
