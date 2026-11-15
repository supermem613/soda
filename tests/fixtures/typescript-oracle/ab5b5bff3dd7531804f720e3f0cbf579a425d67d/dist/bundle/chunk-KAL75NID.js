import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  resolveStreamPreviewTarget
} from "./chunk-PRZARC2A.js";
import {
  buildContentReference,
  buildDpkDiffResultSet,
  createBundleStore,
  enumerateCommittedHistoryItems,
  enumerateCommittedHistoryManifestItems,
  toFullText,
  toTextContent
} from "./chunk-D3WOKZV2.js";
import {
  expandPathArgs
} from "./chunk-S4HSREWN.js";
import {
  invocationWorkingDir
} from "./chunk-ANZCHQB5.js";
import {
  assertPathNotStaged,
  stagedIndexPaths
} from "./chunk-B5K2X74M.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  emitAutoDiscoveryWarnings,
  previewAutoDiscoveredPending,
  resolveFileArg,
  runReadCommand,
  toDepotPath
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  DEFAULT_STREAM,
  catBlobsBatch,
  chunkViews,
  currentStream,
  diffTokens,
  fileVisibleForChangelist,
  filterAffectedPaths,
  findOpenedFile,
  git,
  materializeWithOwnership,
  mutateStreams,
  pal,
  readBlobsAtBatch,
  readGlobalSidequests,
  readHeadBlob,
  readHeadWorktreeForm,
  readPending,
  readPendingStaleOpenedDiagnostics,
  readStreams,
  worktreeForm
} from "./chunk-EV4QPXXP.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  fileNotOpened
} from "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  formatErrorJson,
  formatResult
} from "./chunk-RV4J47W2.js";
import {
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/commands/diff.ts
import path2 from "node:path";

// src/output/clDiff.ts
import os from "node:os";
import path from "node:path";
import { randomBytes } from "node:crypto";

// src/vdiff/expandDiff.ts
function splitContentLines(text) {
  const lines = String(text == null ? "" : text).split(/\r?\n/);
  if (lines.length && lines[lines.length - 1] === "") {
    lines.pop();
  }
  return lines;
}
function fullContextUnifiedDiff(oldText, newText) {
  const oldLines = splitContentLines(oldText);
  const newLines = splitContentLines(newText);
  if (oldLines.length === 0 && newLines.length === 0) {
    return "";
  }
  const out = [`@@ -1,${oldLines.length} +1,${newLines.length} @@`];
  let i = 0;
  let j = 0;
  for (const op of diffTokens(oldLines, newLines)) {
    if (op === "=") {
      out.push(" " + newLines[j]);
      i += 1;
      j += 1;
    } else if (op === "-") {
      out.push("-" + oldLines[i]);
      i += 1;
    } else {
      out.push("+" + newLines[j]);
      j += 1;
    }
  }
  return out.join("\n");
}
function parseUnifiedHunkHeader(raw) {
  const match = raw.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
  if (!match) {
    return null;
  }
  return {
    oldStart: parseInt(match[1], 10),
    oldCount: parseInt(match[2] ?? "1", 10),
    newStart: parseInt(match[3], 10),
    newCount: parseInt(match[4] ?? "1", 10)
  };
}
function inflateUnifiedDiffToFullContext(diff, newText) {
  const newLines = splitContentLines(newText);
  const body = [];
  let newContentIndex = 0;
  let oldLine = 1;
  let newLine = 1;
  let added = 0;
  let deleted = 0;
  let sawHunk = false;
  for (const raw of diff.split(/\r?\n/)) {
    const header = parseUnifiedHunkHeader(raw);
    if (header) {
      const oldGap = header.oldStart - oldLine;
      const newGap = header.newStart - newLine;
      if (oldGap < 0 || newGap < 0 || oldGap !== newGap) {
        return diff;
      }
      while (newContentIndex < header.newStart - 1 && newContentIndex < newLines.length) {
        body.push(" " + newLines[newContentIndex]);
        newContentIndex++;
      }
      sawHunk = true;
      oldLine = header.oldStart + header.oldCount;
      newLine = header.newStart + header.newCount;
      newContentIndex = header.newStart + header.newCount - 1;
      continue;
    }
    if (!sawHunk || raw.charAt(0) === "\\") {
      continue;
    }
    const marker = raw.charAt(0);
    if (marker === "+") {
      body.push(raw);
      added++;
    } else if (marker === "-") {
      body.push(raw);
      deleted++;
    } else if (marker === " ") {
      body.push(raw);
    }
  }
  if (!sawHunk) {
    return diff;
  }
  while (newContentIndex < newLines.length) {
    body.push(" " + newLines[newContentIndex]);
    newContentIndex++;
  }
  const newLen = newLines.length;
  const oldLen = newLen - added + deleted;
  return `@@ -1,${Math.max(oldLen, 1)} +1,${Math.max(newLen, 1)} @@
` + body.join("\n");
}
function expandFileRecord(record) {
  const newContent = record.newContent;
  const diff = record.diff;
  if (isRuntimeString(diff) && diff !== "" && isRuntimeString(newContent)) {
    return { ...record, diff: inflateUnifiedDiffToFullContext(diff, newContent) };
  }
  const oldContent = record.oldContent;
  if (isRuntimeString(oldContent) && isRuntimeString(newContent)) {
    return { ...record, diff: fullContextUnifiedDiff(oldContent, newContent) };
  }
  return record;
}
function expandVdiffRecords(records) {
  return records.map((record) => record.kind === "file" ? expandFileRecord(record) : record);
}

// src/output/clDiff.ts
function renderClDiffTargets(targets, repoRoot, options) {
  const inlineText = options?.fullText ? toFullText : toTextContent;
  const useInProcessTextDiff = options?.inProcessFullContext === true;
  const tmpDir = runPerfSpan2(options?.perf, "vdiff:render-targets:setup", () => fs.mkdtempSync(path.join(os.tmpdir(), "soda-diff-")));
  try {
    const bundleStore = createBundleStore();
    const gitBodies = runPerfSpan2(options?.perf, "vdiff:render-targets:batch-diff", () => batchedGitDiffBodies(targets, tmpDir, repoRoot, useInProcessTextDiff));
    return targets.map((target, index) => {
      const diffSpanName = usesInProcessTextDiff(target, useInProcessTextDiff) ? "vdiff:render-targets:text-diff" : "vdiff:render-targets:diff-body";
      const rawDiff = runPerfSpan2(options?.perf, diffSpanName, () => usesInProcessTextDiff(target, useInProcessTextDiff) ? inProcessTextDiffBody(target) : gitBodies.get(index) ?? "");
      const diff = runPerfSpan2(options?.perf, "vdiff:render-targets:chunk-only", () => chunkOnly(rawDiff));
      const counts = runPerfSpan2(options?.perf, "vdiff:render-targets:count-lines", () => countLineChanges(diff));
      const fileHeader = `==== ${target.depotPath}#have - ${target.workspacePath} ====
`;
      const { orig, changed, oldContent, newContent } = runPerfSpan2(options?.perf, "vdiff:render-targets:content-fields", () => {
        const baseBytes = target.action === "delete" || target.action === "edit" ? target.baseBlob : void 0;
        const targetBytes = target.action === "add" || target.action === "edit" ? target.targetBlob ?? (target.targetWorkspacePath && fs.existsSync(target.targetWorkspacePath) ? fs.readFileSync(target.targetWorkspacePath) : void 0) : void 0;
        return {
          baseBytes,
          targetBytes,
          orig: buildContentReference(baseBytes, target.depotPath, target.action === "delete" ? target.workspacePath : target.depotPath, bundleStore),
          changed: buildContentReference(targetBytes, target.depotPath, target.workspacePath, bundleStore),
          oldContent: inlineText(baseBytes),
          newContent: inlineText(targetBytes)
        };
      });
      return {
        depotPath: target.depotPath,
        action: target.action,
        type: target.type,
        change: target.change,
        diff,
        oldPath: target.depotPath,
        newPath: target.depotPath,
        format: "unified",
        additions: counts.additions,
        deletions: counts.deletions,
        display: (target.header ?? "") + fileHeader + rawDiff,
        ocd: target.change ?? "",
        depotSpec: target.depotPath,
        baseRev: null,
        mappedSpec: target.workspacePath,
        orig,
        changed,
        oldContent,
        newContent,
        source: {
          kind: "sd-diff",
          formatVersion: 1,
          origin: target.change ?? "pending",
          producedAt: (/* @__PURE__ */ new Date()).toISOString()
        },
        readOnly: target.readOnly ?? false,
        context: {
          recordIndex: index,
          pendingCl: target.change,
          workspacePath: target.workspacePath,
          depotPath: target.depotPath,
          action: target.action,
          type: target.type
        },
        bundleStore
      };
    });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
  function runPerfSpan2(perf, name, fn) {
    if (!perf) {
      return fn();
    }
    perf.startSpan(name);
    try {
      return fn();
    } finally {
      perf.endSpan(name);
    }
  }
}
function usesInProcessTextDiff(target, enabled) {
  if (!enabled || target.readOnly !== true) {
    return false;
  }
  if (target.action === "edit") {
    return isTextBlob(target.baseBlob) && isTextBlob(target.targetBlob);
  }
  if (target.action === "add") {
    return isTextBlob(target.targetBlob);
  }
  if (target.action === "delete") {
    return isTextBlob(target.baseBlob);
  }
  return false;
}
function isTextBlob(blob) {
  return !!blob && !blob.includes(0);
}
var NO_BASELINE_BODY = "(no have-revision; opened-for-edit without baseline)";
function inProcessTextDiffBody(target) {
  const oldText = target.action === "add" ? "" : target.baseBlob?.toString("utf8") ?? "";
  const newText = target.action === "delete" ? "" : target.targetBlob?.toString("utf8") ?? "";
  return fullContextUnifiedDiff(oldText, newText);
}
function batchedGitDiffBodies(targets, tmpDir, repoRoot, useInProcessTextDiff) {
  const bodies = /* @__PURE__ */ new Map();
  const prepared = [];
  targets.forEach((target, index) => {
    if (usesInProcessTextDiff(target, useInProcessTextDiff)) {
      return;
    }
    if (target.action !== "delete" && target.action !== "add" && !target.baseBlob) {
      bodies.set(index, NO_BASELINE_BODY);
      return;
    }
    const source = targetSourceFor(target);
    if (target.action !== "delete" && source === void 0) {
      return;
    }
    if (target.action === "delete" && !target.baseBlob) {
      return;
    }
    const baseBytes = target.action === "add" ? 0 : target.baseBlob?.length ?? 0;
    const targetBytes = target.action === "delete" ? 0 : sourceSize(source);
    prepared.push({ index, target, source, name: materializedName(target, repoRoot, index), weight: baseBytes + targetBytes });
  });
  if (prepared.length === 0) {
    return bodies;
  }
  for (const [groupIndex, group] of chunkByWeight(prepared, BATCH_CONTENT_BUDGET_BYTES).entries()) {
    runDiffGroup(group, groupIndex, bodies, tmpDir, repoRoot);
  }
  return bodies;
}
var SCRATCH_MARKER = `sd${randomBytes(5).toString("hex")}`;
var BATCH_CONTENT_BUDGET_BYTES = 64 * 1024 * 1024;
function chunkByWeight(items, budget) {
  const groups = [];
  let current = [];
  let total = 0;
  for (const item of items) {
    if (current.length > 0 && total + item.weight > budget) {
      groups.push(current);
      current = [];
      total = 0;
    }
    current.push(item);
    total += item.weight;
  }
  if (current.length > 0) {
    groups.push(current);
  }
  return groups;
}
function targetSourceFor(target) {
  if (target.targetBlob) {
    return { kind: "blob", blob: target.targetBlob };
  }
  if (target.targetWorkspacePath && fs.existsSync(target.targetWorkspacePath)) {
    return { kind: "path", path: target.targetWorkspacePath };
  }
  return void 0;
}
function sourceSize(source) {
  if (!source) {
    return 0;
  }
  if (source.kind === "blob") {
    return source.blob.length;
  }
  try {
    return fs.statSync(source.path).size;
  } catch {
    return 0;
  }
}
function materializedName(target, repoRoot, index) {
  const absolute = target.targetWorkspacePath ?? target.workspacePath;
  const relative = absolute ? path.relative(repoRoot, absolute).split(path.sep).join("/") : "";
  const usable = relative.length > 0 && !relative.startsWith("../") && relative !== ".." && !path.isAbsolute(relative) && !relative.split("/").includes("..");
  const candidate = usable ? relative : path.basename(absolute ?? String(index));
  if (candidate.length === 0) {
    return String(index);
  }
  return MATERIALIZED_NAME_BUDGET < candidate.length ? path.basename(candidate) || String(index) : candidate;
}
var MATERIALIZED_NAME_BUDGET = 150;
function runDiffGroup(group, groupIndex, bodies, tmpDir, repoRoot) {
  const root = path.join(tmpDir, `g${groupIndex}`);
  const baseDir = path.join(root, `${SCRATCH_MARKER}a`);
  const targetDir = path.join(root, `${SCRATCH_MARKER}b`);
  const written = [];
  for (const item of group) {
    const basePath = path.join(baseDir, String(item.index), item.name);
    const targetPath = path.join(targetDir, String(item.index), item.name);
    if (item.target.action === "delete") {
      writeMaterialized(basePath, item.target.baseBlob ?? Buffer.alloc(0));
      writeMaterialized(targetPath, Buffer.alloc(0));
    } else if (item.target.action === "add") {
      if (!writeSource(targetPath, item.source)) {
        continue;
      }
      writeMaterialized(basePath, Buffer.alloc(0));
    } else {
      if (!writeSource(targetPath, item.source)) {
        continue;
      }
      writeMaterialized(basePath, item.target.baseBlob ?? Buffer.alloc(0));
    }
    written.push(item);
  }
  if (written.length === 0) {
    return;
  }
  const out = git(["diff", "--no-index", "--no-color", "--", baseDir, targetDir], { cwd: repoRoot }).stdout;
  const sections = out.split(/^diff --git /m).filter((section) => section.length > 0);
  const attributed = /* @__PURE__ */ new Map();
  const fallBack = () => {
    for (const item of written) {
      bodies.set(item.index, singleDiffBody(item, baseDir, targetDir, repoRoot));
    }
  };
  const fromSide = new RegExp(`${SCRATCH_MARKER}a/(\\d+)/`, "g");
  const toSide = new RegExp(`${SCRATCH_MARKER}b/(\\d+)/`, "g");
  for (const section of sections) {
    const newline = section.indexOf("\n");
    const header = newline === -1 ? section : section.slice(0, newline);
    const from = [...header.matchAll(fromSide)].map((m) => Number(m[1]));
    const to = [...header.matchAll(toSide)].map((m) => Number(m[1]));
    const indices = /* @__PURE__ */ new Set([...from, ...to]);
    if (indices.size !== 1) {
      fallBack();
      return;
    }
    attributed.set([...indices][0], `diff --git ${section}`);
  }
  for (const [index, body] of attributed) {
    bodies.set(index, body);
  }
}
function singleDiffBody(item, baseDir, targetDir, repoRoot) {
  const basePath = path.join(baseDir, String(item.index), item.name);
  const targetPath = path.join(targetDir, String(item.index), item.name);
  return git(["diff", "--no-index", "--no-color", "--", basePath, targetPath], { cwd: repoRoot }).stdout;
}
function writeMaterialized(destPath, contents) {
  fs.mkdirSync(path.dirname(destPath), { recursive: true });
  fs.writeFileSync(destPath, contents);
}
function writeSource(destPath, source) {
  if (!source) {
    return false;
  }
  fs.mkdirSync(path.dirname(destPath), { recursive: true });
  if (source.kind === "blob") {
    fs.writeFileSync(destPath, source.blob);
    return true;
  }
  fs.copyFileSync(source.path, destPath);
  return true;
}
function chunkOnly(diff) {
  const firstChunk = diff.search(/^@@ /m);
  return firstChunk === -1 ? diff : diff.slice(firstChunk);
}
function countLineChanges(diff) {
  let additions = 0;
  let deletions = 0;
  for (const line of diff.split(/\r?\n/)) {
    if (line.startsWith("+") && !line.startsWith("+++")) {
      additions += 1;
    } else if (line.startsWith("-") && !line.startsWith("---")) {
      deletions += 1;
    }
  }
  return { additions, deletions };
}

// src/commands/diff.ts
function registerDiff(globals) {
  return async (files, cmdOpts) => {
    if (cmdOpts.fromDpk) {
      const io = globals.host ?? productionHost;
      try {
        if (cmdOpts.c || cmdOpts.stream || cmdOpts.from !== void 0 || cmdOpts.to !== void 0) {
          throw new SodaError({ sdMessage: "soda: -p cannot be combined with other diff source selectors." });
        }
        const rs = await buildDpkDiffResultSet(invocationWorkingDir(globals), cmdOpts.fromDpk, true);
        io.out(formatResult(rs));
      } catch (err) {
        if (err instanceof SodaError) {
          io.out(formatErrorJson("diff", err));
          io.exit(err.exitCode);
        }
        throw err;
      }
      return;
    }
    return runReadCommand("diff", globals, async (ctx) => {
      if (cmdOpts.stream && cmdOpts.c) {
        throw new SodaError({ sdMessage: "soda: stream and commit source selectors cannot be combined." });
      }
      if (cmdOpts.from === void 0 && cmdOpts.to !== void 0) {
        throw new SodaError({ sdMessage: "soda: -t requires -i." });
      }
      if (cmdOpts.from !== void 0 && (cmdOpts.c || cmdOpts.stream)) {
        throw new SodaError({ sdMessage: "soda: -i cannot be combined with other diff source selectors." });
      }
      const preview = previewAutoDiscoveredPending(readPending(ctx.workspaceDir, ctx.wtName), ctx.repoRoot);
      emitAutoDiscoveryWarnings(preview.warnings);
      return buildDiffResultSet(
        ctx,
        files,
        cmdOpts,
        true,
        { inProcessFullContext: cmdOpts.stream !== void 0 },
        preview.pending
      );
    });
  };
}
async function buildStreamPreviewManifestRecords(ctx, streamName, perf) {
  const streamPreview = await buildStreamPreviewDiffTargets(ctx, streamName, perf, { manifestOnly: true });
  const head = streamPreview.head ?? readHeadDirect(ctx.repoRoot).sha ?? "";
  return [
    { kind: "meta", head, previewKind: "stream", previewStream: streamPreview.streamName, readOnly: true },
    ...streamPreview.diffTargets.map((target) => ({
      kind: "file",
      path: depotToRepoRel(target.depotPath),
      action: target.action,
      cl: target.change,
      type: target.type,
      readOnly: true
    }))
  ];
}
async function buildStreamPreviewFileRecords(ctx, streamName, filePath, perf) {
  const streamPreview = await buildStreamPreviewDiffTargets(ctx, streamName, perf);
  const target = streamPreview.diffTargets.find((candidate) => depotToRepoRel(candidate.depotPath) === filePath);
  if (!target) {
    throw fileNotOpened(filePath);
  }
  const [rendered] = renderClDiffTargets(
    [{ ...target, readOnly: true }],
    ctx.repoRoot,
    { fullText: true, inProcessFullContext: true, perf }
  );
  return renderedClDiffToRecord(rendered, true);
}
async function buildFromRangeDiffResultSet(ctx, files, from, to, bundle, opts) {
  const rs = new ResultSet("diff");
  const fromSha = pal.history.revParse(from, ctx.repoRoot);
  if (!fromSha) {
    throw new SodaError({ sdMessage: `soda: -i revision ${from} is unknown.` });
  }
  const toRef = to ?? "HEAD";
  const toSha = pal.history.revParse(toRef, ctx.repoRoot);
  if (!toSha) {
    throw new SodaError({ sdMessage: `soda: -t revision ${toRef} is unknown.` });
  }
  const diffTargets = await buildRevRangeDiffTargets(ctx, fromSha, toSha);
  const selected = selectRangeTargetsByPathspec(diffTargets, files, ctx);
  if (bundle) {
    const renderedTargets = renderClDiffTargets(
      selected.map((target) => ({ ...target, readOnly: true })),
      ctx.repoRoot,
      opts
    );
    rs.addRecord(
      [
        { tag: "kind", value: "meta" },
        { tag: "head", value: toSha },
        { tag: "from", value: fromSha },
        { tag: "to", value: toSha },
        { tag: "previewKind", value: "revrange" },
        { tag: "readOnly", value: true },
        { tag: "bundleStore", value: asResultValue(renderedTargets[0]?.bundleStore ?? { entries: {} }) }
      ],
      `range ${fromSha}..${toSha}`
    );
    for (const rendered of renderedTargets) {
      const recordFields = recordToResultFields(renderedClDiffToRecord(rendered, bundle));
      rs.addRecord(recordFields, rendered.display);
    }
    return rs;
  }
  const readOnlyTargets = selected.map((target) => ({ ...target, readOnly: true }));
  for (const rendered of renderClDiffTargets(readOnlyTargets, ctx.repoRoot, opts)) {
    const recordFields = recordToResultFields(renderedClDiffToRecord(rendered, bundle));
    rs.addRecord(recordFields, rendered.display);
  }
  return rs;
}
async function buildStreamPreviewDiffResultSet(ctx, stream, bundle, opts) {
  const rs = new ResultSet("diff");
  const finishStreamPreview = opts.perf ? startPerfMilestone(opts.perf, "vdiff:stream-preview") : void 0;
  try {
    const streamPreview = await buildStreamPreviewDiffTargets(ctx, stream, opts.perf);
    if (bundle) {
      const head = streamPreview.head ?? readHeadDirect(ctx.repoRoot).sha ?? "";
      rs.addRecord(
        [
          { tag: "kind", value: "meta" },
          { tag: "head", value: head },
          { tag: "previewKind", value: "stream" },
          { tag: "previewStream", value: streamPreview.streamName },
          { tag: "readOnly", value: true }
        ],
        `head ${head}`
      );
    }
    const finishRenderTargets = opts.perf ? startPerfMilestone(opts.perf, "vdiff:stream-preview:render-targets") : void 0;
    try {
      const readOnlyTargets = streamPreview.diffTargets.map((target) => ({ ...target, readOnly: true }));
      for (const rendered of renderClDiffTargets(readOnlyTargets, ctx.repoRoot, opts)) {
        const recordFields = recordToResultFields(renderedClDiffToRecord(rendered, bundle));
        rs.addRecord(recordFields, rendered.display);
      }
      return rs;
    } finally {
      finishRenderTargets?.();
    }
  } finally {
    finishStreamPreview?.();
  }
}
async function buildDiffResultSet(ctx, files, cmdOpts, bundle, opts = {}, pendingOverride) {
  const pending = pendingOverride ?? readPending(ctx.workspaceDir, ctx.wtName);
  const rs = new ResultSet("diff");
  const targets = [];
  const staleDiagnostics = !cmdOpts.stream ? readPendingStaleOpenedDiagnostics(pending, ctx.repoRoot) : [];
  const staleDiagnosticsByKey = new Map(staleDiagnostics.map((diagnostic) => [`${diagnostic.cl}:${diagnostic.depotPath}`, diagnostic]));
  const emittedDiagnostics = /* @__PURE__ */ new Set();
  const emitStaleDiagnostic = (diagnostic) => {
    const key = `${diagnostic.cl}:${diagnostic.depotPath}`;
    if (emittedDiagnostics.has(key)) {
      return;
    }
    emittedDiagnostics.add(key);
    rs.addRecord(
      [
        { tag: "kind", value: "diagnostic" },
        { tag: "diagnosticKind", value: diagnostic.kind },
        { tag: "cl", value: diagnostic.cl },
        { tag: "path", value: diagnostic.path },
        { tag: "issue", value: diagnostic.issue },
        { tag: "repairHint", value: diagnostic.repairHint },
        { tag: "haveRev", value: diagnostic.haveRev ?? "" }
      ],
      `${diagnostic.path} (${diagnostic.issue})`
    );
  };
  if (cmdOpts.from !== void 0) {
    return buildFromRangeDiffResultSet(ctx, files, cmdOpts.from, cmdOpts.to, bundle, opts);
  }
  if (cmdOpts.stream) {
    return buildStreamPreviewDiffResultSet(ctx, cmdOpts.stream, bundle, opts);
  }
  if (cmdOpts.c) {
    const ch = pending.changelists[cmdOpts.c];
    if (!ch) {
      const submittedSha = pal.history.resolveCommit(cmdOpts.c, ctx.repoRoot);
      if (!submittedSha) {
        throw new SodaError({ sdMessage: `Change ${cmdOpts.c} unknown.` });
      }
      const diffTargets2 = await buildCommittedDiffTargets(ctx, submittedSha);
      if (bundle) {
        const head = readHeadDirect(ctx.repoRoot);
        rs.addRecord(
          [{ tag: "kind", value: "meta" }, { tag: "head", value: head.sha ?? "" }],
          `head ${head.sha ?? ""}`
        );
      }
      for (const rendered of renderClDiffTargets(diffTargets2, ctx.repoRoot, opts)) {
        rendered.readOnly = true;
        const recordFields = [
          ...bundle ? [{ tag: "kind", value: "file" }] : [],
          { tag: "path", value: depotToRepoRel(rendered.depotPath) },
          { tag: "action", value: rendered.action },
          ...rendered.change ? [{ tag: "cl", value: rendered.change }] : [],
          { tag: "oldPath", value: depotToRepoRel(rendered.oldPath) },
          { tag: "newPath", value: depotToRepoRel(rendered.newPath) },
          { tag: "format", value: rendered.format },
          { tag: "additions", value: rendered.additions },
          { tag: "deletions", value: rendered.deletions },
          { tag: "diff", value: rendered.diff },
          ...rendered.type ? [{ tag: "type", value: rendered.type }] : [],
          ...rendered.ocd !== void 0 ? [{ tag: "ocd", value: rendered.ocd }] : [],
          ...rendered.depotSpec ? [{ tag: "depotSpec", value: rendered.depotSpec }] : [],
          ...rendered.baseRev !== void 0 ? [{ tag: "baseRev", value: asResultValue(rendered.baseRev) }] : [],
          ...rendered.mappedSpec ? [{ tag: "mappedSpec", value: asResultValue(rendered.mappedSpec) }] : [],
          ...rendered.orig ? [{ tag: "orig", value: asResultValue(rendered.orig) }] : [],
          ...rendered.changed ? [{ tag: "changed", value: asResultValue(rendered.changed) }] : [],
          ...rendered.oldContent !== void 0 ? [{ tag: "oldContent", value: asResultValue(rendered.oldContent) }] : [],
          ...rendered.newContent !== void 0 ? [{ tag: "newContent", value: asResultValue(rendered.newContent) }] : [],
          ...rendered.source ? [{ tag: "source", value: asResultValue(rendered.source) }] : [],
          ...rendered.readOnly !== void 0 ? [{ tag: "readOnly", value: rendered.readOnly }] : [],
          ...rendered.context ? [{ tag: "context", value: asResultValue(rendered.context) }] : []
        ];
        rs.addRecord(recordFields, rendered.display);
      }
      return rs;
    }
    const openedRefs = ch.files.map((file) => ({ rel: depotToRepoRel(file.depotPath), abs: file.workspacePath }));
    const { expanded, unmatched } = expandPathArgs(files, openedRefs, invocationWorkingDir(ctx.globals));
    if (unmatched.length > 0) {
      throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
    }
    const requestedFiles = files.length > 0 ? expanded.map((fileArg) => {
      const abs = resolveFileArg(fileArg, ctx);
      const found = findOpenedFile(pending, abs);
      if (!found) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }
      const matchedFile = ch.files.find((candidate) => candidate.depotPath === found.file.depotPath);
      return matchedFile ? { abs, file: matchedFile } : null;
    }).filter((entry) => entry !== null) : ch.files.map((file) => ({ abs: file.workspacePath, file }));
    for (const [index, entry] of requestedFiles.entries()) {
      const stale = staleDiagnosticsByKey.get(`${cmdOpts.c}:${entry.file.depotPath}`);
      if (stale) {
        emitStaleDiagnostic(stale);
        continue;
      }
      targets.push({
        abs: entry.abs,
        depot: entry.file.depotPath,
        haveRev: entry.file.haveRev,
        action: entry.file.action,
        type: entry.file.type,
        change: cmdOpts.c,
        header: index === 0 ? changeHeader(cmdOpts.c, ch) : void 0,
        ownsCurrentChunks: fileVisibleForChangelist(pending, ctx.repoRoot, cmdOpts.c, entry.file)
      });
    }
  } else if (files.length === 0) {
    for (const [cl, ch] of orderedChangelists(pending.changelists)) {
      for (const [index, f] of ch.files.entries()) {
        const stale = staleDiagnosticsByKey.get(`${cl}:${f.depotPath}`);
        if (stale) {
          emitStaleDiagnostic(stale);
          continue;
        }
        targets.push({
          abs: f.workspacePath,
          depot: f.depotPath,
          haveRev: f.haveRev,
          action: f.action,
          type: f.type,
          change: cl,
          header: index === 0 ? changeHeader(cl, ch) : void 0,
          ownsCurrentChunks: fileVisibleForChangelist(pending, ctx.repoRoot, cl, f)
        });
      }
    }
  } else {
    const openedRefs = [];
    for (const ch of Object.values(pending.changelists)) {
      for (const opened of ch.files) {
        openedRefs.push({ rel: depotToRepoRel(opened.depotPath), abs: opened.workspacePath });
      }
    }
    const { expanded, unmatched } = expandPathArgs(files, openedRefs, invocationWorkingDir(ctx.globals));
    if (unmatched.length > 0) {
      throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
    }
    for (const f of expanded) {
      const abs = resolveFileArg(f, ctx);
      const found = findOpenedFile(pending, abs);
      if (!found) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }
      const stale = staleDiagnosticsByKey.get(`${found.cl}:${found.file.depotPath}`);
      if (stale) {
        emitStaleDiagnostic(stale);
        continue;
      }
      targets.push({
        abs,
        depot: found.file.depotPath,
        haveRev: found.file.haveRev,
        action: found.file.action,
        type: found.file.type,
        ownsCurrentChunks: true
      });
    }
  }
  const stagedPaths = targets.length > 0 ? stagedIndexPaths(ctx.repoRoot) : /* @__PURE__ */ new Set();
  const targetRels = [...new Set(targets.map((t) => repoRelPath(ctx, t)))];
  const filtered = filterAffectedPaths(ctx.repoRoot, targetRels);
  const headBlobs = await readBlobsAtBatch("HEAD", targetRels, ctx.repoRoot);
  const baseBlobs = await catBlobsBatch(
    [...new Set(targets.map((t) => t.haveRev).filter((rev) => isBlobId(rev)))],
    ctx.repoRoot
  );
  const headBlobFor = (rel) => {
    if (filtered.has(rel)) {
      return readHeadWorktreeForm(ctx.repoRoot, rel);
    }
    return rel.includes("\n") || rel.includes("\r") ? readHeadBlob(ctx.repoRoot, rel) : headBlobs.get(rel) ?? null;
  };
  const diffTargets = targets.map((t) => {
    assertPathNotStaged(t.depot, repoRelPath(ctx, t), stagedPaths);
    const baseBlob = baseBlobForTarget(ctx, t, baseBlobs, headBlobFor, filtered);
    const dt = {
      depotPath: t.depot,
      workspacePath: t.abs,
      action: t.action,
      type: t.type,
      haveRev: t.haveRev,
      change: t.change,
      header: t.header,
      baseBlob,
      targetWorkspacePath: t.action === "delete" ? void 0 : t.abs
    };
    if (!t.ownsCurrentChunks) {
      dt.targetBlob = baseBlob;
      dt.targetWorkspacePath = void 0;
    } else if (t.change && t.action === "edit") {
      const assignments = pending.chunkOwnership?.[t.depot];
      if (assignments && assignments.length > 0 && fs.existsSync(t.abs)) {
        const headBytes = headBlobFor(repoRelPath(ctx, t)) ?? baseBlob ?? null;
        if (headBytes !== null && headBytes !== void 0) {
          const workBytes = fs.readFileSync(t.abs);
          dt.targetBlob = materializeWithOwnership(headBytes, workBytes, assignments, t.change, DEFAULT_CL);
          dt.targetWorkspacePath = void 0;
        }
      }
    }
    return dt;
  });
  const renderedTargets = renderClDiffTargets(diffTargets, ctx.repoRoot, opts);
  const renderedDiffTargets = diffTargets.map((target) => {
    const rendered = renderedTargets.find(
      (item) => item.depotPath === target.depotPath && item.action === target.action
    );
    return rendered ?? fallbackRenderedTarget(target);
  });
  if (bundle) {
    const head = readHeadDirect(ctx.repoRoot);
    rs.addRecord(
      [{ tag: "kind", value: "meta" }, { tag: "head", value: head.sha ?? "" }],
      `head ${head.sha ?? ""}`
    );
  }
  for (const rendered of renderedDiffTargets) {
    const recordFields = [
      ...bundle ? [{ tag: "kind", value: "file" }] : [],
      { tag: "path", value: depotToRepoRel(rendered.depotPath) },
      { tag: "action", value: rendered.action },
      ...rendered.change ? [{ tag: "cl", value: rendered.change }] : [],
      { tag: "oldPath", value: depotToRepoRel(rendered.oldPath) },
      { tag: "newPath", value: depotToRepoRel(rendered.newPath) },
      { tag: "format", value: rendered.format },
      { tag: "additions", value: rendered.additions },
      { tag: "deletions", value: rendered.deletions },
      { tag: "diff", value: rendered.diff },
      ...rendered.type ? [{ tag: "type", value: rendered.type }] : [],
      ...rendered.ocd !== void 0 ? [{ tag: "ocd", value: rendered.ocd }] : [],
      ...rendered.depotSpec ? [{ tag: "depotSpec", value: rendered.depotSpec }] : [],
      ...rendered.baseRev !== void 0 ? [{ tag: "baseRev", value: asResultValue(rendered.baseRev) }] : [],
      ...rendered.mappedSpec ? [{ tag: "mappedSpec", value: asResultValue(rendered.mappedSpec) }] : [],
      ...rendered.orig ? [{ tag: "orig", value: asResultValue(rendered.orig) }] : [],
      ...rendered.changed ? [{ tag: "changed", value: asResultValue(rendered.changed) }] : [],
      ...rendered.oldContent !== void 0 ? [{ tag: "oldContent", value: asResultValue(rendered.oldContent) }] : [],
      ...rendered.newContent !== void 0 ? [{ tag: "newContent", value: asResultValue(rendered.newContent) }] : [],
      ...rendered.source ? [{ tag: "source", value: asResultValue(rendered.source) }] : [],
      ...rendered.readOnly !== void 0 ? [{ tag: "readOnly", value: rendered.readOnly }] : [],
      ...rendered.context ? [{ tag: "context", value: asResultValue(rendered.context) }] : []
    ];
    rs.addRecord(recordFields, rendered.display);
  }
  if (bundle) {
    const seen = /* @__PURE__ */ new Set();
    for (const t of targets) {
      if (seen.has(t.depot) || t.action !== "edit" || t.type !== "text") {
        continue;
      }
      seen.add(t.depot);
      const headBytes = headBlobFor(repoRelPath(ctx, t)) ?? baseBlobForTarget(ctx, t, baseBlobs, headBlobFor, filtered) ?? null;
      if (headBytes === null || !fs.existsSync(t.abs)) {
        continue;
      }
      const workBytes = fs.readFileSync(t.abs);
      const assignments = pending.chunkOwnership?.[t.depot] ?? [];
      const repoRel = depotToRepoRel(t.depot);
      const chunkRecords = [...chunkViews(headBytes, workBytes, assignments)];
      if (chunkRecords.length === 0 && !headBytes.equals(workBytes)) {
        chunkRecords.push({
          index: 0,
          worktreeStart: 1,
          worktreeLines: 1,
          headStart: 1,
          headLines: 1,
          cl: t.change ?? DEFAULT_CL
        });
      }
      for (const c of chunkRecords) {
        rs.addRecord(
          [
            { tag: "kind", value: "chunk" },
            { tag: "path", value: repoRel },
            { tag: "index", value: c.index },
            { tag: "worktreeStart", value: c.worktreeStart },
            { tag: "worktreeLines", value: c.worktreeLines },
            { tag: "headStart", value: c.headStart },
            { tag: "headLines", value: c.headLines },
            { tag: "cl", value: c.cl }
          ],
          `${repoRel}:${c.worktreeStart}` + (c.worktreeLines > 1 ? `-${c.worktreeStart + c.worktreeLines - 1}` : "") + ` - change ${c.cl}`
        );
      }
    }
  }
  return rs;
}
function baseBlobForTarget(ctx, target, baseBlobs, headBlobFor, filtered) {
  if (!target.haveRev || target.haveRev === "0") {
    return void 0;
  }
  if (isBlobId(target.haveRev)) {
    const rel = repoRelPath(ctx, target);
    if (filtered.has(rel)) {
      return worktreeForm(ctx.repoRoot, rel, { blobSha: target.haveRev });
    }
    return baseBlobs.get(target.haveRev) ?? pal.objects.catBlob(target.haveRev, ctx.repoRoot);
  }
  if (target.haveRev.toLowerCase() === "head") {
    return headBlobFor(repoRelPath(ctx, target)) ?? void 0;
  }
  throw new SodaError({ sdMessage: `soda: invalid have-revision ${target.haveRev}.` });
}
function repoRelPath(ctx, target) {
  return path2.relative(ctx.repoRoot, target.abs).split(path2.sep).join("/");
}
function renderedClDiffToRecord(rendered, includeKind) {
  const record = {
    path: depotToRepoRel(rendered.depotPath),
    action: rendered.action,
    oldPath: depotToRepoRel(rendered.oldPath),
    newPath: depotToRepoRel(rendered.newPath),
    format: rendered.format,
    additions: rendered.additions,
    deletions: rendered.deletions,
    diff: rendered.diff
  };
  if (includeKind) {
    record.kind = "file";
  }
  if (rendered.change) {
    record.cl = rendered.change;
  }
  if (rendered.type) {
    record.type = rendered.type;
  }
  if (rendered.ocd !== void 0) {
    record.ocd = rendered.ocd;
  }
  if (rendered.depotSpec) {
    record.depotSpec = rendered.depotSpec;
  }
  if (rendered.baseRev !== void 0) {
    record.baseRev = rendered.baseRev;
  }
  if (rendered.mappedSpec) {
    record.mappedSpec = rendered.mappedSpec;
  }
  if (rendered.orig) {
    record.orig = rendered.orig;
  }
  if (rendered.changed) {
    record.changed = rendered.changed;
  }
  if (rendered.oldContent !== void 0) {
    record.oldContent = rendered.oldContent;
  }
  if (rendered.newContent !== void 0) {
    record.newContent = rendered.newContent;
  }
  if (rendered.source) {
    record.source = rendered.source;
  }
  if (rendered.readOnly !== void 0) {
    record.readOnly = rendered.readOnly;
  }
  if (rendered.context) {
    record.context = rendered.context;
  }
  return record;
}
function recordToResultFields(record) {
  return Object.entries(record).map(([tag, value]) => ({ tag, value: asResultValue(value) }));
}
function isBlobId(value) {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}
function fallbackRenderedTarget(target) {
  const relPath = depotToRepoRel(target.depotPath);
  return {
    depotPath: target.depotPath,
    oldPath: target.action === "add" ? "/dev/null" : relPath,
    newPath: target.action === "delete" ? "/dev/null" : relPath,
    action: target.action,
    change: target.change,
    display: `${relPath} (${target.action})`,
    diff: "",
    format: "text",
    additions: 0,
    deletions: 0
  };
}
async function buildRevRangeDiffTargets(ctx, fromSha, toSha) {
  const items = await enumerateCommittedHistoryItems(ctx.repoRoot, fromSha, toSha);
  return items.map((item) => ({
    depotPath: item.repoRel,
    workspacePath: item.repoRel,
    action: item.action,
    type: item.type,
    baseBlob: item.oldBlob ?? void 0,
    targetBlob: item.newBlob ?? void 0,
    change: toSha
  }));
}
function selectRangeTargetsByPathspec(targets, files, ctx) {
  if (files.length === 0) {
    return targets;
  }
  const absOf = (target) => path2.resolve(ctx.repoRoot, depotToRepoRel(target.depotPath));
  const refs = targets.map((target) => ({ rel: depotToRepoRel(target.depotPath), abs: absOf(target) }));
  const { expanded, unmatched } = expandPathArgs(files, refs, invocationWorkingDir(ctx.globals));
  if (unmatched.length > 0) {
    throw new SodaError({ sdMessage: `soda: no changed files match ${unmatched.join(", ")}` });
  }
  const wanted = new Set(expanded.map((fileArg) => path2.isAbsolute(fileArg) ? path2.resolve(fileArg) : resolveFileArg(fileArg, ctx)));
  const selected = targets.filter((target) => wanted.has(absOf(target)));
  if (selected.length === 0) {
    throw new SodaError({ sdMessage: `soda: no changed files match ${files.join(", ")}` });
  }
  return selected;
}
async function buildCommittedDiffTargets(ctx, commitSha) {
  const parent = pal.history.revParse(`${commitSha}^`, ctx.repoRoot);
  const baseTree = parent ?? makeEmptyTree(ctx.repoRoot);
  const items = await enumerateCommittedHistoryItems(ctx.repoRoot, baseTree, commitSha);
  return items.map((item) => ({
    depotPath: item.repoRel,
    workspacePath: item.repoRel,
    action: item.action,
    type: item.type,
    baseBlob: item.oldBlob ?? void 0,
    targetBlob: item.newBlob ?? void 0,
    change: commitSha
  }));
}
async function buildStreamPreviewDiffTargets(ctx, requestedStreamName, perf, options = {}) {
  const streamName = await runPerfSpanAsync(
    perf,
    "vdiff:stream-preview:resolve-stream-name",
    async () => resolveRequestedStreamName(ctx, requestedStreamName)
  );
  const defaultHead = readHeadDirect(ctx.repoRoot);
  const defaultTip = defaultHead.sha ?? null;
  const tipSha = await runPerfSpanAsync(
    perf,
    "vdiff:stream-preview:resolve-tip",
    async () => resolveStreamTipSha(ctx.repoRoot, streamName, defaultTip)
  );
  const origin = runPerfSpan(perf, "vdiff:stream-preview:resolve-base", () => resolveStreamOrigin(ctx, streamName));
  const originTip = origin.originRef ? pal.history.revParse(origin.originRef, ctx.repoRoot) : null;
  const previewTarget = runPerfSpan(
    perf,
    "vdiff:stream-preview:resolve-target",
    () => resolveStreamPreviewTarget({
      repoRoot: ctx.repoRoot,
      streamName,
      defaultTip,
      tip: tipSha,
      defaultBaseRef: null,
      baseSha: origin.baseSha,
      originTip,
      remoteBaseRef: null
    })
  );
  const baseTree = previewTarget.base ?? makeEmptyTree(ctx.repoRoot);
  const tipTree = previewTarget.tip ?? defaultTip ?? makeEmptyTree(ctx.repoRoot);
  const items = await runPerfSpanAsync(
    perf,
    "vdiff:stream-preview:enumerate-history",
    async () => options.manifestOnly ? enumerateCommittedHistoryManifestItems(ctx.repoRoot, baseTree, tipTree, perf) : enumerateCommittedHistoryItems(ctx.repoRoot, baseTree, tipTree, perf)
  );
  const diffTargets = /* @__PURE__ */ new Map();
  for (const item of items) {
    const target = {
      depotPath: item.repoRel,
      workspacePath: item.repoRel,
      action: item.action,
      type: item.type,
      // Stream identity is meta.previewStream / meta.stream. Reusing the stream
      // name as cl made every whole-stream file look like a pending changelist.
      change: DEFAULT_CL
    };
    if ("oldBlob" in item && Buffer.isBuffer(item.oldBlob)) {
      target.baseBlob = item.oldBlob;
    }
    if ("newBlob" in item && Buffer.isBuffer(item.newBlob)) {
      target.targetBlob = item.newBlob;
    }
    diffTargets.set(item.repoRel, target);
  }
  const shouldOverlay = await runPerfSpanAsync(
    perf,
    "vdiff:stream-preview:overlay-check",
    async () => shouldOverlayPendingForStream(ctx, streamName, tipSha, defaultTip)
  );
  if (shouldOverlay) {
    runPerfSpan(
      perf,
      "vdiff:stream-preview:overlay-pending",
      () => overlayPendingStreamTargets(ctx, streamName, baseTree, diffTargets)
    );
  }
  return {
    head: previewTarget.tip,
    streamName,
    diffTargets: runPerfSpan(
      perf,
      "vdiff:stream-preview:sort-targets",
      () => [...diffTargets.values()].sort((a, b) => depotToRepoRel(a.depotPath).localeCompare(depotToRepoRel(b.depotPath)))
    )
  };
}
async function resolveStreamTipSha(repoRoot, streamName, fallback) {
  if (streamName === DEFAULT_STREAM) {
    return fallback;
  }
  const direct = pal.history.revParse(streamName, repoRoot);
  if (direct) {
    return direct;
  }
  const streamRef = pal.history.revParse(`refs/sd/streams/${streamName}`, repoRoot);
  if (streamRef) {
    return streamRef;
  }
  const refs = pal.history.revParse(`refs/heads/${streamName}`, repoRoot);
  if (refs) {
    return refs;
  }
  return fallback;
}
async function resolveRequestedStreamName(ctx, streamName) {
  if (streamName === ".") {
    let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
    if (streams.current[ctx.wtName] === void 0) {
      streams = await mutateStreams(ctx.workspaceDir, (s) => {
        if (s.current[ctx.wtName] === void 0) {
          s.current[ctx.wtName] = DEFAULT_STREAM;
        }
      });
    }
    return currentStream(streams, ctx.wtName);
  }
  return streamName;
}
function resolveStreamOrigin(ctx, streamName) {
  const registry = readGlobalSidequests(ctx.homeDir);
  const entry = Object.values(registry.sidequests).find(
    (sidequest) => sidequest.stream === streamName && sidequest.state !== "orphaned"
  );
  return { baseSha: entry?.baseSha ?? null, originRef: entry?.originRef ?? null };
}
function makeEmptyTree(repoRoot) {
  const r = pal.commit.mktree(repoRoot);
  if (r.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not construct an empty tree for ${repoRoot}: ${r.stderr.trim()}` });
  }
  return r.stdout.trim();
}
async function shouldOverlayPendingForStream(ctx, streamName, streamTip, currentTip) {
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === void 0) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === void 0) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const activeStream = currentStream(streams, ctx.wtName);
  return streamName === activeStream || streamTip !== null && currentTip !== null && streamTip === currentTip;
}
function overlayPendingStreamTargets(ctx, _streamName, baseTree, diffTargets) {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  for (const [cl, ch] of orderedChangelists(pending.changelists)) {
    for (const f of ch.files) {
      const repoRel = depotToRepoRel(f.depotPath);
      const baseBlob = readTreeBlob(ctx.repoRoot, baseTree, repoRel);
      const targetBlob = f.action === "delete" || !fs.existsSync(f.workspacePath) ? null : fs.readFileSync(f.workspacePath);
      if (baseBlob === null && targetBlob === null) {
        diffTargets.delete(repoRel);
        continue;
      }
      if (baseBlob !== null && targetBlob !== null && baseBlob.equals(targetBlob)) {
        diffTargets.delete(repoRel);
        continue;
      }
      diffTargets.set(repoRel, {
        depotPath: f.depotPath,
        workspacePath: f.workspacePath,
        action: baseBlob === null ? "add" : targetBlob === null ? "delete" : "edit",
        type: f.type,
        baseBlob: baseBlob ?? void 0,
        targetBlob: targetBlob ?? void 0,
        // Keep the real pending CL so multi-CL chrome can group files.
        change: cl || DEFAULT_CL
      });
    }
  }
}
function readTreeBlob(repoRoot, treeish, repoRel) {
  const r = pal.objects.showBlob(`${treeish}:${repoRel}`, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout;
}
function runPerfSpan(perf, name, callback) {
  if (!perf) {
    return callback();
  }
  perf.startSpan(name);
  try {
    return callback();
  } finally {
    perf.endSpan(name);
  }
}
async function runPerfSpanAsync(perf, name, callback) {
  if (!perf) {
    return callback();
  }
  perf.startSpan(name);
  try {
    return await callback();
  } finally {
    perf.endSpan(name);
  }
}
function startPerfMilestone(perf, name) {
  if (!perf) {
    return void 0;
  }
  perf.startSpan(name);
  return () => perf.endSpan(name);
}
function asResultValue(value) {
  return (
    /* SAFETY: asserted as never. */
    value
  );
}
function firstDescriptionLine(description) {
  for (const line of description.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed) {
      return trimmed;
    }
  }
  return "";
}
function changeHeader(cl, changelist) {
  const desc = firstDescriptionLine(changelist.description);
  const suffix = desc ? `: ${desc}` : "";
  return `==== Change ${cl}${suffix} ====

`;
}
function orderedChangelists(changelists) {
  return Object.entries(changelists).filter(([, changelist]) => changelist.files.length > 0).sort(([left], [right]) => {
    if (left === DEFAULT_CL && right !== DEFAULT_CL) {
      return 1;
    }
    if (right === DEFAULT_CL && left !== DEFAULT_CL) {
      return -1;
    }
    return left < right ? -1 : left > right ? 1 : 0;
  });
}

export {
  expandVdiffRecords,
  registerDiff,
  buildStreamPreviewManifestRecords,
  buildStreamPreviewFileRecords,
  buildDiffResultSet,
  orderedChangelists
};
