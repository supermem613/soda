import fs from "node:fs";
import path from "node:path";
import { ResultSet, type ResultField } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { fileNotOpened, invalidPendingClName, SodaError } from "../errors.js";
import { buildDiffResultSet } from "./diff.js";
import { renderVdiffHtml, type VdiffRecord } from "../vdiff/html.js";
import { startVdiffServer } from "../vdiff/server.js";
import { launchVdiffWindow, type VdiffWindowLaunch } from "../vdiff/window.js";
import { formatErrorJson, formatResult } from "../formatters/index.js";
import { DEFAULT_CL, isValidPendingClName, type ChunkAssignment, type SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";
import { ensureChangelist, findOpenedFile, mutatePending, normalizePath } from "../sidecar/pending.js";
import { readHeadBlob } from "../chunks/reconstruct.js";
import { changeSegments, chunkSignature } from "../chunks/ownership.js";
import { revertOpenedFiles } from "./revert.js";
import { submitChangelist } from "./submit.js";

export function registerVdiff(globals: SdGlobalOpts) {
  return async (cmdOpts: { html?: string; fromDiff?: string; bundle?: string; stdin?: boolean }) => {
    const capturedDiffPath = cmdOpts.fromDiff ?? cmdOpts.bundle;
    if (capturedDiffPath || cmdOpts.stdin) {
      try {
        const bundle = cmdOpts.stdin
          ? readDiffJson(await readStdin(), "stdin")
          : readDiffFile(path.resolve(process.cwd(), capturedDiffPath ?? ""));
        const rs = cmdOpts.html
          ? writeHtmlResult(cmdOpts.html, bundle)
          : await serveResult(() => bundle, bundle.length);
        process.stdout.write(formatResult(rs, globals.outputFormat));
      } catch (err) {
        handleStandaloneError(err, globals);
      }
      return;
    }

    return runCommand("vdiff", globals, async (ctx) => {
      const getBundle = () => resultSetToRecords(buildDiffResultSet(ctx, [], {}, true));
      const bundle = getBundle();
      if (cmdOpts.html) {
        return writeHtmlResult(cmdOpts.html, bundle);
      }
      return serveResult(getBundle, bundle.length, (action) => handleVdiffAction(ctx, action, getBundle));
    });
  };
}

function writeHtmlResult(htmlPath: string, bundle: VdiffRecord[]): ResultSet {
  const outPath = path.resolve(process.cwd(), htmlPath);
  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, renderVdiffHtml(bundle), "utf8");

  const displayPath = path.relative(process.cwd(), outPath).split(path.sep).join("/") || outPath;
  const rs = new ResultSet("vdiff");
  rs.addRecord(
    [
      { tag: "path", value: displayPath },
      { tag: "mode", value: "html" },
      { tag: "recordCount", value: bundle.length },
    ],
    `${displayPath} - visual diff written`,
  );
  return rs;
}

async function serveResult(
  getBundle: () => VdiffRecord[] | Promise<VdiffRecord[]>,
  recordCount: number,
  handleAction?: (action: unknown) => Promise<VdiffRecord[]>,
): Promise<ResultSet> {
  const server = await startVdiffServer(getBundle, handleAction);
  const windowLaunch = await launchVdiffWindow(server.url);
  if (windowLaunch.closed) {
    void windowLaunch.closed.then(() => server.close());
  }
  const rs = new ResultSet("vdiff");
  rs.addRecord(
    [
      { tag: "url", value: server.url },
      { tag: "mode", value: windowLaunch.ok ? "window" : "server" },
      { tag: "window", value: windowLaunch.ok ? "launched" : "unavailable" },
      ...(windowLaunch.launcher ? [{ tag: "launcher", value: windowLaunch.launcher }] : []),
      ...(windowLaunch.pid ? [{ tag: "pid", value: windowLaunch.pid }] : []),
      { tag: "recordCount", value: recordCount },
    ],
    windowMessage(server.url, windowLaunch),
  );
  return rs;
}

function windowMessage(url: string, windowLaunch: VdiffWindowLaunch): string {
  if (windowLaunch.ok) {
    return `sd vdiff opened an app window with ${windowLaunch.launcher}.`;
  }
  return `sd vdiff serving ${url}\nCould not open an app window: ${windowLaunch.error ?? "unknown error"}\nOpen that URL manually. Press Ctrl+C to stop.`;
}

async function handleVdiffAction(
  ctx: SdContext,
  raw: unknown,
  getBundle: () => VdiffRecord[] | Promise<VdiffRecord[]>,
): Promise<VdiffRecord[]> {
  if (!isRecord(raw)) {
    throw new SodaError({ sdMessage: "soda: invalid vdiff action payload." });
  }
  if (raw.action === "reopen") {
    await moveFilesToChangelist(ctx, stringField(raw, "cl"), stringArrayField(raw, "files"));
    return getBundle();
  }
  if (raw.action === "chunk") {
    await moveChunkToChangelist(ctx, stringField(raw, "cl"), stringField(raw, "file"), numberField(raw, "line"));
    return getBundle();
  }
  if (raw.action === "revertCl") {
    await revertOpenedFiles(ctx, [], { c: stringField(raw, "cl"), a: true });
    return getBundle();
  }
  if (raw.action === "submitCl") {
    await submitChangelist(ctx, { c: stringField(raw, "cl") });
    return getBundle();
  }
  throw new SodaError({ sdMessage: `soda: unknown vdiff action ${String(raw.action)}.` });
}

async function moveFilesToChangelist(ctx: SdContext, target: string, files: string[]): Promise<void> {
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }
  if (files.length === 0) {
    throw new SodaError({ sdMessage: "soda: vdiff reopen action needs at least one file." });
  }

  await mutatePending(ctx.sidecarDir, ctx.wtName, (state) => {
    ensureChangelist(state, target === DEFAULT_CL ? DEFAULT_CL : target);
    const seen = new Set<string>();
    for (const file of files) {
      const abs = resolveFileArg(file, ctx);
      const key = normalizePath(abs);
      if (seen.has(key)) {
        continue;
      }
      seen.add(key);

      const opened = findOpenedFile(state, abs);
      if (!opened) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }
      if (opened.cl === target) {
        continue;
      }

      const src = state.changelists[opened.cl];
      src.files = src.files.filter((f) => normalizePath(f.workspacePath) !== key);
      src.updatedAt = new Date().toISOString();

      opened.file.auto = false;
      state.changelists[target].files.push(opened.file);
      state.changelists[target].updatedAt = new Date().toISOString();
    }
  });
}

async function moveChunkToChangelist(ctx: SdContext, target: string, file: string, line: number): Promise<void> {
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }
  if (line < 1) {
    throw new SodaError({ sdMessage: `soda: invalid line range ${line}-${line}.` });
  }

  const abs = resolveFileArg(file, ctx);
  const depot = toDepotPath(abs, ctx);
  const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
  if (!fs.existsSync(abs)) {
    throw new SodaError({ sdMessage: `soda: ${file} does not exist.` });
  }

  const headBytes = readHeadBlob(ctx.repoRoot, rel);
  if (headBytes === null) {
    throw new SodaError({ sdMessage: `soda: ${file} has no HEAD version; chunk assignment needs an existing text file.` });
  }
  const workBytes = fs.readFileSync(abs);
  const lo = line - 1;
  const hi = line;
  const selected = changeSegments(headBytes, workBytes).filter((segment) => {
    const segLo = segment.workStart;
    const segHi = segment.workStart + Math.max(segment.newLines.length, 1);
    return segLo < hi && lo < segHi;
  });
  if (selected.length === 0) {
    throw new SodaError({ sdMessage: `soda: no changed lines in ${file} within ${line}-${line}.` });
  }

  if (target === DEFAULT_CL) {
    await moveChunkToDefaultChangelist(ctx, depot, selected);
    return;
  }

  const assignments: ChunkAssignment[] = selected.map((segment) => ({
    headStart: segment.headStart,
    headLines: segment.headLines.length,
    cl: target,
    sig: chunkSignature(segment.headLines, segment.newLines),
  }));

  await mutatePending(ctx.sidecarDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership ?? {};
    const existing = ownership[depot] ?? [];
    const keep = existing.filter(
      (assignment) => !assignments.some((next) => next.headStart === assignment.headStart && next.headLines === assignment.headLines),
    );
    ownership[depot] = [...keep, ...assignments];
    state.chunkOwnership = ownership;

    ensureChangelist(state, target);
    const alreadyInTarget = state.changelists[target].files.some((f) => f.depotPath === depot);
    if (!alreadyInTarget) {
      const found = findOpenedFile(state, abs);
      state.changelists[target].files.push({
        workspacePath: abs,
        depotPath: depot,
        action: "edit",
        type: found?.file.type ?? "text",
        haveRev: found?.file.haveRev ?? "head",
        openedAt: new Date().toISOString(),
        auto: false,
      });
      state.changelists[target].updatedAt = new Date().toISOString();
    }
  });
}

async function moveChunkToDefaultChangelist(
  ctx: SdContext,
  depot: string,
  selected: Array<{ headStart: number; headLines: Buffer[]; newLines: Buffer[] }>,
): Promise<void> {
  await mutatePending(ctx.sidecarDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership;
    if (!ownership?.[depot]) {
      return;
    }
    const matches = (assignment: ChunkAssignment): boolean =>
      selected.some(
        (segment) =>
          (assignment.headStart === segment.headStart && assignment.headLines === segment.headLines.length) ||
          (assignment.sig !== undefined && assignment.sig === chunkSignature(segment.headLines, segment.newLines)),
      );
    const affectedCls = new Set(ownership[depot].filter(matches).map((assignment) => assignment.cl));
    const remaining = ownership[depot].filter((assignment) => !matches(assignment));
    if (remaining.length > 0) {
      ownership[depot] = remaining;
    } else {
      delete ownership[depot];
    }
    for (const cl of affectedCls) {
      const stillOwns = ownership[depot]?.some((assignment) => assignment.cl === cl);
      if (!stillOwns && state.changelists[cl]) {
        state.changelists[cl].files = state.changelists[cl].files.filter((file) => file.depotPath !== depot);
        state.changelists[cl].updatedAt = new Date().toISOString();
      }
    }
  });
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function stringField(record: Record<string, unknown>, key: string): string {
  const value = record[key];
  if (typeof value !== "string" || value.trim() === "") {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string.` });
  }
  return value.trim();
}

function stringArrayField(record: Record<string, unknown>, key: string): string[] {
  const value = record[key];
  if (!Array.isArray(value) || !value.every((item) => typeof item === "string" && item.trim() !== "")) {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string array.` });
  }
  return value.map((item) => item.trim());
}

function numberField(record: Record<string, unknown>, key: string): number {
  const value = record[key];
  if (typeof value !== "number" || !Number.isInteger(value)) {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be an integer.` });
  }
  return value;
}

function readDiffFile(diffPath: string): VdiffRecord[] {
  let text: string;
  try {
    text = fs.readFileSync(diffPath, "utf8");
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: cannot read sd diff JSON ${diffPath}: ${(err as Error).message}`,
    });
  }
  return readDiffJson(text, diffPath);
}

function readDiffJson(text: string, source: string): VdiffRecord[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: cannot parse sd diff JSON from ${source}: ${(err as Error).message}`,
    });
  }
  if (!isDiffEnvelope(parsed)) {
    throw new SodaError({
      sdMessage: `soda: ${source} is not sd diff JSON output.`,
      hint: "Capture one with: sd diff > diff.json",
    });
  }
  return parsed.data;
}

function readStdin(): Promise<string> {
  return new Promise((resolve, reject) => {
    let text = "";
    process.stdin.setEncoding("utf8");
    process.stdin.on("data", (chunk: string) => {
      text += chunk;
    });
    process.stdin.on("error", reject);
    process.stdin.on("end", () => {
      resolve(text);
    });
  });
}

function isDiffEnvelope(value: unknown): value is { ok: true; command: "diff"; data: VdiffRecord[] } {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const envelope = value as { ok?: unknown; command?: unknown; data?: unknown };
  return envelope.ok === true && envelope.command === "diff" && Array.isArray(envelope.data);
}

function handleStandaloneError(err: unknown, globals: SdGlobalOpts): never {
  if (err instanceof SodaError) {
    if (globals.outputFormat === "json") {
      process.stdout.write(formatErrorJson("vdiff", err));
    } else {
      process.stderr.write(`${err.sdMessage}\n`);
      if (err.hint) {
        process.stderr.write(`hint: ${err.hint}\n`);
      }
    }
    process.exit(err.exitCode);
  }
  const msg = err instanceof Error ? err.message : String(err);
  process.stderr.write(`soda: internal error: ${msg}\n`);
  process.exit(2);
}

function resultSetToRecords(rs: ResultSet): VdiffRecord[] {
  return rs.records.map((record) => {
    const out: VdiffRecord = {};
    for (const field of record.fields) {
      addField(out, field);
    }
    return out;
  });
}

function addField(out: VdiffRecord, field: ResultField): void {
  const existing = out[field.tag];
  if (existing === undefined) {
    out[field.tag] = field.value;
  } else if (Array.isArray(existing)) {
    existing.push(field.value);
  } else {
    out[field.tag] = [existing, field.value];
  }
}
