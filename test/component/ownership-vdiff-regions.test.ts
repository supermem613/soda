import { test } from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { runInNewContext } from "node:vm";
import { buildContext } from "../../src/context.js";
import { checkpointChunkViews, resolveCheckpointOwnership } from "../../src/chunks/ownership.js";
import { readTextOwnershipSnapshot } from "../../src/chunks/store.js";
import { handleVdiffAction } from "../../src/commands/vdiff.js";
import { fs } from "../../src/platform/hostFs.js";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import type { VdiffRecord } from "../../src/review/records.js";
import type { JsonValue } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../../src/domain/runtime-type.js";
import { renderVdiffHtml } from "../../src/vdiff/html.js";
import { runInteractiveTdiff } from "../../src/tdiff/interactive.js";
import type { ReviewFrame } from "../../src/tdiff/frame.js";
import type { InteractiveTerminalDriver, TdiffTerminalCommand } from "../../src/tdiff/terminal.js";
import { pendingPath as getPendingPath } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function openDepotPath(repo: TestRepo, file: string): string {
  const opened = Object.values(repo.readPending().changelists).flatMap((cl) => cl.files)
    .find((entry) => entry.workspacePath.endsWith(`${path.sep}${file}`));
  assert.ok(opened, `${file} should be opened`);
  return opened.depotPath;
}

function regionViews(repo: TestRepo, ctx: Awaited<ReturnType<typeof buildContext>>, file = "a.txt") {
  const snapshot = readTextOwnershipSnapshot(ctx, openDepotPath(repo, file));
  return checkpointChunkViews(resolveCheckpointOwnership(snapshot.input));
}

function reviewChunkRecord(
  view: ReturnType<typeof regionViews>[number],
  path: string,
): VdiffRecord {
  const displayRanges: VdiffRecord = {};
  for (const [cl, range] of Object.entries(view.displayRanges)) {
    displayRanges[cl] = {
      worktreeStart: range.worktreeStart,
      worktreeLines: range.worktreeLines,
    };
  }
  const record: VdiffRecord = {
    kind: "chunk",
    path,
    index: view.index,
    worktreeStart: view.worktreeStart,
    worktreeLines: view.worktreeLines,
    headStart: view.headStart,
    headLines: view.headLines,
    regionId: view.regionId,
    regionRef: view.regionRef,
    sourceToken: view.sourceToken,
    displayRanges,
  };
  if (view.status === "resolved") {
    record.status = "resolved";
    record.cl = view.cl;
  } else {
    record.status = "unresolved";
    record.claims = view.claims.map((claim) => ({ id: claim.id, cl: claim.cl }));
  }
  return record;
}

async function moveRegion(
  ctx: Awaited<ReturnType<typeof buildContext>>,
  file: string,
  cl: string,
  region: { regionRef: string; sourceToken: string },
): Promise<void> {
  await handleVdiffAction(ctx, {
    action: "chunk",
    cl,
    file,
    regionRef: region.regionRef,
    sourceToken: region.sourceToken,
  }, async () => []);
}

function reviewRecords(
  repo: TestRepo,
  ctx: Awaited<ReturnType<typeof buildContext>>,
  cl: string,
  oldContent: string,
  newContent: string,
  fileOptions: VdiffRecord = {},
): VdiffRecord[] {
  const views = regionViews(repo, ctx);
  return [
    { kind: "file", path: "a.txt", cl, oldContent, newContent, ...fileOptions },
    ...views.map((view) => reviewChunkRecord(view, "a.txt")),
  ];
}

function decodeReviewAction<TAction>(action: TAction): VdiffRecord {
  const serialized = JSON.stringify(action);
  if (!isRuntimeString(serialized)) {
    throw new Error("review action did not serialize to JSON");
  }
  const decoded = JSON.parse(serialized);
  if (!isReviewJsonObject(decoded)) {
    throw new Error("review action did not decode to a JSON object");
  }
  return decoded;
}

function isReviewJsonObject(value: JsonValue | undefined): value is VdiffRecord {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

function isOwnershipChangedError<TError>(error: TError): boolean {
  return error instanceof Error && "code" in error && error.code === "OWNERSHIP_CHANGED";
}

async function runTerminalActions(
  ctx: Awaited<ReturnType<typeof buildContext>>,
  records: VdiffRecord[],
  commands: TdiffTerminalCommand[],
  prompts: string[],
  beforeCommand?: (command: TdiffTerminalCommand) => void,
): Promise<{ actions: VdiffRecord[]; frames: ReviewFrame[] }> {
  const actions: VdiffRecord[] = [];
  const frames: ReviewFrame[] = [];
  const providers: VdiffProviders = {
    getBundle: () => records,
    getManifest: () => records,
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers, async <TAction>(action: TAction) => {
    const decodedAction = decodeReviewAction(action);
    actions.push(decodedAction);
    return handleVdiffAction(ctx, decodedAction, async () => records);
  });
  const driver: InteractiveTerminalDriver = {
    enter() {},
    exit() {},
    width: () => 100,
    height: () => 24,
    draw: (frame) => frames.push(frame),
    nextCommand: async () => {
      const command = commands.shift() ?? "exit";
      beforeCommand?.(command);
      return command;
    },
    mousePosition: () => undefined,
    prompt: async () => prompts.shift() ?? "",
    confirm: async () => true,
  };
  await runInteractiveTdiff(controller, driver);
  return { actions, frames };
}

function extractInlineFunction(html: string, name: string): string {
  const start = html.indexOf(`function ${name}(`);
  assert.notEqual(start, -1, `browser function ${name} should be rendered`);
  let depth = 0;
  let quote = "";
  let escaped = false;
  for (let index = start; index < html.length; index += 1) {
    const character = html[index];
    if (quote) {
      if (escaped) {
        escaped = false;
      } else if (character === "\\") {
        escaped = true;
      } else if (character === quote) {
        quote = "";
      }
      continue;
    }
    if (character === "'" || character === "\"" || character === "`") {
      quote = character;
    } else if (character === "{") {
      depth += 1;
    } else if (character === "}") {
      depth -= 1;
      if (depth === 0) {
        return html.slice(start, index + 1);
      }
    }
  }
  throw new Error(`browser function ${name} was not closed`);
}

interface BrowserOwnershipRow {
  setAttribute(name: string, value: string): void;
  getAttribute(name: string): string | null;
}

type BrowserOwnershipMenuItem = { label: string; run: () => void } | null;

interface BrowserOwnershipScope {
  data: VdiffRecord[];
  liveActionUrl: string;
  executeAction(action: VdiffRecord): void;
  toast(message: string): void;
  findOwnershipRegions(file: VdiffRecord, line: number): VdiffRecord[];
  bindOwnershipRegion(row: BrowserOwnershipRow, file: VdiffRecord, line: number): void;
  contextOwnershipRegions(row: BrowserOwnershipRow): VdiffRecord[];
  moveChunkClItems(file: string, regions: VdiffRecord[]): BrowserOwnershipMenuItem[];
  moveChunkToCl(file: string, cl: string, region: VdiffRecord): void;
}

function browserOwnershipHelpers(records: VdiffRecord[]) {
  const actions: VdiffRecord[] = [];
  const toasts: string[] = [];
  const sandbox: BrowserOwnershipScope = {
    data: records,
    liveActionUrl: "/action",
    executeAction: (action) => actions.push(decodeReviewAction(action)),
    toast: (message: string) => toasts.push(message),
    findOwnershipRegions: () => {
      throw new Error("browser ownership helpers were not initialized");
    },
    bindOwnershipRegion: () => {
      throw new Error("browser ownership helpers were not initialized");
    },
    contextOwnershipRegions: () => {
      throw new Error("browser ownership helpers were not initialized");
    },
    moveChunkClItems: () => {
      throw new Error("browser ownership helpers were not initialized");
    },
    moveChunkToCl: () => {
      throw new Error("browser ownership helpers were not initialized");
    },
  };
  const html = renderVdiffHtml(records);
  const functions = [
    "ownershipRegionsForRow",
    "setOwnershipRegionData",
    "ownershipRegionsForContextRow",
    "isSourceBoundRegion",
    "moveChunkClItems",
    "moveChunkToCl",
  ].map((name) => extractInlineFunction(html, name));
  runInNewContext(
    `${functions.join("\n")}\n` +
      "globalThis.findOwnershipRegions=ownershipRegionsForRow;" +
      "globalThis.bindOwnershipRegion=setOwnershipRegionData;" +
      "globalThis.contextOwnershipRegions=ownershipRegionsForContextRow;" +
      "globalThis.moveChunkClItems=moveChunkClItems;" +
      "globalThis.moveChunkToCl=moveChunkToCl;",
    sandbox,
  );
  return {
    actions,
    toasts,
    scope: sandbox,
  };
}

async function projectedRegionFixture() {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n", "init"]] });
  const source = await repo.newCl("projection-source");
  const target = await repo.newCl("projection-target");
  await repo.open("edit", ["a.txt"], { cl: source, content: "extra\n1\n2\nA\n4\n" });
  const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
  const initialInsertion = regionViews(repo, ctx).find((region) => region.worktreeStart === 1);
  assert.ok(initialInsertion, "the sibling insertion should have a source-bound region");
  await moveRegion(ctx, "a.txt", "default", initialInsertion);

  const regions = regionViews(repo, ctx);
  const aRegion = regions.find((region) => region.worktreeStart === 4);
  const defaultInsertion = regions.find((region) => region.worktreeStart === 1);
  assert.ok(aRegion, "the scoped A edit should retain its canonical full-work coordinate");
  assert.ok(defaultInsertion, "the sibling insertion should remain independently owned");
  assert.equal(aRegion.worktreeStart, 4);
  const records: VdiffRecord[] = [
    {
      kind: "file",
      path: "a.txt",
      cl: source,
      action: "edit",
      oldContent: "1\n2\n3\n4\n",
      newContent: "1\n2\nA\n4\n",
      diff: "@@ -1,4 +1,4 @@\n 1\n 2\n-3\n+A\n 4",
    },
    ...regions.map((region) => {
      const record = reviewChunkRecord(region, "a.txt");
      record.displayRanges = region.regionId === aRegion.regionId
        ? { [source]: { worktreeStart: 3, worktreeLines: 1 } }
        : { default: { worktreeStart: 1, worktreeLines: 1 } };
      return record;
    }),
  ];
  return { repo, ctx, source, target, records, regions, aRegion, defaultInsertion };
}

async function missingDisplayRangeFixture() {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n5\n6\n", "init"]] });
  const source = await repo.newCl("projection-source");
  const target = await repo.newCl("projection-target");
  await repo.open("edit", ["a.txt"], {
    cl: source,
    content: "x\ny\n1\n2\nD\n4\nA\n6\n",
  });
  const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
  let insertion = regionViews(repo, ctx).find((region) => region.worktreeStart === 1);
  assert.ok(insertion, "the default-owned x/y insertion should have a source-bound record");
  await moveRegion(ctx, "a.txt", "default", insertion);

  let dRegion = regionViews(repo, ctx).find((region) => region.worktreeStart === 5);
  assert.ok(dRegion, "the D edit should have a source-bound record");
  await moveRegion(ctx, "a.txt", "default", dRegion);

  const views = regionViews(repo, ctx);
  const aRegion = views.find((region) => region.worktreeStart === 7);
  dRegion = views.find((region) => region.worktreeStart === 5);
  assert.ok(aRegion, "the A edit should retain its canonical full-work line 7");
  assert.ok(dRegion, "the default-owned D edit should retain canonical line 5");
  if (aRegion.status !== "resolved" || dRegion.status !== "resolved") {
    throw new Error("the A and D fixture regions must be resolved");
  }
  assert.equal(aRegion.cl, source);
  assert.equal(dRegion.cl, "default");

  const records = reviewRecords(
    repo,
    ctx,
    source,
    "1\n2\n3\n4\n5\n6\n",
    "1\n2\n3\n4\nA\n6\n",
  );
  for (const record of records) {
    if (record.kind === "chunk") {
      delete record.displayRanges;
    }
  }
  return { repo, ctx, source, target, records, aRegion, dRegion };
}

test("browser refuses a source-bound scoped row when its projection map is missing", async () => {
  const fixture = await missingDisplayRangeFixture();
  try {
    const browser = browserOwnershipHelpers(fixture.records);
    const scopedFile = fixture.records[0];
    assert.equal(browser.scope.findOwnershipRegions(scopedFile, 5).length, 0,
      "A-preview line 5 must not select the default-owned D at canonical line 5");

    const attributes = new Map<string, string>([
      ["data-file", "a.txt"],
      ["data-work-line", "5"],
    ]);
    const row = {
      setAttribute: (name: string, value: string) => attributes.set(name, value),
      getAttribute: (name: string) => attributes.get(name) ?? null,
    };
    browser.scope.bindOwnershipRegion(row, scopedFile, 5);
    const menu = browser.scope.moveChunkClItems(
      "a.txt",
      browser.scope.contextOwnershipRegions(row),
    );
    const unavailable = menu.find((item) => item !== null);
    assert.ok(unavailable);
    assert.match(unavailable.label, /refresh/i);
    unavailable.run();
    assert.match(browser.toasts.join("\n"), /refresh/i);
    assert.deepEqual(browser.actions, []);
  } finally {
    fixture.repo.destroy();
  }
});

test("terminal refuses a missing source-bound projection map without moving the canonical sibling", async () => {
  const fixture = await missingDisplayRangeFixture();
  try {
    const pendingFile = getPendingPath(fixture.ctx.workspaceDir, fixture.ctx.wtName);
    const workPath = path.join(fixture.repo.cwd, "a.txt");
    const pendingBefore = fs.readFileSync(pendingFile);
    const workBefore = fs.readFileSync(workPath);
    const { actions, frames } = await runTerminalActions(
      fixture.ctx,
      fixture.records,
      ["chunk", "exit"],
      [fixture.target, "5"],
    );
    assert.deepEqual(actions, [], "A-preview line 5 must not assign the canonical D region");
    assert.deepEqual(fs.readFileSync(pendingFile), pendingBefore);
    assert.deepEqual(fs.readFileSync(workPath), workBefore);
    assert.match(frames.flatMap((frame) => frame.lines).join("\n"), /OWNERSHIP_CHANGED|refresh/i);
  } finally {
    fixture.repo.destroy();
  }
});

test("a region move preserves other changes in the whole-file owner", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n", "init"]] });
  try {
    const source = await repo.newCl("region-source");
    const target = await repo.newCl("region-target");
    await repo.open("edit", ["a.txt"], {
      cl: source,
      content: "1\nA\n3\n4\nA\n6\n7\nA\n9\n",
    });
    const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
    const middle = regionViews(repo, ctx).find((region) => region.worktreeStart === 5);
    assert.ok(middle, "the middle change should have a source-bound region record");

    await moveRegion(ctx, "a.txt", target, middle);

    assert.deepEqual(regionViews(repo, ctx).map((region) => region.status === "resolved" ? region.cl : "unresolved"),
      [source, target, source]);
  } finally {
    repo.destroy();
  }
});

test("unassigning one of two identical regions preserves its same-owner sibling", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "start\nold\nkeep\nold\nend\n", "init"]] });
  try {
    const source = await repo.newCl("duplicate-source");
    const target = await repo.newCl("duplicate-target");
    await repo.open("edit", ["a.txt"], { cl: source, content: "start\nnew\nkeep\nnew\nend\n" });
    const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });

    let first = regionViews(repo, ctx).find((region) => region.worktreeStart === 2);
    assert.ok(first);
    await moveRegion(ctx, "a.txt", target, first);
    let second = regionViews(repo, ctx).find((region) => region.worktreeStart === 4);
    assert.ok(second);
    await moveRegion(ctx, "a.txt", target, second);

    first = regionViews(repo, ctx).find((region) => region.worktreeStart === 2);
    assert.ok(first);
    await moveRegion(ctx, "a.txt", "default", first);

    assert.deepEqual(regionViews(repo, ctx).map((region) => region.status === "resolved" ? region.cl : "unresolved"),
      ["default", target]);
  } finally {
    repo.destroy();
  }
});

test("a stale region reference is rejected without changing pending or work bytes", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n", "init"]] });
  try {
    const source = await repo.newCl("stale-source");
    const target = await repo.newCl("stale-target");
    await repo.open("edit", ["a.txt"], { cl: source, content: "1\nA\n3\n4\n" });
    const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
    const stale = regionViews(repo, ctx)[0];
    assert.ok(stale);
    const workPath = path.join(repo.cwd, "a.txt");
    fs.writeFileSync(workPath, Buffer.from("1\nA\n3\nB\n"));
    const pendingFile = getPendingPath(ctx.workspaceDir, ctx.wtName);
    const pendingBefore = fs.readFileSync(pendingFile);
    const workBefore = fs.readFileSync(workPath);

    await assert.rejects(
      moveRegion(ctx, "a.txt", target, stale),
      isOwnershipChangedError,
    );

    assert.deepEqual(fs.readFileSync(pendingFile), pendingBefore);
    assert.deepEqual(fs.readFileSync(workPath), workBefore);
  } finally {
    repo.destroy();
  }
});

test("source-bound selection changes only the requested adjacent region", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n5\n6\n", "init"]] });
  try {
    const source = await repo.newCl("adjacent-source");
    const target = await repo.newCl("adjacent-target");
    await repo.open("edit", ["a.txt"], { cl: source, content: "1\nA\n3\nB\n5\n6\n" });
    const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
    const requested = regionViews(repo, ctx).find((region) => region.worktreeStart === 2);
    assert.ok(requested, "the first adjacent change should have a source-bound region record");

    await moveRegion(ctx, "a.txt", target, requested);

    assert.deepEqual(regionViews(repo, ctx).map((region) => region.status === "resolved" ? region.cl : "unresolved"),
      [target, source]);
  } finally {
    repo.destroy();
  }
});

test("terminal refuses a stale displayed line when source-bound records no longer cover it", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n", "init"]] });
  try {
    const source = await repo.newCl("stale-display-source");
    const target = await repo.newCl("stale-display-target");
    await repo.open("edit", ["a.txt"], { cl: source, content: "A\n2\n3\n4\n" });
    const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
    const records = reviewRecords(repo, ctx, source, "1\n2\n3\n4\n", "A\n2\n3\n4\n");
    const pendingFile = getPendingPath(ctx.workspaceDir, ctx.wtName);
    const workPath = path.join(repo.cwd, "a.txt");
    let pendingBefore = Buffer.alloc(0);
    let workBefore = Buffer.alloc(0);
    let changed = false;
    const { actions, frames } = await runTerminalActions(ctx, records, ["chunk", "exit"], [target, "3"], (command) => {
      if (command === "chunk" && !changed) {
        changed = true;
        fs.writeFileSync(workPath, Buffer.from("A\n2\nB\n4\n"));
        pendingBefore = fs.readFileSync(pendingFile);
        workBefore = fs.readFileSync(workPath);
      }
    });
    assert.equal(changed, true, "the terminal must receive the chunk command after the external work change");

    assert.deepEqual(fs.readFileSync(pendingFile), pendingBefore,
      "refusal must preserve the exact pending bytes after the work image changed");
    assert.deepEqual(fs.readFileSync(workPath), workBefore,
      "refusal must preserve the exact changed work bytes");
    assert.match(frames.flatMap((frame) => frame.lines).join("\n"), /OWNERSHIP_CHANGED|refresh/i);
    assert.deepEqual(actions, [], "a stale line must not reach the action handler");
  } finally {
    repo.destroy();
  }
});

test("terminal refuses a matching region record with only one identity field", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n", "init"]] });
  try {
    const source = await repo.newCl("partial-identity-source");
    const target = await repo.newCl("partial-identity-target");
    await repo.open("edit", ["a.txt"], { cl: source, content: "A\n2\n3\n4\n" });
    const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
    const records = reviewRecords(repo, ctx, source, "1\n2\n3\n4\n", "A\n2\n3\n4\n");
    const matching = records.find((record) => record.kind === "chunk");
    assert.ok(matching);
    delete matching.sourceToken;
    const pendingFile = getPendingPath(ctx.workspaceDir, ctx.wtName);
    const workPath = path.join(repo.cwd, "a.txt");
    const pendingBefore = fs.readFileSync(pendingFile);
    const workBefore = fs.readFileSync(workPath);
    const { actions, frames } = await runTerminalActions(ctx, records, ["chunk", "exit"], [target, "1"]);

    assert.deepEqual(fs.readFileSync(pendingFile), pendingBefore);
    assert.deepEqual(fs.readFileSync(workPath), workBefore);
    assert.match(frames.flatMap((frame) => frame.lines).join("\n"), /OWNERSHIP_CHANGED|refresh/i);
    assert.deepEqual(actions, []);
  } finally {
    repo.destroy();
  }
});

test("terminal read-only mutations show a diagnostic and preserve the actual workspace", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "1\n2\n3\n4\n", "init"]] });
  try {
    const source = await repo.newCl("read-only-source");
    const target = await repo.newCl("read-only-target");
    await repo.open("edit", ["a.txt"], { cl: source, content: "A\n2\n3\n4\n" });
    const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
    const records = reviewRecords(repo, ctx, source, "1\n2\n3\n4\n", "A\n2\n3\n4\n", { readOnly: true });
    const pendingFile = getPendingPath(ctx.workspaceDir, ctx.wtName);
    const workPath = path.join(repo.cwd, "a.txt");
    const pendingBefore = fs.readFileSync(pendingFile);
    const workBefore = fs.readFileSync(workPath);
    const { actions, frames } = await runTerminalActions(ctx, records, ["chunk", "exit"], [target, "1"]);

    assert.deepEqual(fs.readFileSync(pendingFile), pendingBefore,
      "read-only review must not mutate actual pending state");
    assert.deepEqual(fs.readFileSync(workPath), workBefore,
      "read-only review must not mutate actual work bytes");
    assert.match(frames.flatMap((frame) => frame.lines).join("\n"), /read.only/i);
    assert.deepEqual(actions, [], "read-only mutations must be stopped before dispatch");
  } finally {
    repo.destroy();
  }
});

test("browser binds the displayed scoped row to its canonical full-region identity", async () => {
  const fixture = await projectedRegionFixture();
  try {
    const browser = browserOwnershipHelpers(fixture.records);
    const scopedFile = fixture.records[0];
    const projectedMatch = browser.scope.findOwnershipRegions(scopedFile, 3);
    assert.equal(projectedMatch.length, 1, "A's projected line 3 should select its canonical line-4 region");
    assert.equal(projectedMatch[0].regionRef, fixture.aRegion.regionRef);
    assert.equal(browser.scope.findOwnershipRegions(scopedFile, 1).length, 0,
      "the default-owned sibling insertion has no display range in A's scoped file");
    assert.equal(browser.scope.findOwnershipRegions({ kind: "file", path: "a.txt" }, 4)[0]?.regionRef,
      fixture.aRegion.regionRef, "a full-work union file uses the canonical coordinate");

    const attributes = new Map<string, string>([
      ["data-file", "a.txt"],
      ["data-work-line", "3"],
    ]);
    const row = {
      setAttribute: (name: string, value: string) => attributes.set(name, value),
      getAttribute: (name: string) => attributes.get(name) ?? null,
    };
    browser.scope.bindOwnershipRegion(row, scopedFile, 3);
    assert.equal(attributes.get("data-region-ref"), fixture.aRegion.regionRef);
    assert.equal(attributes.get("data-source-token"), fixture.aRegion.sourceToken);
    const selected = browser.scope.contextOwnershipRegions(row)[0];
    assert.ok(selected);
    browser.scope.moveChunkToCl("a.txt", fixture.target, selected);
    const expectedAction = {
      action: "chunk",
      cl: fixture.target,
      file: "a.txt",
      regionRef: fixture.aRegion.regionRef,
      sourceToken: fixture.aRegion.sourceToken,
    };
    assert.deepEqual(browser.actions, [expectedAction]);
    await handleVdiffAction(fixture.ctx, expectedAction, async () => []);
    assert.deepEqual(regionViews(fixture.repo, fixture.ctx).map((region) =>
      region.status === "resolved" ? region.cl : "unresolved"), ["default", fixture.target]);
  } finally {
    fixture.repo.destroy();
  }
});

test("terminal maps A's projected line 3 to the full-work line-4 source region", async () => {
  const fixture = await projectedRegionFixture();
  try {
    const workPath = path.join(fixture.repo.cwd, "a.txt");
    const workBefore = fs.readFileSync(workPath);
    const { actions } = await runTerminalActions(fixture.ctx, fixture.records, ["chunk", "exit"], [fixture.target, "3"]);
    assert.deepEqual(actions, [{
      action: "chunk",
      cl: fixture.target,
      file: "a.txt",
      regionRef: fixture.aRegion.regionRef,
      sourceToken: fixture.aRegion.sourceToken,
    }]);
    assert.deepEqual(fs.readFileSync(workPath), workBefore);
    assert.deepEqual(regionViews(fixture.repo, fixture.ctx).map((region) =>
      region.status === "resolved" ? region.cl : "unresolved"), ["default", fixture.target]);
  } finally {
    fixture.repo.destroy();
  }
});
