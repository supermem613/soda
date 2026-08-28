import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { Readable } from "node:stream";
import { runCli } from "../../src/cli/runCli.js";
import { ExitSignal, type PlatformHost } from "../../src/platform/host.js";
import { buildContext } from "../../src/context.js";
import { initializeOrAdopt } from "../../src/workspace/initialize.js";
import {
  buildStreamPreviewManifestRecords,
  buildStreamPreviewFileRecords,
} from "../../src/commands/diff.js";
import { createPerfSink } from "../../src/platform/perf.js";
import { mutateGlobalSidequests } from "../../src/workspace/globalSidequests.js";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  action?: string;
  cl?: string;
  oldPath?: string;
  newPath?: string;
  format?: string;
  additions?: number;
  deletions?: number;
  diff?: string;
  readOnly?: boolean;
  head?: string;
  previewKind?: string;
  previewStream?: string;
}

async function diffData(r: TestRepo, args: string[]): Promise<DiffRecord[]> {
  const out = await r.runSdRaw(["diff", ...args]);
  assert.equal(out.status, 0, out.stderr);
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: DiffRecord[] }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

function metaRecord(data: DiffRecord[]): DiffRecord {
  const rec = data.find((d) => d.kind === "meta");
  assert.ok(rec, "meta record present");
  return rec!;
}

function fileRecord(data: DiffRecord[], pathName: string): DiffRecord {
  const rec = data.find((d) => d.kind === "file" && d.path === pathName);
  assert.ok(rec, `file record for ${pathName} present`);
  return rec!;
}

function stringField(record: JsonObject, field: string): string {
  const value = record[field];
  if (!isRuntimeString(value)) {
    throw new Error(`${field} is not a string`);
  }
  return value;
}

function commitFile(r: TestRepo, rel: string, content: string, message: string): void {
  r.writeFile(rel, content);
  r.runGit(["add", rel]);
  r.runGit(["commit", "-qm", message]);
}

async function runCliInProcess(cwd: string, args: string[], home: string, input?: string): Promise<{ status: number; stdout: string; stderr: string }> {
  const stdoutChunks: string[] = [];
  const stderrChunks: string[] = [];
  let exitCode = 0;
  const host: PlatformHost = {
    out: (s) => stdoutChunks.push(s),
    err: (s) => stderrChunks.push(s),
    setExitCode: (c) => {
      exitCode = c;
    },
    exit: (c) => {
      throw new ExitSignal(c);
    },
    homeDir: () => home,
    exitCode: () => exitCode,
  };

  const origOut = process.stdout.write.bind(process.stdout);
  process.stdout.write = /* SAFETY: asserted as typeof process.stdout.write. */ (<TUnparsed, TUnparsed1>(chunk: string | Uint8Array, enc?: TUnparsed, cb?: TUnparsed1): boolean => {
    const text = isRuntimeString(chunk) ? chunk : Buffer.from(chunk).toString("utf8");
    if (text.trim().startsWith("{") || text.trim().startsWith("[")) {
      stdoutChunks.push(text);
    }
    const done = isRuntimeFunction(enc) ? enc : cb;
    if (isRuntimeFunction(done)) {
      (/* SAFETY: asserted as () => void. */ done as () => void)();
    }
    return origOut(/* SAFETY: asserted as never. */ chunk as never, /* SAFETY: asserted as never. */ enc as never, /* SAFETY: asserted as never. */ cb as never);
  }) as typeof process.stdout.write;

  const origErr = process.stderr.write.bind(process.stderr);
  process.stderr.write = /* SAFETY: asserted as typeof process.stderr.write. */ (<TUnparsed, TUnparsed1>(chunk: string | Uint8Array, enc?: TUnparsed, cb?: TUnparsed1): boolean => {
    const text = isRuntimeString(chunk) ? chunk : Buffer.from(chunk).toString("utf8");
    stderrChunks.push(text);
    const done = isRuntimeFunction(enc) ? enc : cb;
    if (isRuntimeFunction(done)) {
      (/* SAFETY: asserted as () => void. */ done as () => void)();
    }
    return origErr(/* SAFETY: asserted as never. */ chunk as never, /* SAFETY: asserted as never. */ enc as never, /* SAFETY: asserted as never. */ cb as never);
  }) as typeof process.stderr.write;

  const origExit = process.exit.bind(process);
  process.exit = /* SAFETY: asserted as typeof process.exit. */ ((code?: number) => {
    exitCode = code ?? 0;
    throw new ExitSignal(exitCode);
  }) as typeof process.exit;

  const origStdin = process.stdin;
  const stdin = input === undefined ? origStdin : Readable.from([input]);
  Object.defineProperty(process, "stdin", { value: stdin, configurable: true });

  const previousValues = new Map<string, string | undefined>();
  const envKeys = ["HOME", "USERPROFILE", "LOCALAPPDATA", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"];
  for (const key of envKeys) {
    previousValues.set(key, process.env[key]);
  }
  process.env.HOME = home;
  process.env.USERPROFILE = home;
  process.env.LOCALAPPDATA = path.join(home, "AppData", "Local");
  process.env.GIT_CONFIG_GLOBAL = path.join(home, ".gitconfig-empty");
  process.env.GIT_CONFIG_SYSTEM = process.platform === "win32" ? "NUL" : "/dev/null";

  try {
    const status = await runCli(args, host, { workingDir: cwd });
    return { status, stdout: stdoutChunks.join(""), stderr: stderrChunks.join("") };
  } catch (err) {
    if (err instanceof ExitSignal) {
      return { status: err.code, stdout: stdoutChunks.join(""), stderr: stderrChunks.join("") };
    }
    throw err;
  } finally {
    process.stdout.write = origOut;
    process.stderr.write = origErr;
    process.exit = origExit;
    Object.defineProperty(process, "stdin", { value: origStdin, configurable: true });
    for (const [key, value] of previousValues) {
      if (value === undefined) {
        delete process.env[key];
      } else {
        process.env[key] = value;
      }
    }
  }
}

async function startFeatureSidequest(r: TestRepo): Promise<{ root: string; sqPath: string }> {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-target-")));
  const start = await r.runSd(["sidequest", "start", "feature", "-r", root]);
  assert.equal(start.status, 0, start.stderr || start.stdout);
  const started = /* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> };
  assert.ok(started.data[0]?.path, "sidequest workspace path is recorded");
  return { root, sqPath: started.data[0].path! };
}

describe("diff / stream preview", () => {
  it("supports current-stream shorthand when the preview base is the empty tree", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const data = await diffData(r, ["-s", "."]);
      const file = fileRecord(data, "f.txt");

      assert.equal(file.action, "add", "current stream preview can diff from an empty-tree base");
      assert.equal(file.cl, "default", "current-stream shorthand resolves default stream labels");
      assert.match(file.diff ?? "", /\+base/, "current stream preview renders committed content");
    } finally {
      r.destroy();
    }
  });

  it("vdiff positional target maps dot to current stream preview", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const { root, sqPath } = await startFeatureSidequest(r);
      try {
        fs.writeFileSync(path.join(sqPath, "f.txt"), "feature\n");
        assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feature change"])).status, 0);
        const outFile = path.join(r.cwd, "vdiff-dot.html");
        const out = await runCliInProcess(sqPath, ["vdiff", ".", "-o", outFile], r.home);
        assert.equal(out.status, 0, out.stderr || out.stdout);
        const html = fs.readFileSync(outFile, "utf8");
        assert.match(html, /"previewKind":"stream"/);
        assert.match(html, /"previewStream":"feature"/);
        assert.match(html, /s\.textContent='stream '\+stream/);
        assert.match(html, /Read-only preview/);
        assert.match(html, /f\.txt/i);
        assert.match(html, /feature/i);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    } finally {
      r.destroy();
    }
  });

  it("vdiff explicit current-stream flag labels the resolved stream name", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const { root, sqPath } = await startFeatureSidequest(r);
      try {
        fs.writeFileSync(path.join(sqPath, "f.txt"), "feature\n");
        assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feature change"])).status, 0);
        const outFile = path.join(r.cwd, "vdiff-explicit-dot.html");
        const out = await runCliInProcess(sqPath, ["vdiff", "-s", ".", "-o", outFile], r.home);
        assert.equal(out.status, 0, out.stderr || out.stdout);
        const html = fs.readFileSync(outFile, "utf8");
        assert.match(html, /"previewStream":"feature"/);
        assert.match(html, /s\.textContent='stream '\+stream/);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    } finally {
      r.destroy();
    }
  });

  it("vdiff positional target resolves a bare stream before commit fallback", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const { root, sqPath } = await startFeatureSidequest(r);
      try {
        fs.writeFileSync(path.join(sqPath, "f.txt"), "feature\n");
        assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feature change"])).status, 0);
        const outFile = path.join(r.cwd, "vdiff-stream.html");
        const out = await runCliInProcess(sqPath, ["vdiff", "feature", "-o", outFile], r.home);
        assert.equal(out.status, 0, out.stderr || out.stdout);
        const html = fs.readFileSync(outFile, "utf8");
        assert.match(html, /"previewKind":"stream"/);
        assert.match(html, /"previewStream":"feature"/);
        assert.match(html, /s\.textContent='stream '\+stream/);
        assert.match(html, /f\.txt/i);
        assert.match(html, /feature/i);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    } finally {
      r.destroy();
    }
  });

  it("diff rejects stream and commit source selectors together", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      await initializeOrAdopt(r.cwd);
      const out = await runCliInProcess(r.cwd, ["diff", "-s", "feature", "-c", "HEAD"], r.home);
      assert.notEqual(out.status, 0, "stream and commit source selectors should be rejected together");
      assert.match(out.stderr || out.stdout, /stream and commit/i);
    } finally {
      r.destroy();
    }
  });

  it("builds stream preview manifest and file records for a stream preview", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/feature", baseSha]);
      r.runGit(["checkout", "feature"]);
      commitFile(r, "f.txt", "feature\n", "feature change");

      r.runGit(["checkout", "main"]);
      commitFile(r, "f.txt", "default\n", "default change");

      await initializeOrAdopt(r.cwd);
      const ctx = await buildContext({
        cwd: r.cwd,
        globals: { workingDir: r.cwd },
        mutate: false,
      });

      const perf = createPerfSink({ enabled: true });
      assert.ok(perf, "perf sink is enabled");
      const manifest = await buildStreamPreviewManifestRecords(ctx, "feature", perf);
      assert.ok(Array.isArray(manifest), "stream preview manifest records are returned as an array");
      const meta = manifest.find((record) => record.kind === "meta");
      const fileRows = manifest.filter((record) => record.kind === "file");

      assert.ok(meta, "stream preview manifest includes a meta row");
      assert.equal(meta.readOnly, true, "stream preview manifest rows are read-only");
      assert.equal("diff" in meta, false, "stream preview manifest rows omit diff content");
      assert.equal("oldContent" in meta, false, "stream preview manifest rows omit old content");
      assert.equal("newContent" in meta, false, "stream preview manifest rows omit new content");
      assert.equal(fileRows.length, 1, "stream preview manifest includes a single file row");
      assert.equal(fileRows[0].path, "f.txt", "stream preview manifest tracks the changed file");
      assert.equal(fileRows[0].readOnly, true, "stream preview manifest file rows are read-only");
      assert.equal("diff" in fileRows[0], false, "stream preview manifest file rows omit diff content");
      assert.equal("oldContent" in fileRows[0], false, "stream preview manifest file rows omit old content");
      assert.equal("newContent" in fileRows[0], false, "stream preview manifest file rows omit new content");
      const manifestSpanNames = perf.toJSON().phases.map((phase) => phase.name);
      assert.ok(!manifestSpanNames.includes("vdiff:history:read-old-blobs"), "stream preview manifest does not read old blob bodies");
      assert.ok(!manifestSpanNames.includes("vdiff:history:read-new-blobs"), "stream preview manifest does not read new blob bodies");

      const fileRecord = await buildStreamPreviewFileRecords(ctx, "feature", "f.txt");
      assert.equal(fileRecord.kind, "file", "stream preview file records include a file row");
      assert.equal(fileRecord.path, "f.txt", "stream preview file records track the requested path");
      assert.equal(fileRecord.action, "edit", "stream preview file records describe an edit");
      assert.equal(fileRecord.readOnly, true, "stream preview file records are read-only");
      assert.equal(fileRecord.oldContent, "base\n", "stream preview file records include the base content");
      assert.equal(fileRecord.newContent, "feature\n", "stream preview file records include the stream tip content");
      assert.match(stringField(fileRecord, "diff"), /-base/, "stream preview file records include a diff anchored to the stream base");
      assert.match(stringField(fileRecord, "diff"), /\+feature/, "stream preview file records include a diff anchored to the stream tip");
    } finally {
      r.destroy();
    }
  });

  it("emits read-only canonical records for an aggregate base-to-tip stream preview", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/feature", baseSha]);
      r.runGit(["checkout", "feature"]);
      commitFile(r, "f.txt", "feature\n", "feature change");

      r.runGit(["checkout", "main"]);
      commitFile(r, "f.txt", "default\n", "default change");

      const data = await diffData(r, ["-s", "feature"]);
      const meta = metaRecord(data);
      const file = fileRecord(data, "f.txt");
      const featureTip = r.runGit(["rev-parse", "feature"]).stdout.trim();

      assert.equal(meta.kind, "meta", "stream preview includes a meta anchor");
      assert.equal(meta.head, featureTip, "meta head points at the stream tip");

      assert.equal(file.kind, "file", "stream preview includes file records");
      assert.equal(file.path, "f.txt", "file record tracks the changed path");
      assert.equal(file.action, "edit", "stream preview records an edit");
      assert.equal(file.cl, "default", "stream preview history uses default CL; stream identity lives on meta");
      assert.equal(file.readOnly, true, "stream preview records are read-only");
      assert.equal(file.oldPath, "f.txt", "oldPath stays canonical");
      assert.equal(file.newPath, "f.txt", "newPath stays canonical");
      assert.equal(file.format, "unified", "stream preview uses unified diff bundles");
      assert.equal(file.additions, 1, "the preview diff counts the new line");
      assert.equal(file.deletions, 1, "the preview diff counts the removed line");
      assert.match(file.diff ?? "", /-base/, "the preview diff is anchored to the common base");
      assert.match(file.diff ?? "", /\+feature/, "the preview diff reflects the stream tip content");
      assert.doesNotMatch(file.diff ?? "", /default/, "the preview diff does not use the diverged default tip as the base");
    } finally {
      r.destroy();
    }
  });

  it("overlays current pending files onto the aggregate stream preview", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-stream-diff-")));
    try {
      const start = await r.runSd(["sidequest", "start", "feature", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const started = /* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> };
      const sqPath = started.data[0].path!;
      fs.writeFileSync(path.join(sqPath, "f.txt"), "feature\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feature change"])).status, 0);
      fs.writeFileSync(path.join(sqPath, "f.txt"), "pending\n");
      assert.equal((await r.runSdIn(sqPath, ["assign", "-c", "default", "f.txt"])).status, 0);

      const out = await r.runSdIn(sqPath, ["diff", "-s", "."]);
      assert.equal(out.status, 0, out.stderr);
      const data = (/* SAFETY: asserted as { data: DiffRecord[] }. */ JSON.parse(out.stdout) as { data: DiffRecord[] }).data;
      const edited = fileRecord(data, "f.txt");
      const featureTip = r.runGit(["rev-parse", "refs/sd/streams/feature"]).stdout.trim();

      assert.equal(metaRecord(data).head, featureTip, "meta head still points at the committed stream tip");
      assert.equal(metaRecord(data).previewKind, "stream", "stream previews carry mode metadata");
      assert.equal(metaRecord(data).previewStream, "feature", "stream previews carry the resolved target stream");
      assert.equal(edited.readOnly, true, "pending overlay remains a read-only preview");
      assert.equal(edited.cl, "default", "pending overlay keeps the real pending CL, not the stream name");
      assert.equal(edited.action, "edit", "pending edit is merged into the stream file record");
      assert.match(edited.diff ?? "", /-base/, "pending edit remains anchored to the stream creation base");
      assert.match(edited.diff ?? "", /\+pending/, "pending edit replaces the committed stream tip in the aggregate preview");
      assert.doesNotMatch(edited.diff ?? "", /\+feature/, "aggregate preview does not stop at the committed tip");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("anchors a refreshed sidequest preview to the merged-in origin, not a stale recorded base", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-stream-refresh-")));
    try {
      const forkSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const started = /* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> };
      const sqPath = started.data[0].path!;

      fs.writeFileSync(path.join(sqPath, "own.txt"), "sidequest work\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0);

      commitFile(r, "main.txt", "from main\n", "main advances after fork");

      const refresh = await r.runSdIn(sqPath, ["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, refresh.stderr || refresh.stdout);
      const refreshData = (/* SAFETY: asserted as { data: Array<{ status?: string }> }. */ JSON.parse(refresh.stdout) as { data: Array<{ status?: string }> }).data;
      assert.equal(refreshData[0].status, "refreshed", "refresh merged origin into the stream");

      // Represent the real-world stale-base state: a refresh recorded by an older
      // sd that never advanced baseSha past the fork point. The diff must still
      // categorize correctly by deriving the base from git, not this cache.
      await mutateGlobalSidequests(r.home, (registry) => {
        registry.sidequests.feat.baseSha = forkSha;
      });

      const out = await r.runSdIn(sqPath, ["diff", "-s", "."]);
      assert.equal(out.status, 0, out.stderr);
      const data = (/* SAFETY: asserted as { data: DiffRecord[] }. */ JSON.parse(out.stdout) as { data: DiffRecord[] }).data;

      const own = fileRecord(data, "own.txt");
      assert.equal(own.action, "add", "the sidequest's own change is reported");
      assert.equal(own.cl, "default", "committed stream history uses default CL; stream identity lives on meta");

      const mainRecord = data.find((d) => d.kind === "file" && d.path === "main.txt");
      assert.equal(mainRecord, undefined, "origin content merged in by refresh is not shown as a stream change");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("writes standalone HTML for a stream preview with read-only canonical records", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-stream-vdiff-")));
    try {
      const start = await r.runSd(["sidequest", "start", "feature", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const started = /* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> };
      const sqPath = started.data[0].path!;
      fs.writeFileSync(path.join(sqPath, "f.txt"), "feature\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feature change"])).status, 0);
      fs.writeFileSync(path.join(sqPath, "f.txt"), "pending\n");
      assert.equal((await r.runSdIn(sqPath, ["assign", "-c", "default", "f.txt"])).status, 0);

      const outFile = path.join(r.cwd, "stream-vdiff.html");
      const out = await r.runSdIn(sqPath, ["vdiff", "-s", ".", "-o", outFile]);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /"kind":"meta"/);
      assert.match(html, /"previewKind":"stream"/);
      assert.match(html, /Read-only preview/);
      assert.match(html, /Whole stream from base to tip/);
      assert.match(html, /sectionTitle\.textContent='Files'/);
      assert.match(html, /"kind":"file"/);
      assert.match(html, /"readOnly":true/);
      assert.match(html, /"path":"f.txt"/);
      assert.match(html, /pending/);
      assert.match(html, /base/);
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
