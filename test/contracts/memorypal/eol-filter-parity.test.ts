import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { commitRootWorktreeFilesOntoHeadViaFs, writeLocalAutocrlf } from "../git/plain-seed.js";

import { RealSdRepo } from "../../support/realSdRepo.js";
import { MemGitBackend, type BackendResult } from "../../support/memorypal/backend.js";

type Attrs = { text: string; eol: string };
type Payload = {
  path: string;
  input: string;
  attrs: Attrs;
  clean: string;
  smudge: string;
};
type Stored = { oid: string; bytes: Buffer };
type Triple = { attrs: Attrs; stored: Stored; smudge: Buffer };

const attrFile = "crlf.txt text eol=crlf\nlf.txt text eol=lf\nauto.txt text\nbin.dat -text\n";
const realGitSpawnBudget = 6;
let observedRealGitSpawnCount = 0;

const payloads: Payload[] = [
  {
    path: "crlf.txt",
    input: "crlf-one\r\ncrlf-two\r\n",
    attrs: { text: "set", eol: "crlf" },
    clean: "crlf-one\ncrlf-two\n",
    smudge: "crlf-one\r\ncrlf-two\r\n",
  },
  {
    path: "lf.txt",
    input: "lf-one\nlf-two",
    attrs: { text: "set", eol: "lf" },
    clean: "lf-one\nlf-two",
    smudge: "lf-one\nlf-two",
  },
  {
    path: "auto.txt",
    input: "auto-one\r\nauto-two\nauto-three\r\n",
    attrs: { text: "set", eol: "unspecified" },
    clean: "auto-one\nauto-two\nauto-three\n",
    smudge: "auto-one\r\nauto-two\r\nauto-three\r\n",
  },
  {
    path: "plain.txt",
    input: "plain-one\nplain-two",
    attrs: { text: "unspecified", eol: "unspecified" },
    clean: "plain-one\nplain-two",
    smudge: "plain-one\r\nplain-two",
  },
  {
    path: "bin.dat",
    input: "bin-one\rbin-two",
    attrs: { text: "unset", eol: "unspecified" },
    clean: "bin-one\rbin-two",
    smudge: "bin-one\rbin-two",
  },
];

function bytes(s: string): Buffer {
  return Buffer.from(s, "utf8");
}

function quoteBytes(b: Buffer): string {
  return JSON.stringify(b.toString("utf8"));
}

function quoteText(s: string): string {
  return JSON.stringify(s);
}

function attrSummary(attrs: Attrs): string {
  return `text=${attrs.text}/eol=${attrs.eol}`;
}

function blobOid(body: Buffer): string {
  return createHash("sha1").update(Buffer.from(`blob ${body.length}\0`, "utf8")).update(body).digest("hex");
}

function mustGitOk(label: string, result: { status: number; stderr: string }): void {
  if (result.status !== 0) {
    throw new Error(`${label} exited ${result.status}: ${result.stderr}`);
  }
}

function mustBackendOk(label: string, result: BackendResult): void {
  if (result.status !== 0) {
    throw new Error(`${label} exited ${result.status}: ${result.stderr}`);
  }
}

function parseBatch(stdout: string, wanted: readonly Payload[]): Map<string, Stored> {
  const raw = Buffer.from(stdout, "utf8");
  let offset = 0;
  const out = new Map<string, Stored>();
  for (const payload of wanted) {
    const headerEnd = raw.indexOf(0x0a, offset);
    if (headerEnd < 0) {
      throw new Error(`cat-file batch missing header for ${payload.path}`);
    }
    const header = raw.subarray(offset, headerEnd).toString("utf8");
    const match = header.match(/^([0-9a-f]{40}) blob (\d+)$/);
    if (!match) {
      throw new Error(`cat-file batch bad header for ${payload.path}: ${header}`);
    }
    offset = headerEnd + 1;
    const size = Number(match[2]);
    const body = raw.subarray(offset, offset + size);
    offset += size;
    if (raw[offset] === 0x0a) {
      offset += 1;
    }
    out.set(payload.path, { oid: match[1], bytes: body });
  }
  return out;
}

function parseAttrZ(stdout: Buffer, wanted: readonly Payload[]): Map<string, Attrs> {
  const names = new Set(["text", "eol"]);
  const out = new Map(wanted.map((payload) => [payload.path, { text: "unspecified", eol: "unspecified" }]));
  const parts = stdout.toString("utf8").split("\0");
  for (let i = 0; i + 2 < parts.length; i += 3) {
    const file = parts[i];
    const name = parts[i + 1];
    const value = parts[i + 2];
    if (!names.has(name)) {
      continue;
    }
    const attrs = out.get(file);
    if (attrs) {
      attrs[name as keyof Attrs] = value;
    }
  }
  return out;
}

function expectAttr(pathName: string, actual: Attrs, expected: Attrs): void {
  assert.equal(
    attrSummary(actual),
    attrSummary(expected),
    `${pathName} attribute expected ${quoteText(attrSummary(expected))} got ${quoteText(attrSummary(actual))}`,
  );
}

function expectBytes(pathName: string, direction: "clean" | "smudge", actual: Buffer, expected: Buffer): void {
  assert.deepEqual(
    actual,
    expected,
    `${pathName} ${direction} expected ${quoteBytes(expected)} got ${quoteBytes(actual)}`,
  );
}

function expectOid(pathName: string, actual: string, expected: string, actualBytes: Buffer, expectedBytes: Buffer): void {
  assert.equal(
    actual,
    expected,
    `${pathName} clean expected ${quoteBytes(expectedBytes)} got ${quoteBytes(actualBytes)}; expected oid ${expected} got ${actual}`,
  );
}

function readRealTriple(): Map<string, Triple> {
  const r = new RealSdRepo({ seed: "plain" });
  writeLocalAutocrlf(r.cwd, "true");
  try {
    r.writeFile(".gitattributes", attrFile);
    for (const payload of payloads) {
      r.writeFile(payload.path, payload.input);
    }

    // SETUP: FS commit with payload clean bytes (same as git clean under these attrs).
    // Keep cat-file / checkout / check-attr as the real-git calibration BOUNDARY.
    const cleanByPath = new Map<string, Buffer>([
      [".gitattributes", bytes(attrFile)],
      ...payloads.map((payload) => [payload.path, bytes(payload.clean)] as const),
    ]);
    commitRootWorktreeFilesOntoHeadViaFs(
      r.cwd,
      [".gitattributes", ...payloads.map((payload) => payload.path)],
      "seed",
      {
        refreshIndex: true,
        clean: (relPath, worktreeBytes) => cleanByPath.get(relPath) ?? worktreeBytes,
      },
    );

    const batchInput = Buffer.from(payloads.map((payload) => `HEAD:${payload.path}`).join("\n") + "\n", "utf8");
    const stored = parseBatch(r.git(["cat-file", "--batch"], { input: batchInput }).stdout, payloads);

    for (const payload of payloads) {
      nodeFs.rmSync(path.join(r.cwd, payload.path), { force: true });
    }
    mustGitOk("git checkout", r.git(["checkout", "--", "."]));

    const attrInput = Buffer.from(payloads.map((payload) => payload.path).join("\0") + "\0", "utf8");
    const attrResult = r.git(["check-attr", "-z", "--stdin", "text", "eol"], { input: attrInput });
    mustGitOk("git check-attr", attrResult);
    const attrs = parseAttrZ(Buffer.from(attrResult.stdout, "utf8"), payloads);

    const triples = new Map<string, Triple>();
    for (const payload of payloads) {
      const clean = bytes(payload.clean);
      const smudge = bytes(payload.smudge);
      const expectedOid = blobOid(clean);
      const actualStored = stored.get(payload.path);
      const actualAttrs = attrs.get(payload.path);
      if (!actualStored || !actualAttrs) {
        throw new Error(`real git omitted ${payload.path}`);
      }
      expectAttr(payload.path, actualAttrs, payload.attrs);
      expectBytes(payload.path, "clean", actualStored.bytes, clean);
      expectOid(payload.path, actualStored.oid, expectedOid, actualStored.bytes, clean);
      expectBytes(payload.path, "smudge", r.readBytes(payload.path), smudge);
      triples.set(payload.path, { attrs: actualAttrs, stored: actualStored, smudge: r.readBytes(payload.path) });
    }
    return triples;
  } finally {
    r.destroy();
  }
}

function readRealTripleWithSpawnCount(): { real: Map<string, Triple>; spawnCount: number } {
  const originalGitIn = RealSdRepo.prototype.gitIn;
  observedRealGitSpawnCount = 0;
  RealSdRepo.prototype.gitIn = function countedGitIn(
    this: RealSdRepo,
    dir: string,
    args: string[],
    opts: { input?: Buffer } = {},
  ) {
    observedRealGitSpawnCount += 1;
    return originalGitIn.call(this, dir, args, opts);
  };
  try {
    return { real: readRealTriple(), spawnCount: observedRealGitSpawnCount };
  } finally {
    RealSdRepo.prototype.gitIn = originalGitIn;
  }
}

function seedMemoryRepo(): { backend: MemGitBackend; cwd: string } {
  const cwd = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-mem-eol-")));
  const backend = new MemGitBackend();
  mustBackendOk("memgit init", backend.run(["init", "-q"], { cwd }));
  mustBackendOk("memgit config", backend.run(["config", "core.autocrlf", "true"], { cwd }));
  nodeFs.appendFileSync(path.join(cwd, ".git", "config"), "\n[core]\n\tautocrlf = true\n", "utf8");
  nodeFs.writeFileSync(path.join(cwd, ".gitattributes"), attrFile);
  for (const payload of payloads) {
    nodeFs.writeFileSync(path.join(cwd, payload.path), bytes(payload.input));
  }
  return { backend, cwd };
}

test("MemoryPal reproduces real git's clean, smudge and attribute triple", () => {
  const { real, spawnCount } = readRealTripleWithSpawnCount();
  const spawnBudgetMessage = `real git spawn budget: observed ${spawnCount}, expected between 1 and ${realGitSpawnBudget}`;
  assert.ok(spawnCount > 0, spawnBudgetMessage);
  assert.ok(spawnCount <= realGitSpawnBudget, spawnBudgetMessage);
  const { backend, cwd } = seedMemoryRepo();
  try {
    const attrInput = Buffer.from(payloads.map((payload) => payload.path).join("\0") + "\0", "utf8");
    const attrResult = backend.run(["check-attr", "-z", "--stdin", "text", "eol"], { cwd, stdin: attrInput });
    mustBackendOk("memgit check-attr", attrResult);
    const memAttrs = parseAttrZ(attrResult.stdout, payloads);
    const mismatches: string[] = [];

    for (const payload of payloads) {
      const expected = real.get(payload.path);
      if (!expected) {
        throw new Error(`real git omitted ${payload.path}`);
      }

      const actualAttrs = memAttrs.get(payload.path) ?? { text: "unspecified", eol: "unspecified" };
      if (attrSummary(actualAttrs) !== attrSummary(expected.attrs)) {
        mismatches.push(
          `${payload.path} attribute check-attr answered ${quoteText(attrSummary(actualAttrs))} where real git answered ${quoteText(attrSummary(expected.attrs))}`,
        );
      }

      const hashResult = backend.run(["hash-object", "-w", "--path", payload.path, payload.path], { cwd });
      mustBackendOk(`memgit hash-object ${payload.path}`, hashResult);
      const actualOid = hashResult.stdout.toString("utf8").trim();
      if (actualOid !== expected.stored.oid) {
        mismatches.push(
          `${payload.path} clean hash-object --path expected ${quoteBytes(expected.stored.bytes)} got ${quoteBytes(bytes(payload.input))}; expected oid ${expected.stored.oid} got ${actualOid}; unconverted oid ${blobOid(bytes(payload.input))}`,
        );
      }

      const smudgeResult = backend.run(["cat-file", "--filters", `--path=${payload.path}`, actualOid], { cwd });
      mustBackendOk(`memgit cat-file ${payload.path}`, smudgeResult);
      if (!smudgeResult.stdout.equals(expected.smudge)) {
        mismatches.push(
          `${payload.path} smudge cat-file --filters expected ${quoteBytes(expected.smudge)} got ${quoteBytes(smudgeResult.stdout)}`,
        );
      }
    }

    assert.equal(mismatches.length, 0, `MemoryPal mismatches: ${mismatches.join("; ")}`);
  } finally {
    nodeFs.rmSync(cwd, { recursive: true, force: true });
  }
});
