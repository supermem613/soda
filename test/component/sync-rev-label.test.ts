// Component scenarios for sd sync @rev (CL, date, and per-path forms) and sd label.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

type SdResult = Awaited<ReturnType<TestRepo["runSd"]>>;
type SdScalar = string | number | boolean | undefined;
type SdRecord = Record<string, SdScalar>;

interface Envelope {
  ok: boolean;
  command: string;
  data: SdRecord[];
  error?: string;
  hint?: string;
}

interface ErrorEnvelope extends Envelope {
  ok: false;
  error: string;
}

function parseSd(res: SdResult): Envelope {
  assert.equal(res.stderr, "", `sd emitted stderr: ${res.stderr}`);
  return /* SAFETY: asserted as Envelope. */ JSON.parse(res.stdout) as Envelope;
}

function submittedChange(res: SdResult): string {
  const j = parseSd(res);
  assert.equal(j.ok, true, res.stdout);
  const change = j.data[0]?.submittedChange;
  assert.equal(runtimeTypeName(change), "string", res.stdout);
  assert.match(String(change), /^[0-9a-f]{7,40}$/);
  return /* SAFETY: asserted as string. */ change as string;
}

function parseError(res: SdResult): ErrorEnvelope {
  assert.notEqual(res.status, 0, "command must fail");
  assert.equal(res.stderr, "", `errors must be JSON on stdout only: ${res.stderr}`);
  const j = /* SAFETY: asserted as Envelope. */ JSON.parse(res.stdout) as Envelope;
  assert.equal(j.ok, false, res.stdout);
  assert.equal(runtimeTypeName(j.error), "string", res.stdout);
  return /* SAFETY: asserted as ErrorEnvelope. */ j as ErrorEnvelope;
}

function labelsFrom(res: SdResult): string[] {
  return parseSd(res).data
    .map((record) => record.label)
    .filter((label): label is string => isRuntimeString(label));
}

function openedFiles(res: SdResult): Array<SdRecord & { cl: string }> {
  assert.equal(res.stderr, "", `sd emitted stderr: ${res.stderr}`);
  const j = /* SAFETY: asserted as { ok: boolean; data: { changelists: Array<{ cl: string; files: SdRecord[] }> } }. */ JSON.parse(res.stdout) as { ok: boolean; data: { changelists: Array<{ cl: string; files: SdRecord[] }> } };
  assert.equal(j.ok, true, res.stdout);
  return j.data.changelists.flatMap((c) => c.files.map((f) => ({ ...f, cl: c.cl })));
}

describe("sync / no longer does revision time-travel", () => {
  it("rejects a bare @rev arg and points at sd rewind tree materialization", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const cl1 = submittedChange(await r.runSd(["submit", "-d", "target"]));
      await r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal((await r.runSd(["submit", "-d", "tip"])).status, 0);

      const out = await r.runSd(["sync", `@${cl1}`]);
      assert.match(parseError(out).error, /rewind \.\.\./i);
    } finally {
      r.destroy();
    }
  });

  it("rejects a <path>@rev arg and points at sd rewind", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "target\n" });
      const cl1 = submittedChange(await r.runSd(["submit", "-d", "target"]));
      const out = await r.runSd(["sync", `a.txt@${cl1}`]);
      assert.match(parseError(out).error, /rewind/i);
    } finally {
      r.destroy();
    }
  });

  it("rejects a bare path arg (sync takes no file arguments)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      const out = await r.runSd(["sync", "a.txt"]);
      assert.match(parseError(out).error, /goto|rewind|no .*argument|takes no/i);
    } finally {
      r.destroy();
    }
  });

  it("help for sync no longer advertises a positional file/rev argument", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      const out = await r.runSd(["help", "sync"]);
      assert.equal(out.status, 0, out.stderr);
      assert.doesNotMatch(out.stdout, /\[files\.\.\.\]|<rev>|\[<rev>\]/, "sync help must not show a positional arg");
    } finally {
      r.destroy();
    }
  });
});

describe("sync / preview", () => {
  it("previews unqualified sync with opened files without requiring -f", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "pending edit\n" });

      const out = await r.runSd(["sync", "-n"]);

      assert.equal(out.status, 0, out.stderr);
      const preview = parseSd(out);
      assert.equal(preview.ok, true, out.stdout);
      assert.ok(preview.data.some((x) => x.status === "up-to-date" || x.result === "up-to-date"),
        `preview missing up-to-date record: ${out.stdout}`);
      assert.equal(r.readFile("a.txt"), "pending edit\n", "preview must not overwrite opened file content");
      assert.ok(openedFiles(await r.runSd(["opened"])).some((f) => f.path === "a.txt"), "preview must leave opened file tracking intact");
    } finally {
      r.destroy();
    }
  });
});

describe("label / create + delete", () => {
  it("creates a lightweight label at HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["label", "release-alpha"]);
      assert.equal(out.status, 0, out.stderr);
      const tags = r.runGit(["tag"]).stdout;
      assert.match(tags, /^release-alpha$/m, `tag not created: ${tags}`);
    } finally {
      r.destroy();
    }
  });

  it("creates an annotated label with -t", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["label", "-d", "GA release", "release-ga"]);
      assert.equal(out.status, 0, out.stderr);
      const show = r.runGit(["tag", "-l", "release-ga", "-n"]).stdout;
      assert.match(show, /release-ga.*GA release/);
    } finally {
      r.destroy();
    }
  });

  it("deletes a label with -o", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["label", "tmp"]);
      assert.match(r.runGit(["tag"]).stdout, /^tmp$/m);
      const out = await r.runSd(["label", "delete", "tmp"]);
      assert.equal(out.status, 0, out.stderr);
      assert.doesNotMatch(r.runGit(["tag"]).stdout, /^tmp$/m, "tag not deleted");
    } finally {
      r.destroy();
    }
  });

  it("lists labels via sd labels", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["label", "alpha"]);
      await r.runSd(["label", "beta"]);
      const out = await r.runSd(["labels"]);
      assert.equal(out.status, 0, out.stderr);
      const labels = labelsFrom(out);
      assert.ok(labels.includes("alpha"), `alpha missing from labels: ${JSON.stringify(labels)}`);
      assert.ok(labels.includes("beta"), `beta missing from labels: ${JSON.stringify(labels)}`);
    } finally {
      r.destroy();
    }
  });

  it("filters labels by pattern", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["label", "alpha"]);
      await r.runSd(["label", "beta"]);
      const out = await r.runSd(["labels", "alpha*"]);
      assert.equal(out.status, 0, out.stderr);
      const labels = labelsFrom(out);
      assert.ok(labels.includes("alpha"), `alpha missing from labels: ${JSON.stringify(labels)}`);
      assert.ok(!labels.includes("beta"), `beta unexpectedly present in labels: ${JSON.stringify(labels)}`);
    } finally {
      r.destroy();
    }
  });
});
