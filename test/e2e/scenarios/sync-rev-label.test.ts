// E2E scenarios for sd sync @rev (CL, date, and per-path forms) and sd label.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type SdResult = ReturnType<TestRepo["runSd"]>;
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

interface OpenedFile extends SdRecord {
  kind: "file";
  path: string;
}

function parseSd(res: SdResult): Envelope {
  assert.equal(res.stderr, "", `sd emitted stderr: ${res.stderr}`);
  return JSON.parse(res.stdout) as Envelope;
}

function submittedChange(res: SdResult): string {
  const j = parseSd(res);
  assert.equal(j.ok, true, res.stdout);
  const change = j.data[0]?.submittedChange;
  assert.equal(typeof change, "string", res.stdout);
  assert.match(String(change), /^[0-9a-f]{7,40}$/);
  return change as string;
}

function parseError(res: SdResult): ErrorEnvelope {
  assert.notEqual(res.status, 0, "command must fail");
  assert.equal(res.stderr, "", `errors must be JSON on stdout only: ${res.stderr}`);
  const j = JSON.parse(res.stdout) as Envelope;
  assert.equal(j.ok, false, res.stdout);
  assert.equal(typeof j.error, "string", res.stdout);
  return j as ErrorEnvelope;
}

function isOpenedFile(record: SdRecord): record is OpenedFile {
  return record.kind === "file" && typeof record.path === "string";
}

function labelsFrom(res: SdResult): string[] {
  return parseSd(res).data
    .map((record) => record.label)
    .filter((label): label is string => typeof label === "string");
}

function openedFiles(res: SdResult): OpenedFile[] {
  const j = parseSd(res);
  assert.equal(j.ok, true, res.stdout);
  return j.data.filter(isOpenedFile);
}

describe("sync / no longer does revision time-travel", () => {
  it("rejects a bare @rev arg and points at sd goto", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "target\n" });
      const cl1 = submittedChange(r.runSd(["submit", "-d", "target"]));
      r.open("edit", ["a.txt"], { content: "tip\n" });
      assert.equal(r.runSd(["submit", "-d", "tip"]).status, 0);

      const out = r.runSd(["sync", `@${cl1}`]);
      assert.match(parseError(out).error, /goto/i);
    } finally {
      r.destroy();
    }
  });

  it("rejects a <path>@rev arg and points at sd restore", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "target\n" });
      const cl1 = submittedChange(r.runSd(["submit", "-d", "target"]));
      const out = r.runSd(["sync", `a.txt@${cl1}`]);
      assert.match(parseError(out).error, /restore/i);
    } finally {
      r.destroy();
    }
  });

  it("rejects a bare path arg (sync takes no file arguments)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      const out = r.runSd(["sync", "a.txt"]);
      assert.match(parseError(out).error, /goto|restore|no .*argument|takes no/i);
    } finally {
      r.destroy();
    }
  });

  it("help for sync no longer advertises a positional file/rev argument", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      const out = r.runSd(["help", "sync"]);
      assert.equal(out.status, 0, out.stderr);
      assert.doesNotMatch(out.stdout, /\[files\.\.\.\]|<rev>|\[<rev>\]/, "sync help must not show a positional arg");
    } finally {
      r.destroy();
    }
  });
});

describe("sync / preview", () => {
  it("previews unqualified sync with opened files without requiring -f", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
    try {
      r.open("edit", ["a.txt"], { content: "pending edit\n" });

      const out = r.runSd(["sync", "-n"]);

      assert.equal(out.status, 0, out.stderr);
      const preview = parseSd(out);
      assert.equal(preview.ok, true, out.stdout);
      assert.ok(preview.data.some((x) => x.status === "up-to-date" || x.result === "up-to-date"),
        `preview missing up-to-date record: ${out.stdout}`);
      assert.equal(r.readFile("a.txt"), "pending edit\n", "preview must not overwrite opened file content");
      assert.ok(openedFiles(r.runSd(["opened"])).some((f) => f.path === "a.txt"), "preview must leave opened file tracking intact");
    } finally {
      r.destroy();
    }
  });
});

describe("label / create + delete", () => {
  it("creates a lightweight label at HEAD", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["label", "release-alpha"]);
      assert.equal(out.status, 0, out.stderr);
      const tags = r.runGit(["tag"]).stdout;
      assert.match(tags, /^release-alpha$/m, `tag not created: ${tags}`);
    } finally {
      r.destroy();
    }
  });

  it("creates an annotated label with -t", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["label", "-t", "GA release", "release-ga"]);
      assert.equal(out.status, 0, out.stderr);
      const show = r.runGit(["tag", "-l", "release-ga", "-n"]).stdout;
      assert.match(show, /release-ga.*GA release/);
    } finally {
      r.destroy();
    }
  });

  it("deletes a label with -o", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["label", "tmp"]);
      assert.match(r.runGit(["tag"]).stdout, /^tmp$/m);
      const out = r.runSd(["label", "-o", "tmp"]);
      assert.equal(out.status, 0, out.stderr);
      assert.doesNotMatch(r.runGit(["tag"]).stdout, /^tmp$/m, "tag not deleted");
    } finally {
      r.destroy();
    }
  });

  it("lists labels via sd labels", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["label", "alpha"]);
      r.runSd(["label", "beta"]);
      const out = r.runSd(["labels"]);
      assert.equal(out.status, 0, out.stderr);
      const labels = labelsFrom(out);
      assert.ok(labels.includes("alpha"), `alpha missing from labels: ${JSON.stringify(labels)}`);
      assert.ok(labels.includes("beta"), `beta missing from labels: ${JSON.stringify(labels)}`);
    } finally {
      r.destroy();
    }
  });

  it("filters labels by pattern", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["label", "alpha"]);
      r.runSd(["label", "beta"]);
      const out = r.runSd(["labels", "alpha*"]);
      assert.equal(out.status, 0, out.stderr);
      const labels = labelsFrom(out);
      assert.ok(labels.includes("alpha"), `alpha missing from labels: ${JSON.stringify(labels)}`);
      assert.ok(!labels.includes("beta"), `beta unexpectedly present in labels: ${JSON.stringify(labels)}`);
    } finally {
      r.destroy();
    }
  });
});
