import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import vm from "node:vm";
import ts from "typescript";

const manifest = JSON.parse(
  fs.readFileSync(new URL("../package.json", import.meta.url), "utf8"),
);
const extensionSource = fs.readFileSync(new URL("../src/extension.ts", import.meta.url), "utf8");
const sodaCoreSource = fs.readFileSync(new URL("../src/sodaCore.ts", import.meta.url), "utf8");
const activityIconSvg = fs.readFileSync(new URL("../media/activity-icon.svg", import.meta.url), "utf8");
const extensionIconPng = fs.readFileSync(new URL("../media/icon.png", import.meta.url));

function loadSodaCore() {
  const compiled = ts.transpileModule(sodaCoreSource, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022,
    },
  }).outputText;
  const module = { exports: {} };
  const context = vm.createContext({
    module,
    exports: module.exports,
    setTimeout,
    clearTimeout,
  });
  vm.runInContext(compiled, context);
  return module.exports;
}

const core = loadSodaCore();

test("SCM menus are scoped to Soda providers and do not leak onto Git", () => {
  const scmTitle = manifest.contributes?.menus?.["scm/title"] ?? [];
  const scmResource = manifest.contributes?.menus?.["scm/resourceState/context"] ?? [];
  assert.ok(scmTitle.length > 0);
  assert.ok(scmResource.length > 0);
  for (const entry of [...scmTitle, ...scmResource]) {
    assert.match(
      entry.when ?? "",
      /scmProvider\s*=~\s*\/\^soda\\\.\//,
      `menu entry ${entry.command} must scope to Soda SCM providers`,
    );
  }
});

test("Changelists tree file contextValue matches view/item/context menu regex", () => {
  const fileMenus = (manifest.contributes?.menus?.["view/item/context"] ?? []).filter((entry) =>
    (entry.when ?? "").includes("soda\\.file"),
  );
  assert.ok(fileMenus.length >= 3, "expected file context menu entries in package.json");
  assert.match(
    extensionSource,
    /item\.contextValue\s*=\s*`soda\.file\.\$\{element\.record\.action\}`/,
    "file tree item contextValue must use soda.file.<action> to match package.json when clauses",
  );
});

test("right-click file and changelist menus include revert file, open file, copy path, vdiff, and delete changelist", () => {
  const commands = new Set((manifest.contributes?.commands ?? []).map((entry) => entry.command));
  for (const required of [
    "soda.revertFile",
    "soda.openFile",
    "soda.copyRelativePath",
    "soda.openVdiff",
    "soda.deleteChangelist",
  ]) {
    assert.ok(commands.has(required), `package.json must contribute command ${required}`);
  }

  const menus = manifest.contributes?.menus ?? {};
  const scmResource = menus["scm/resourceState/context"] ?? [];
  assert.ok(
    scmResource.some((entry) => entry.command === "soda.revertFile"),
    "scm/resourceState/context must include soda.revertFile",
  );
  assert.ok(
    !scmResource.some((entry) => entry.command === "soda.revertChangelist"),
    "scm/resourceState/context should revert the clicked file, not the whole changelist",
  );

  const scmGroups = menus["scm/resourceGroup/context"] ?? [];
  assert.ok(scmGroups.length >= 4, "scm/resourceGroup/context must expose changelist right-click actions");
  for (const entry of scmGroups) {
    assert.match(entry.when ?? "", /scmProvider\s*=~\s*\/\^soda\\\.\//);
  }
  assert.ok(scmGroups.some((entry) => entry.command === "soda.submitChangelist"));
  assert.ok(scmGroups.some((entry) => entry.command === "soda.revertChangelist"));
  assert.ok(scmGroups.some((entry) => entry.command === "soda.openVdiff"));
  assert.ok(scmGroups.some((entry) => entry.command === "soda.deleteChangelist"));

  const viewItem = menus["view/item/context"] ?? [];
  const isContextGroup = (entry) => typeof entry.group === "string" && !entry.group.startsWith("inline");
  assert.ok(
    viewItem.some((entry) => entry.command === "soda.revertFile" && isContextGroup(entry)),
    "Changelists tree file right-click menu must include soda.revertFile",
  );
  assert.ok(
    viewItem.some((entry) => entry.command === "soda.openFile" && isContextGroup(entry)),
    "Changelists tree file right-click menu must include soda.openFile",
  );
  assert.ok(
    viewItem.some((entry) => entry.command === "soda.copyRelativePath" && isContextGroup(entry)),
    "Changelists tree file right-click menu must include soda.copyRelativePath",
  );
  assert.ok(
    viewItem.some((entry) => entry.command === "soda.revertChangelist" && isContextGroup(entry)),
    "Changelists tree changelist right-click menu must include non-inline soda.revertChangelist",
  );
  assert.ok(
    viewItem.some((entry) => entry.command === "soda.deleteChangelist" && (entry.when ?? "").includes("soda.changelist.named")),
    "Changelists tree must allow deleting named changelists only",
  );

  const editorMenu = menus["editor/context"] ?? [];
  const explorerMenu = menus["explorer/context"] ?? [];
  assert.ok(
    editorMenu.length > 0 && editorMenu.every((entry) => (entry.when ?? "").includes("soda.hasWorkspace")),
    "editor/context entries must be gated on soda.hasWorkspace",
  );
  assert.ok(
    explorerMenu.length > 0 && explorerMenu.every((entry) => (entry.when ?? "").includes("soda.hasWorkspace")),
    "explorer/context entries must be gated on soda.hasWorkspace",
  );
});

test("package.json exposes build script matching docs/DEVELOPMENT.md", () => {
  assert.equal(typeof manifest.scripts?.build, "string");
  assert.ok(manifest.scripts.build.length > 0);
});

test("extension icons match the sd vdiff rounded-square sd badge", () => {
  // Activity bar icon must use the 16x16 viewBox and rx=2.4 rounded square from windows/assets/app.svg,
  // with transparent interior so VS Code mask-image keeps the 'sd' mark legible.
  assert.match(activityIconSvg, /viewBox="0 0 16 16"/);
  assert.match(activityIconSvg, /rx="2\.4"/);
  assert.match(activityIconSvg, /fill="none"/);
  assert.doesNotMatch(activityIconSvg, /viewBox="0 0 300 300"/);

  // Extension icon PNG must be 256x256 (same high-DPI frame as windows/assets/app-dark.ico).
  assert.equal(extensionIconPng.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  const width = extensionIconPng.readUInt32BE(16);
  const height = extensionIconPng.readUInt32BE(20);
  assert.equal(width, 256);
  assert.equal(height, 256);
});

test("isStatusSnapshot validates summary.initialized and summary.snapshotToken", () => {
  const plainGit = {
    summary: { initialized: false, snapshotToken: "abc123" },
    files: [],
  };
  assert.equal(core.isStatusSnapshot(plainGit), true);
  assert.equal(plainGit.summary.initialized, false);
  assert.equal(plainGit.summary.snapshotToken, "abc123");

  const moved = {
    summary: { initialized: true, snapshotToken: "tok-2", branch: "main", stream: "main" },
    files: [{ path: "src/new.ts", oldPath: "src/old.ts", action: "move", cl: "default" }],
  };
  assert.equal(core.isStatusSnapshot(moved), true);
  const diffRecord = core.fileDiffFromStatus(moved.files[0]);
  assert.equal(diffRecord.oldPath, "src/old.ts");
  assert.equal(diffRecord.newPath, "src/new.ts");
});

test("sodaActionDecoration handles move actions", () => {
  const decoration = core.sodaActionDecoration("move");
  assert.equal(decoration.label, "move");
  assert.equal(decoration.icon, "diff-renamed");
  assert.equal(decoration.color, "gitDecoration.renamedResourceForeground");
});

test("formatBinarySummary labels SHA-256 and SHA-1 digests accurately", () => {
  const sha256 = "a".repeat(64);
  const sha1 = "b".repeat(40);
  const summary = core.formatBinarySummary("assets/logo.png", {
    path: "assets/logo.png",
    cl: "default",
    action: "edit",
    type: "binary",
    binary: true,
    schemaVersion: 2,
    base: null,
    post: null,
    baseSize: 100,
    postSize: 200,
    baseSha: sha1,
    postSha: sha256,
  });
  assert.match(summary, /SHA-1: b{40}/);
  assert.match(summary, /SHA-256: a{64}/);
});

test("isChunkRecord accepts sd chunks output and findChunkAt matches Windows casing", () => {
  assert.equal(typeof core.isChunkRecord, "function");
  const chunk = {
    path: "extensions/vscode/src/sodacore.ts",
    index: 0,
    worktreeStart: 10,
    worktreeLines: 4,
    headStart: 10,
    headLines: 2,
    cl: "default",
  };
  assert.equal(core.isChunkRecord(chunk), true);
  assert.equal(
    core.findChunkAt([chunk], "extensions/vscode/src/sodaCore.ts", 12, true),
    chunk,
  );
  assert.equal(
    core.findChunkAt([chunk], "extensions/vscode/src/sodaCore.ts", 12, false),
    undefined,
  );
});

test("formatSdFailure extracts structured error and hint from SdErrorEnvelope", () => {
  assert.equal(typeof core.formatSdFailure, "function");
  const stdout = JSON.stringify({
    ok: false,
    command: "assign",
    schemaVersion: 2,
    timingMs: 5,
    error: "changelist 'bad' is invalid",
    hint: "use lowercase letters",
  });
  assert.equal(
    core.formatSdFailure(stdout, "", 1),
    "changelist 'bad' is invalid (use lowercase letters)",
  );
  assert.equal(core.formatSdFailure("", "spawn failed", 1), "spawn failed");
  assert.equal(core.formatSdFailure("", "", 2), "sd exited with code 2.");
});

test("isPathInsideRoot handles Windows drive and folder casing and rejects sibling prefixes", () => {
  assert.equal(typeof core.isPathInsideRoot, "function");
  assert.equal(
    core.isPathInsideRoot("C:\\Users\\marcusm\\repos\\soda", "c:\\users\\MARCUSM\\repos\\soda\\src\\lib.rs", true),
    true,
  );
  assert.equal(
    core.isPathInsideRoot("C:\\Users\\marcusm\\repos\\soda", "C:\\Users\\marcusm\\repos\\soda-other\\file.rs", true),
    false,
  );
});

test("encodeMaterializedUriPath preserves directory separators while encoding special segments", () => {
  assert.equal(typeof core.encodeMaterializedUriPath, "function");
  const encoded = core.encodeMaterializedUriPath("src/my folder/file#1.ts");
  assert.equal(encoded, "/src/my%20folder/file%231.ts");
  assert.doesNotMatch(encoded, /%2F/i);
});

test("RefreshScheduler coalesces bursts, enforces single-flight, and runs one trailing refresh", async () => {
  assert.equal(typeof core.RefreshScheduler, "function");
  let active = 0;
  let maxConcurrent = 0;
  let calls = 0;
  let releaseFirst;

  const scheduler = new core.RefreshScheduler(async () => {
    calls += 1;
    active += 1;
    maxConcurrent = Math.max(maxConcurrent, active);
    if (calls === 1) {
      await new Promise((resolve) => {
        releaseFirst = resolve;
      });
    }
    active -= 1;
  }, 20);

  // Debounced burst collapses to a single run.
  scheduler.schedule();
  scheduler.schedule();
  scheduler.schedule();
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.equal(calls, 1);

  // Triggers while first run is in-flight coalesce to exactly one trailing run.
  scheduler.schedule();
  const waited = scheduler.runNow();
  scheduler.schedule();
  releaseFirst();
  await waited;

  assert.equal(maxConcurrent, 1);
  assert.equal(calls, 2);
  scheduler.dispose();
});

test("MaterializeCache deduplicates concurrent loads, invalidates, and retries after error", async () => {
  assert.equal(typeof core.MaterializeCache, "function");
  const cache = new core.MaterializeCache(16);
  let loads = 0;
  const loader = async () => {
    loads += 1;
    await new Promise((resolve) => setTimeout(resolve, 10));
    return { path: "a.ts", cl: "default", n: loads };
  };

  // Three simultaneous consumers (openDiff + left URI + right URI) trigger one sd materialize call.
  const [r1, r2, r3] = await Promise.all([
    cache.getOrLoad("default", "a.ts", loader),
    cache.getOrLoad("default", "a.ts", loader),
    cache.getOrLoad("default", "a.ts", loader),
  ]);
  assert.equal(loads, 1);
  assert.deepEqual(r1, r2);
  assert.deepEqual(r2, r3);

  // Invalidation forces a fresh load on next read.
  cache.invalidateAll();
  const r4 = await cache.getOrLoad("default", "a.ts", loader);
  assert.equal(loads, 2);
  assert.equal(r4.n, 2);

  // Failed load is evicted so subsequent call retries.
  let attempts = 0;
  await assert.rejects(
    cache.getOrLoad("default", "fail.ts", async () => {
      attempts += 1;
      throw new Error("boom");
    }),
    /boom/,
  );
  const recovered = await cache.getOrLoad("default", "fail.ts", async () => {
    attempts += 1;
    return { ok: true };
  });
  assert.equal(attempts, 2);
  assert.deepEqual(recovered, { ok: true });
});
