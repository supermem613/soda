// Component scenarios for `sd vdiff` standalone HTML generation. The command is a
// public visual surface over the structured `sd diff` bundle, so these tests
// verify the CLI artifact rather than internal renderer helpers.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { Readable } from "node:stream";
import { fileURLToPath } from "node:url";
import { TestRepo } from "./harness.js";
import { runCli } from "../../src/cli/runCli.js";
import { ExitSignal, type PlatformHost } from "../../src/platform/host.js";
import { resolveContentReferences } from "../../src/diff/bundleStore.js";
import { renderVdiffHtml } from "../../src/vdiff/html.js";
import { startVdiffServer } from "../../src/vdiff/server.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { initializeOrAdopt } from "../../src/workspace/initialize.js";
import { buildContext } from "../../src/context.js";
import { handleVdiffAction } from "../../src/commands/vdiff.js";
import type { VdiffRecord } from "../../src/vdiff/html.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeFunction, isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

const here = path.dirname(fileURLToPath(import.meta.url));

type PerfSpanLike = {
  name?: string;
  startMs?: number;
  endMs?: number;
  durationMs?: number;
  parentName?: string;
  parent?: unknown;
};

function assertNumber<TUnparsed>(value: TUnparsed, label: string): number {
  assert.equal(runtimeTypeName(value), "number", `${label} is a number`);
  return /* SAFETY: asserted as number. */ value as number;
}

function getPerfSpans(perf: { phases?: unknown; spans?: unknown }): PerfSpanLike[] {
  if (Array.isArray(perf.phases)) {
    return /* SAFETY: asserted as PerfSpanLike[]. */ perf.phases as PerfSpanLike[];
  }
  if (Array.isArray(perf.spans)) {
    return /* SAFETY: asserted as PerfSpanLike[]. */ perf.spans as PerfSpanLike[];
  }
  return [];
}

function readSinglePerfReport(repoCwd: string): { phases?: PerfSpanLike[]; spans?: PerfSpanLike[] } {
  const perfDir = path.join(repoWorkspaceDir(repoCwd), "perf");
  const entries = fs.readdirSync(perfDir).filter((name) => name.endsWith(".json"));
  assert.equal(entries.length, 1, `exactly one perf report in ${perfDir}, found: ${entries.join(", ")}`);
  return /* SAFETY: asserted as { phases?: PerfSpanLike[]; spans?: PerfSpanLike[]; }. */ JSON.parse(fs.readFileSync(path.join(perfDir, entries[0]), "utf8")) as {
    phases?: PerfSpanLike[];
    spans?: PerfSpanLike[];
  };
}

function getParentName(span: PerfSpanLike): string | undefined {
  if (isRuntimeString(span.parentName) && span.parentName.length > 0) {
    return span.parentName;
  }
  if (isRuntimeString(span.parent) && span.parent.length > 0) {
    return span.parent;
  }
  if (span.parent && isObjectOrNull(span.parent) && "name" in span.parent) {
    const parentName = (/* SAFETY: asserted as { name?: unknown }. */ span.parent as { name?: unknown }).name;
    if (isRuntimeString(parentName) && parentName.length > 0) {
      return parentName;
    }
  }
  return undefined;
}

function assertSpanMetadata(span: PerfSpanLike, label: string): void {
  assertNumber(span.startMs, `${label} startMs`);
  assertNumber(span.endMs, `${label} endMs`);
  assertNumber(span.durationMs, `${label} durationMs`);
}

function assertSpanEnclosed(span: PerfSpanLike, outer: PerfSpanLike | undefined, label: string): void {
  if (!outer) {
    return;
  }
  const parentName = getParentName(span);
  if (parentName) {
    assert.equal(parentName, outer.name, `${label} is enclosed by ${outer.name}`);
    return;
  }
  const spanStart = assertNumber(span.startMs, `${label} startMs`);
  const spanEnd = assertNumber(span.endMs, `${label} endMs`);
  const outerStart = assertNumber(outer.startMs, `${outer.name ?? "outer"} startMs`);
  const outerEnd = assertNumber(outer.endMs, `${outer.name ?? "outer"} endMs`);
  assert.ok(spanStart >= outerStart, `${label} starts after its enclosing span`);
  assert.ok(spanEnd <= outerEnd, `${label} ends before its enclosing span`);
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

describe("vdiff / standalone HTML", () => {
  it("renders manifest-backed review stream and left-pane jump targets before file body hydration", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-b", action: "add" },
      { kind: "file", path: "src/gamma.ts", cl: "cl-a", action: "delete" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.equal((html.match(/class="continuous-review-stream/g) || []).length, 1, "the shell renders exactly one continuous stream container");
    assert.match(html, /data-review-stream-left-pane/);
    assert.ok((html.match(/data-review-stream-file-row/g) || []).length > 0, "the existing sidebar rows carry review-stream file row markers");
    assert.ok((html.match(/class="cl-file"/g) || []).length > 0, "the existing sidebar rows are rendered in the shell");
    assert.match(html, /data-review-stream-jump-target/);
    assert.doesNotMatch(html, /class="review-stream-left-pane"/);
    assert.match(html, /src\/alpha\.ts/);
    assert.match(html, /src\/beta\.ts/);
    assert.match(html, /src\/gamma\.ts/);
    assert.match(html, /data-review-stream-jump-target[^>]*src\/gamma\.ts/);
  });

  it("shows sorted filename-first rows, stream headers, and one layout control surface without blocking file hydration", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/zeta.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/nested/alpha.ts", cl: "cl-b", action: "add" },
      { kind: "file", path: "README.md", cl: "cl-a", action: "delete" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(html, /data-cl-group="cl-a"/, "named CL cl-a is boxed");
    assert.match(html, /data-cl-group="cl-b"/, "named CL cl-b is boxed");
    assert.ok(html.indexOf('data-cl-group="cl-a"') < html.indexOf('data-cl-group="cl-b"'), "CL groups are ordered by name");
    assert.ok(html.indexOf('data-review-stream-file-path="README.md"') < html.indexOf('data-review-stream-file-path="src/zeta.ts"'), "path order is preserved inside a CL group");
    assert.ok(html.indexOf('data-review-stream-file-path="src/zeta.ts"') < html.indexOf('data-review-stream-file-path="src/nested/alpha.ts"'), "later CL groups follow earlier ones");
    assert.match(html, /data-review-stream-file-row[^>]*data-review-stream-file-name="alpha\.ts"/);
    assert.match(html, /data-review-stream-file-row[^>]*data-review-stream-file-path="src\/nested\/alpha\.ts"/);
    assert.match(html, /data-review-stream-file-row[^>]*data-review-stream-file-path="src\/zeta\.ts"/);
    assert.match(html, /data-review-stream-file-header[^>]*data-review-stream-file-action="edit"/);
    assert.match(html, /data-review-stream-file-header[^>]*data-review-stream-file-action="add"/);
    assert.match(html, /data-review-stream-section-target/);
    assert.doesNotMatch(html, /data-review-stream-responsive-controls/);
    assert.doesNotMatch(html, /data-review-stream-view-mode="stack"/);
    assert.doesNotMatch(html, /data-review-stream-view-mode="auto"/);
    assert.match(html, /data-review-stream-hydration="deferred"/);
    assert.match(html, /setAttribute\('data-review-stream-file-name'/);
    assert.match(html, /setAttribute\('data-review-stream-file-header'/);
    assert.doesNotMatch(html, /setAttribute\('data-review-stream-responsive-controls'/);
  });

  it("ships per-file context controls, a scrollbar-level change overview, and loading tied to the refresh spinner", () => {
    const html = renderVdiffHtml([
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "default", action: "edit", oldContent: "a\nb\nc\n", newContent: "a\nB\nc\n" },
    ]);

    assert.match(html, /data-file-context-controls/);
    assert.match(html, /data-file-ctx-mode="changes"/);
    assert.match(html, /data-file-ctx-mode="all"/);
    assert.match(html, /data-change-overview="scrollbar"/);
    assert.match(html, /function updateChangeOverview/);
    assert.doesNotMatch(html, /diff-with-overview/);
    assert.doesNotMatch(html, /data-change-overview-container/);
    assert.match(html, /function setLoadingIndicator/);
    assert.match(html, /refreshBtn\.classList\.toggle\('spinning'/);
    assert.match(html, /ensureFileLoaded\(f\)[\s\S]*setLoadingIndicator\(true\)[\s\S]*setLoadingIndicator\(false\)/);
    assert.doesNotMatch(html, /Loading later files in background/);
  });

  it("keeps a ten-line context window around changes before collapsing unchanged rows", () => {
    const html = renderVdiffHtml([
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "default", action: "edit", oldContent: "a\nb\nc\n", newContent: "a\nB\nc\n" },
    ]);

    assert.match(html, /var CONTEXT_RADIUS=10/);
    assert.match(html, /function buildContextRuns/);
    assert.match(html, /before=hasBefore\?Math\.min\(CONTEXT_RADIUS/);
    assert.match(html, /after=hasAfter\?Math\.min\(CONTEXT_RADIUS/);
    assert.match(html, /if\(t==='ctx'&&group\)\{tr\.setAttribute\('data-elided-context',group\);\}/);
  });

  it("prunes an emptied named CL when a vdiff assign action moves the last file out", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const source = await r.newCl("source");
      await r.open("edit", ["a.txt"], { cl: source, content: "A\n" });
      const target = await r.newCl("target");
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      await handleVdiffAction(ctx, { action: "assign", cl: target, files: ["a.txt"] }, async () => []);

      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.equal(opened.data.changelists.some((c) => c.cl === source), false, "emptied source CL should be pruned");
      const targetCl = opened.data.changelists.find((c) => c.cl === target);
      assert.ok(targetCl?.files.some((f) => f.path === "a.txt"), "file should survive in target CL");
    } finally {
      r.destroy();
    }
  });

  it("reverts a single opened file through the vdiff revert action", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"], ["b.txt", "b\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "A\n" });
      await r.open("edit", ["b.txt"], { content: "B\n" });
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });

      await handleVdiffAction(ctx, { action: "revert", files: ["a.txt"] }, async () => []);

      assert.equal(fs.readFileSync(path.join(r.cwd, "a.txt"), "utf8"), "a\n", "reverted file should be restored to base content");
      assert.equal(fs.readFileSync(path.join(r.cwd, "b.txt"), "utf8"), "B\n", "untargeted file should keep its edit");
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      const openedPaths = opened.data.changelists.flatMap((c) => c.files.map((f) => f.path));
      assert.equal(openedPaths.includes("a.txt"), false, "reverted file should no longer be opened");
      assert.ok(openedPaths.includes("b.txt"), "untargeted file should stay opened");
    } finally {
      r.destroy();
    }
  });

  it("reverts a repo-relative path when vdiff was launched from a subdirectory", async () => {
    const r = new TestRepo({ seed: [["sub/a.txt", "a\n", "init"]] });
    try {
      await r.open("edit", ["sub/a.txt"], { content: "A\n" });
      const sub = path.join(r.cwd, "sub");
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: sub } });

      await handleVdiffAction(ctx, { action: "revert", files: ["sub/a.txt"] }, async () => []);

      assert.equal(fs.readFileSync(path.join(sub, "a.txt"), "utf8"), "a\n", "record paths are repo-relative and must resolve against the repo root");
    } finally {
      r.destroy();
    }
  });

  it("assigns and chunks repo-relative paths when vdiff was launched from a subdirectory", async () => {
    const r = new TestRepo({ seed: [["sub/a.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      await r.open("edit", ["sub/a.txt"], { content: "1\nB\n3\n4\n5\n" });
      const sub = path.join(r.cwd, "sub");
      const target = await r.newCl("target");
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: sub } });

      await handleVdiffAction(ctx, { action: "assign", cl: target, files: ["sub/a.txt"] }, async () => []);
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.ok(
        opened.data.changelists.find((c) => c.cl === target)?.files.some((f) => f.path === "sub/a.txt"),
        "assign must resolve record paths against the repo root",
      );

      const chunkCl = await r.newCl("chunk-target");
      await handleVdiffAction(ctx, { action: "chunk", cl: chunkCl, file: "sub/a.txt", line: 2 }, async () => []);
      const afterChunk = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.ok(
        afterChunk.data.changelists.find((c) => c.cl === chunkCl)?.files.some((f) => f.path === "sub/a.txt"),
        "chunk must resolve record paths against the repo root",
      );
    } finally {
      r.destroy();
    }
  });

  it("releases chunk ownership when a vdiff assign action moves a file out of a non-empty CL", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "x\n2\n3\n2\n5\n", "init"],
        ["b.txt", "b\n", "init"],
      ],
    });
    try {
      const source = await r.newCl("source");
      await r.open("edit", ["a.txt"], { cl: source, content: "x\nB\n3\n2\n5\n" });
      await r.open("edit", ["b.txt"], { cl: source, content: "B\n" });
      assert.equal((await r.runSd(["chunk", "-c", source, "a.txt:2-2"])).status, 0);
      const target = await r.newCl("target");
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });

      await handleVdiffAction(ctx, { action: "assign", cl: target, files: ["a.txt"] }, async () => []);

      const pending = r.readPending();
      const moved = pending.changelists[target]?.files.find((f) => f.workspacePath.endsWith(`${path.sep}a.txt`));
      assert.ok(moved, "moved file should be recorded in the target CL");
      assert.deepEqual(
        pending.chunkOwnership?.[moved.depotPath] ?? [],
        [],
        "moving a file out of a CL must release that CL's chunk ownership for the file",
      );
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.ok(
        opened.data.changelists.find((c) => c.cl === source)?.files.some((f) => f.path === "b.txt"),
        "source CL should remain alive with its other file",
      );
    } finally {
      r.destroy();
    }
  });

  it("writes a self-contained visual diff surface with embedded bundle data", async () => {
    const r = new TestRepo({
      seed: [
        ["src/app.ts", "const alpha = 1;\nconst beta = 2;\nconst gamma = 3;\nconst delta = 4;\nexport const done = true;\n", "seed"],
        ["src/old.ts", "export const oldValue = true;\n", "old seed"],
      ],
    });
    try {
      await r.open("edit", ["src/app.ts"], { content: "const alpha = 1;\nconst beta = 20;\nconst gamma = 3;\nconst delta = 40;\nexport const done = true;\n" });
      await r.open("add", ["src/new.ts"], { content: "export const newValue = true;\n" });
      await r.open("delete", ["src/old.ts"]);
      const cl = await r.newCl("side");
      const assign = await r.runSd(["chunk", "-c", cl, "src/app.ts:4-4"]);
      assert.equal(assign.status, 0, assign.stderr);

      const outFile = path.join(r.cwd, "vdiff.html");
      const out = await r.runSdRaw(["vdiff", "-o", outFile]);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: Array<JsonObject> }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: Array<JsonObject> };
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "vdiff");
      assert.equal(payload.data[0].path, "vdiff.html");
      assert.equal(payload.data[0].mode, undefined);

      const html = fs.readFileSync(outFile, "utf8");
      assertClientScriptsParse(html);
      assertClientBootOrder(html);
      assert.match(html, /<title>sd vdiff<\/title>/);
      assert.match(html, /rel="icon" href="data:image\/svg\+xml;base64,/);
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /Files/);
      assert.match(html, /data-cl-file/);
      assert.match(html, /data-cl-name/);
      assert.match(html, /data-file-action/);
      assert.match(html, /act-add/);
      assert.match(html, /act-edit/);
      assert.match(html, /act-delete/);
      assert.match(html, /data-file-pane/);
      assert.match(html, /data-refresh-data/);
      assert.match(html, /refreshData/);
      assert.match(html, /data-file-edit-lock/);
      assert.match(html, /data-edit-state="locked"/);
      assert.match(html, /contenteditable/);
      assert.match(html, /data-context-menu/);
      assert.match(html, /data-elided-context/);
      assert.match(html, /data-elision-marker/);
      assert.match(html, /parseDiffRows/);
      assert.match(html, /Revert file/);
      assert.match(html, /run:function\(\)\{revertFiles\(/);
      assert.match(html, /revertFiles\(revertPaths,revertCommand\(fileCl,revertPaths\)\)/);
      assert.match(html, /executeAction\(\{action:'revert',files:paths\}\)/);
      assert.match(html, /Submit changelist/);
      assert.match(html, /Revert changelist/);
      assert.match(html, /revertCommand/);
      assert.match(html, /submitCl/);
      assert.match(html, /revertCl/);
      assert.match(html, /sd submit -c/);
      assert.match(html, /sd revert -a -c/);
      assert.match(html, /Move to CL/);
      assert.match(html, /has-submenu/);
      assert.match(html, /submenu/);
      assert.match(html, /New\u2026/);
      assert.match(html, /liveActionUrl/);
      assert.match(html, /sd assign -c/);
      assert.match(html, /sd chunk -c/);
      assert.match(html, /sd chunk -d/);
      assert.match(html, /data-work-line/);
      assert.match(html, /data-view-mode="unified"/);
      assert.match(html, /data-view-mode="split"/);
      assert.match(html, /split-grid/);
      assert.match(html, /data-language/);
      assert.match(html, /typescript/);
      assert.match(html, /tok-keyword/);
      assert.match(html, /data-syntax-token/);
      assert.doesNotMatch(html, />Chunks</);
      assert.doesNotMatch(html, /Move chunk/);
      assert.doesNotMatch(html, /Revert chunk/);
      assert.match(html, /"kind":"meta"/);
      assert.match(html, /"kind":"file"/);
      assert.match(html, /"kind":"chunk"/);
      assert.match(html, /"action":"add"/);
      assert.match(html, /"action":"edit"/);
      assert.match(html, /"action":"delete"/);
      assert.match(html, /"cl":"default"/);
      assert.match(html, new RegExp(`"cl":"${cl}"`));
    } finally {
      r.destroy();
    }
  });

  it("writes perf spans that enclose the awaited HTML bundle work", async () => {
    const r = new TestRepo({
      seed: [["src/app.ts", "const alpha = 1;\nconst beta = 2;\n", "seed"]],
    });
    try {
      await r.open("edit", ["src/app.ts"], { content: "const alpha = 1;\nconst beta = 20;\n" });
      const outFile = path.join(r.cwd, "vdiff.html");
      const out = await r.runSdRaw(["vdiff", "-o", outFile, "-z"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const perf = readSinglePerfReport(r.cwd);
      const spans = getPerfSpans(perf);
      const boot = spans.find((span) => span.name === "boot");
      const bundle = spans.find((span) => span.name === "bundle");
      assert.ok(boot, "boot span is recorded");
      assert.ok(bundle, "bundle span is recorded");
      if (!boot || !bundle) {
        throw new Error("expected boot and bundle perf spans");
      }
      const bootStartMs = assertNumber(boot.startMs, "boot startMs");
      const bootEndMs = assertNumber(boot.endMs, "boot endMs");
      const bootDurationMs = assertNumber(boot.durationMs, "boot durationMs");
      const bundleStartMs = assertNumber(bundle.startMs, "bundle startMs");
      const bundleEndMs = assertNumber(bundle.endMs, "bundle endMs");
      const bundleDurationMs = assertNumber(bundle.durationMs, "bundle durationMs");
      assert.ok(bootStartMs <= bundleStartMs, "boot starts before bundle work");
      assert.ok(bootEndMs >= bundleEndMs, "boot stays open until bundle work completes");
      assert.ok(bootDurationMs >= bundleDurationMs, "boot duration includes bundle duration");
 
      const nestedSpanNames = [
        "runtime:build-context",
        "runtime:command",
        "vdiff:get-bundle",
        "vdiff:diff-result-set",
        "vdiff:merge-records",
        "vdiff:enrich-meta",
        "vdiff:resolve-content-references",
        "vdiff:html-write",
      ];
      for (const name of nestedSpanNames) {
        const span = spans.find((candidate) => candidate.name === name);
        assert.ok(span, `perf report includes nested span "${name}"`);
        if (!span) {
          continue;
        }
        assertSpanMetadata(span, name);
        assertSpanEnclosed(span, boot, name);
      }
    } finally {
      r.destroy();
    }
  });

  it("renders standalone HTML from pending records with canonical full-content fields", async () => {
    const r = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const cl = await r.newCl("pending content");
      const edit = await r.open("edit", ["f.txt"], { cl, content: "after\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const diff = await r.runSdRaw(["diff", "-c", cl]);
      assert.equal(diff.status, 0, diff.stderr);

      const outFile = path.join(r.cwd, "pending-vdiff.html");
      const out = await runCliInProcess(r.cwd, ["vdiff", "-i", "-o", outFile], r.home, diff.stdout);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /oldContent/);
      assert.match(html, /newContent/);
      assert.match(html, /before/);
      assert.match(html, /after/);
      assert.match(html, /data-file-edit-lock/);
      assert.match(html, /contenteditable/);
      assert.match(html, /Revert file/);
      assert.match(html, /Submit changelist/);
    } finally {
      r.destroy();
    }
  });

  it("renders standalone HTML for committed bundles as read-only canonical records", async () => {
    const r = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const cl = await r.newCl("committed content");
      const edit = await r.open("edit", ["f.txt"], { cl, content: "after\n" });
      assert.equal(edit.status, 0, edit.stderr);
      const submit = await r.runSd(["submit", "-c", cl, "-d", "committed content"]);
      assert.equal(submit.status, 0, submit.stderr);
      const sha = (/* SAFETY: asserted as { data: Array<{ submittedChange: string }> }. */ JSON.parse(submit.stdout) as { data: Array<{ submittedChange: string }> }).data[0].submittedChange;

      const outFile = path.join(r.cwd, "committed-vdiff.html");
      const out = await r.runSdRaw(["vdiff", "-c", sha, "-o", outFile]);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /oldContent/);
      assert.match(html, /newContent/);
      assert.match(html, /"kind":"meta"/);
      assert.match(html, /"kind":"file"/);
      assert.match(html, /"readOnly":true/);
      assert.match(html, /data-file-edit-lock/);
      assert.match(html, /before/);
      assert.match(html, /after/);
    } finally {
      r.destroy();
    }
  });

  it("writes perf spans for stream preview bundle work", async () => {
    const r = new TestRepo({ seed: [["f.txt", "before\n", "seed"]] });
    try {
      const cl = await r.newCl("stream content");
      const edit = await r.open("edit", ["f.txt"], { cl, content: "after\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const outFile = path.join(r.cwd, "stream-vdiff.html");
      const out = await r.runSdRaw(["vdiff", "-s", ".", "-o", outFile, "-z"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const perf = readSinglePerfReport(r.cwd);
      const spans = getPerfSpans(perf);
      const streamPreview = spans.find((span) => span.name === "vdiff:stream-preview");
      assert.ok(streamPreview, 'perf report includes stream preview span "vdiff:stream-preview"');
      if (!streamPreview) {
        throw new Error("expected stream preview perf span");
      }
      assertSpanMetadata(streamPreview, "vdiff:stream-preview");
      const stream = spans.find((span) => span.name === "stream");
      const boot = spans.find((span) => span.name === "boot");
      assertSpanEnclosed(streamPreview, stream ?? boot, "vdiff:stream-preview");

      const expectedStreamPreviewSubspans = [
        "vdiff:stream-preview:resolve-stream-name",
        "vdiff:stream-preview:resolve-tip",
        "vdiff:stream-preview:resolve-base",
        "vdiff:stream-preview:resolve-target",
        "vdiff:stream-preview:enumerate-history",
        "vdiff:history:name-status",
        "vdiff:history:read-old-blobs",
        "vdiff:history:read-new-blobs",
        "vdiff:history:build-items",
        "vdiff:stream-preview:overlay-check",
        "vdiff:stream-preview:overlay-pending",
        "vdiff:stream-preview:sort-targets",
        "vdiff:stream-preview:render-targets",
        "vdiff:render-targets:setup",
        "vdiff:render-targets:text-diff",
        "vdiff:render-targets:chunk-only",
        "vdiff:render-targets:count-lines",
        "vdiff:render-targets:content-fields",
      ];
      for (const name of expectedStreamPreviewSubspans) {
        const span = spans.find((candidate) => candidate.name === name);
        assert.ok(span, `perf report includes stream-preview subspan "${name}"`);
        if (!span) {
          continue;
        }
        assertSpanMetadata(span, name);
        assertSpanEnclosed(span, streamPreview, name);
      }
  
      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /oldContent/);
      assert.match(html, /newContent/);
      assert.match(html, /"readOnly":true/);
      assert.match(html, /"previewKind":"stream"/);
      assert.match(html, /data-file-edit-lock/);
      assert.match(html, /before/);
      assert.match(html, /after/);
    } finally {
      r.destroy();
    }
  });

  it("documents the app-window launcher and server-only switch", async () => {
    const out = await runCliInProcess(here, ["schema"], os.homedir());
    assert.equal(out.status, 0, out.stderr || out.stdout);
    assert.match(out.stdout, /-w/);
    assert.doesNotMatch(out.stdout, /--no-open/);
  });

  it("renders captured sd diff JSON without a checkout or workspace", async () => {
    const r = new TestRepo({ seed: [["f.txt", "a\nb\nc\nd\ne\n", "seed"]] });
    const offlineDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-offline-")));
    try {
      await r.open("edit", ["f.txt"], { content: "a\nB\nc\nD\ne\n" });
      const captured = await r.runSdRaw(["diff"]);
      assert.equal(captured.status, 0, captured.stderr);

      const diffFile = path.join(offlineDir, "diff.json");
      const outFile = path.join(offlineDir, "offline.html");
      fs.writeFileSync(diffFile, captured.stdout);

      const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: Array<JsonObject> }. */ JSON.parse(fs.readFileSync(diffFile, "utf8")) as { ok: boolean; command: string; data: Array<JsonObject> };
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "diff");
      fs.writeFileSync(outFile, renderVdiffHtml(resolveContentReferences(payload.data)), "utf8");

      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /Files/);
      assert.match(html, /"kind":"file"/);
      assert.match(html, /"kind":"chunk"/);
    } finally {
      r.destroy();
      fs.rmSync(offlineDir, { recursive: true, force: true });
    }
  });

  it("renders captured sd diff JSON from stdin", async () => {
    const r = new TestRepo({ seed: [["f.txt", "a\nb\nc\n", "seed"]] });
    const offlineDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-stdin-")));
    try {
      await r.open("edit", ["f.txt"], { content: "a\nB\nc\n" });
      const captured = await r.runSdRaw(["diff"]);
      assert.equal(captured.status, 0, captured.stderr);

      const outFile = path.join(offlineDir, "stdin.html");
      const out = await runCliInProcess(offlineDir, ["vdiff", "-i", "-o", outFile], os.homedir(), captured.stdout);
      assert.equal(out.status, 0, out.stderr || out.stdout);

      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /Files/);
      assert.match(html, /"kind":"file"/);
    } finally {
      r.destroy();
      fs.rmSync(offlineDir, { recursive: true, force: true });
    }
  });

  it("vdiff positional target falls back to commit preview", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      await initializeOrAdopt(r.cwd);
      const head = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const outFile = path.join(r.cwd, "vdiff-commit.html");
      const out = await runCliInProcess(r.cwd, ["vdiff", head, "-o", outFile], r.home);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /Resolved source/i);
      assert.match(html, /commit: /i);
      assert.match(html, /base/i);
    } finally {
      r.destroy();
    }
  });

  it("vdiff ... history mode is rejected with -o (live-serve only)", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const outFile = path.join(r.cwd, "vdiff-ellipsis.html");
      fs.rmSync(outFile, { force: true });
      const out = await runCliInProcess(r.cwd, ["vdiff", "...", "-o", outFile], r.home);
      assert.notEqual(out.status, 0, "history mode cannot be exported as a static -o artifact");
      assert.match(out.stderr || out.stdout, /\.\.\./);
      assert.match(out.stderr || out.stdout, /-o/i);
      assert.match(out.stderr || out.stdout, /live-serve only/i);
      assert.equal(fs.existsSync(outFile), false, "history mode should not generate HTML output");
    } finally {
      r.destroy();
    }
  });

  it("vdiff rejects multiple source selectors covering target with -s, -c, -i, and -p", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const stdinContent = JSON.stringify({ ok: true, command: "diff", data: [] });
      const diffFile = path.join(r.cwd, "from-diff.json");
      fs.writeFileSync(diffFile, "{}\n");
      const cases = [
        ["vdiff", ".", "-s", "."],
        ["vdiff", "HEAD", "-c", "HEAD~1"],
        ["vdiff", "...", "-c", "HEAD"],
        ["vdiff", "...", "-s", "."],
        ["vdiff", "-s", ".", "-c", "HEAD"],
        ["vdiff", ".", "-i", "-o", path.join(r.cwd, "stdin-conflict.html")],
        ["vdiff", ".", "-p", diffFile, "-o", path.join(r.cwd, "from-diff-conflict.html")],
      ];
      for (const args of cases) {
        const out = await runCliInProcess(
          r.cwd,
          args,
          r.home,
          args.includes("-i") ? stdinContent : undefined,
        );
        assert.notEqual(out.status, 0, `${args.join(" ")} should be rejected`);
        assert.match(out.stderr || out.stdout, /source selector conflict/i);
      }
    } finally {
      r.destroy();
    }
  });

  it("preserves the sd diff hint when captured JSON has the wrong envelope", async () => {
    const offlineDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-bad-diff-")));
    try {
      const diffFile = path.join(offlineDir, "not-diff.json");
      fs.writeFileSync(diffFile, JSON.stringify({ ok: true, command: "status", data: [] }));

      const out = await runCliInProcess(offlineDir, ["vdiff", "-p", diffFile, "-o", "out.html"], os.homedir());
      assert.equal(out.status, 1);
      const payload = /* SAFETY: asserted as { ok: boolean; error: string; hint?: string }. */ JSON.parse(out.stdout) as { ok: boolean; error: string; hint?: string };
      assert.equal(payload.ok, false);
      assert.match(payload.error, /is not sd diff JSON output/);
      assert.equal(payload.hint, "Capture one with: sd diff > diff.json");
    } finally {
      fs.rmSync(offlineDir, { recursive: true, force: true });
    }
  });

  it("serves a live localhost surface with actions", { timeout: 10_000 }, async () => {
    let records: VdiffRecord[] = [
      { kind: "meta", head: "abc123" },
      { kind: "file", path: "f.txt", action: "edit", cl: "default", oldPath: "f.txt", newPath: "f.txt", format: "unified", additions: 1, deletions: 1, oldContent: "a\nb\n", newContent: "a\nB\n" },
      { kind: "file", path: "g.txt", action: "edit", cl: "visual-revert", oldPath: "g.txt", newPath: "g.txt", format: "unified", additions: 1, deletions: 1, oldContent: "one\ntwo\n", newContent: "one\nTWO\n" },
    ];
    const server = await startVdiffServer(
      () => records,
      async (action) => {
        assert.ok(isActionRecord(action));
        if (action.action === "chunk") {
          const cl = String(action.cl);
          records = records.filter((record) => !(record.kind === "file" && record.path === "f.txt" && record.cl === "chunk-move"));
          if (cl !== "default") {
            records.push({ kind: "file", path: "f.txt", action: "edit", cl, oldPath: "f.txt", newPath: "f.txt", format: "unified", additions: 1, deletions: 1, oldContent: "a\nb\n", newContent: "a\nB\n" });
          }
        } else if (action.action === "assign") {
          const cl = String(action.cl);
          const files = Array.isArray(action.files) ? action.files.map(String) : [];
          for (const file of files) {
            records = records.filter((record) => !(record.kind === "file" && record.path === file));
            records.push(fileRecord(file, cl));
          }
        } else if (action.action === "revertCl") {
          const cl = String(action.cl);
          records = records.filter((record) => record.cl !== cl);
        } else if (action.action === "submitCl") {
          const cl = String(action.cl);
          records = records.filter((record) => record.cl !== cl);
        }
        return records;
      },
    );
    try {
      const url = server.url;
      assert.match(url, /^http:\/\/127\.0\.0\.1:\d+\/\?token=[a-f0-9]{32,}$/);

      const response = await fetch(url);
      assert.equal(response.status, 200);
      const html = await response.text();
      assert.match(html, /<title>sd vdiff<\/title>/);
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /oldContent/);
      assert.match(html, /newContent/);

      const actionUrl = new URL(url);
      actionUrl.pathname = "/action";
      const chunkCl = "chunk-move";
      const chunkActionResponse = await fetch(actionUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "chunk", cl: chunkCl, file: "f.txt", line: 2 }),
      });
      assert.equal(chunkActionResponse.status, 200);
      const chunkActionPayload = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await chunkActionResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(chunkActionPayload.ok, true);
      assert.ok(chunkActionPayload.data.some((record) => record.kind === "file" && record.path === "f.txt" && record.cl === chunkCl));

      const defaultChunkResponse = await fetch(actionUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "chunk", cl: "default", file: "f.txt", line: 2 }),
      });
      assert.equal(defaultChunkResponse.status, 200);
      const defaultChunkPayload = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await defaultChunkResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(defaultChunkPayload.ok, true);
      assert.ok(!defaultChunkPayload.data.some((record) => record.kind === "file" && record.path === "f.txt" && record.cl === chunkCl));

      const cl = "visual-move";
      const actionResponse = await fetch(actionUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "assign", cl, files: ["f.txt"] }),
      });
      assert.equal(actionResponse.status, 200);
      const actionPayload = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await actionResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(actionPayload.ok, true);
      assert.ok(actionPayload.data.some((record) => record.kind === "file" && record.path === "f.txt" && record.cl === cl));

      const defaultFileResponse = await fetch(actionUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "assign", cl: "default", files: ["f.txt"] }),
      });
      assert.equal(defaultFileResponse.status, 200);
      const defaultFilePayload = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await defaultFileResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(defaultFilePayload.ok, true);
      assert.ok(defaultFilePayload.data.some((record) => record.kind === "file" && record.path === "f.txt" && record.cl === "default"));

      const revertCl = "visual-revert";
      const moveRevertFileResponse = await fetch(actionUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "assign", cl: revertCl, files: ["g.txt"] }),
      });
      assert.equal(moveRevertFileResponse.status, 200);
      const moveRevertFilePayload = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await moveRevertFileResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(moveRevertFilePayload.ok, true);
      assert.ok(moveRevertFilePayload.data.some((record) => record.kind === "file" && record.path === "g.txt" && record.cl === revertCl));

      const revertClResponse = await fetch(actionUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "revertCl", cl: revertCl }),
      });
      assert.equal(revertClResponse.status, 200);
      const revertClPayload = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await revertClResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(revertClPayload.ok, true);
      assert.ok(!revertClPayload.data.some((record) => record.kind === "file" && record.path === "g.txt"));

      const dataUrl = new URL(url);
      dataUrl.pathname = "/data";
      const dataResponse = await fetch(dataUrl);
      assert.equal(dataResponse.status, 200);
      const live = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await dataResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(live.ok, true);
      assert.ok(live.data.some((record) => record.kind === "file" && record.path === "f.txt" && record.cl === "default"));

      const submitClResponse = await fetch(actionUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action: "submitCl", cl: "default" }),
      });
      assert.equal(submitClResponse.status, 200);
      const submitClPayload = /* SAFETY: asserted as { ok: boolean; data: Array<JsonObject> }. */ await submitClResponse.json() as { ok: boolean; data: Array<JsonObject> };
      assert.equal(submitClPayload.ok, true);
      assert.ok(!submitClPayload.data.some((record) => record.kind === "file" && record.path === "f.txt"));
    } finally {
      await server.close();
    }
  });

});

describe("vdiff history pane (source browser)", () => {
  const manifest: VdiffRecord[] = [
    { kind: "meta", head: "HEAD" },
    { kind: "file", path: "src/alpha.ts", cl: "default", action: "edit" },
  ];
  const renderHistory = (): string => renderVdiffHtml(manifest, undefined, { historyMode: true });
  const renderLive = (): string => renderVdiffHtml(manifest, undefined, { live: true });

  it("gives every live viewer a collapsible files pane without a History pane when not in history mode", () => {
    const html = renderLive();
    // The files column, rail, and gutter are present so plain `sd vdiff`
    // collapses its changelist pane, but no History pane or history gutter.
    assert.match(html, /id="col-files"/, "files column wrapper present on a live viewer");
    assert.match(html, /id="files-rail"/, "files collapse rail present on a live viewer");
    assert.match(html, /data-vdiff-gutter="files"/, "files collapse gutter present on a live viewer");
    assert.doesNotMatch(html, /data-vdiff-history-pane/, "no History pane without history mode");
    assert.doesNotMatch(html, /data-vdiff-gutter="history"/, "no history gutter without history mode");
    assert.doesNotMatch(html, /class="history-mode"/, "live two-pane body is not in history-mode layout");
  });

  it("live viewer signals /shutdown on window teardown", () => {
    const html = renderLive();
    assert.match(html, /addEventListener\((?:'|")pagehide(?:'|")/, "live HTML registers a pagehide teardown handler");
    assert.match(html, /(?:'|")\/shutdown(?:'|")/, "live HTML targets the /shutdown route on teardown");
    assert.doesNotMatch(html, /document\.hidden\)\s*signalShutdown/, "backgrounding the window (visibilitychange to hidden) must not shut the server down; only pagehide triggers shutdown");

    const staticHtml = renderVdiffHtml(manifest);
    assert.doesNotMatch(staticHtml, /(?:'|")\/shutdown(?:'|")/, "static HTML does not wire shutdown teardown");
  });

  it("omits the History pane and gutters from the static -o export (no live server)", () => {
    const html = renderVdiffHtml(manifest);
    assert.doesNotMatch(html, /data-vdiff-history-pane/, "no history pane in a static snapshot");
    assert.doesNotMatch(html, /data-vdiff-gutter/, "no collapse gutters in a static snapshot");
    assert.doesNotMatch(html, /class="history-mode"/, "static body is not in history-mode layout");
  });

  it("renders a History pane column that lists sources fetched from /sources", () => {
    const html = renderHistory();
    assert.match(html, /data-vdiff-history-pane/, "history pane column is present");
    assert.match(html, /data-vdiff-history-list/, "history list container is present");
    assert.match(html, /liveSourcesUrl/, "client wires a /sources url");
    assert.match(html, /'\/sources'/, "client fetches the /sources endpoint");
    assert.match(html, /function loadSources/, "client loads the source list");
  });

  it("renders each history row with its index, short SHA, date, author, and description", () => {
    const html = renderHistory();
    assert.match(html, /function renderSourceList/, "history rows are rendered from the source list");
    assert.match(html, /'#'\+idx\+/, "each row is prefixed with its history index");
    assert.match(html, /src\.label/, "each row shows the commit description");
    assert.match(html, /src\.date/, "each row shows the commit date");
    assert.match(html, /src\.user/, "each row shows the commit author");
    assert.match(html, /slice\(0,10\)/, "each row shows the short commit id");
  });

  it("swaps the diff on source selection through setData with a stale-response guard", () => {
    const html = renderHistory();
    assert.match(html, /function selectSource/, "client has a source selection handler");
    assert.match(html, /liveSourceUrl/, "client wires a /source url");
    assert.match(html, /'\/source'/, "client fetches the per-source endpoint");
    assert.match(html, /sourceGen/, "client tracks a generation token for source swaps");
    assert.match(html, /gen!==sourceGen/, "a stale/older source response is ignored");
    assert.match(
      html,
      /function selectSource[\s\S]*?setData\([\s\S]*?preserveActive:false/,
      "selecting a source swaps the diff via setData without preserving the active file",
    );
  });

  it("keeps the working-tree diff on load and does not auto-select a source", () => {
    const html = renderHistory();
    // loadInitial still hydrates /data; source selection is user-driven only.
    assert.match(html, /function loadInitial/, "initial working-tree load stays intact");
    assert.doesNotMatch(html, /loadSources\(\)[\s\S]{0,40}selectSource\(/, "sources are not auto-selected on load");
  });

  it("renders collapsible gutters and a rail for each side pane", () => {
    const html = renderHistory();
    assert.match(html, /data-vdiff-gutter="history"/, "history pane has a collapse gutter");
    assert.match(html, /data-vdiff-gutter="files"/, "files pane has a collapse gutter");
    assert.match(html, /id="hist-rail"/, "history collapsed rail present");
    assert.match(html, /id="files-rail"/, "files collapsed rail present");
    assert.match(html, /function bindGutter/, "gutter click/drag handler present");
    assert.match(html, /hist-collapsed/, "history collapse class wired");
    assert.match(html, /files-collapsed/, "files collapse class wired");
    assert.match(html, /DRAG_THRESH/, "drag threshold separates click-collapse from drag-resize");
    // When a pane is collapsed its gutter bar is removed so the full-width rail
    // is the only expand target, instead of a dead collapse strip beside it.
    assert.match(
      html,
      /body\.hist-collapsed #hist-gutter,body\.files-collapsed #files-gutter\{display:none\}/,
      "the collapse gutter bar is hidden while its pane is collapsed",
    );
    assert.match(
      html,
      /body\.hist-collapsed #col-history,body\.files-collapsed #col-files\{padding-right:0\}/,
      "the collapsed column drops its gutter padding so the rail fills the rail width",
    );
    // The layout save must survive the window closing right after a toggle, or
    // the last collapse/expand is dropped and does not persist to the next launch.
    assert.match(html, /navigator\.sendBeacon/, "layout save uses sendBeacon so it survives window teardown");
    assert.match(html, /keepalive:true/, "the fetch fallback keeps the layout POST alive during teardown");
  });

  it("persists layout through the /layout endpoint, not localStorage", () => {
    const html = renderHistory();
    assert.match(html, /liveLayoutUrl/, "client wires a /layout url");
    assert.match(html, /'\/layout'/, "client uses the /layout endpoint");
    assert.doesNotMatch(html, /localStorage/, "shipped viewer does not use localStorage for layout");
  });

  it("shows explicit loading and error states for source selection", () => {
    const html = renderHistory();
    assert.match(html, /function showSourceLoading/, "loading state renderer present");
    assert.match(html, /function showSourceError/, "error state renderer present");
    assert.match(html, /data-source-state="error"/, "error state marks the pane");
    assert.match(html, /function selectSource[\s\S]*?showSourceLoading\(/, "selection shows a loading state");
    assert.match(html, /function selectSource[\s\S]*?showSourceError\(/, "a failed source fetch renders an error state");
  });
});

function isActionRecord<TUnparsed>(value: TUnparsed): value is { action?: unknown; cl?: unknown; files?: unknown } {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

function fileRecord(file: string, cl: string): VdiffRecord {
  if (file === "g.txt") {
    return { kind: "file", path: "g.txt", action: "edit", cl, oldPath: "g.txt", newPath: "g.txt", format: "unified", additions: 1, deletions: 1, oldContent: "one\ntwo\n", newContent: "one\nTWO\n" };
  }
  return { kind: "file", path: "f.txt", action: "edit", cl, oldPath: "f.txt", newPath: "f.txt", format: "unified", additions: 1, deletions: 1, oldContent: "a\nb\n", newContent: "a\nB\n" };
}

function assertClientScriptsParse(html: string): void {
  const scripts = [...html.matchAll(/<script(?![^>]*type="application\/json")[^>]*>([\s\S]*?)<\/script>/g)].map((match) => match[1]);
  assert.ok(scripts.length > 0, "expected at least one executable client script");
}

function assertClientBootOrder(html: string): void {
  const langMap = html.indexOf("var LANG_MAP=");
  const syntaxRegex = html.indexOf("var KW_RE=");
  const initialRender = html.indexOf("setData(JSON.parse");
  assert.ok(langMap >= 0, "expected language map initialization");
  assert.ok(syntaxRegex >= 0, "expected syntax regex initialization");
  assert.ok(initialRender >= 0, "expected initial file render");
  assert.ok(langMap < initialRender, "language detection must be initialized before the first file render");
  assert.ok(syntaxRegex < initialRender, "syntax highlighting must be initialized before the first file render");
}
