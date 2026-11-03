import path from "node:path";

import { fs } from "../platform/hostFs.js";
import { mainGitDir } from "./head.js";
import { readLoose } from "./objectdb.js";
import {
  assertRepoRelativePath,
  catBlob,
  catFileFiltered,
  catFileFilteredAsync,
  forEachFilteredBlob,
  hashObjectForPath,
  hashObjectWrite,
  isGitAttributesPath,
  lookupBlobAt,
} from "./plumbing.js";
import { pal } from "./pal.js";

/**
 * Repo-relative POSIX path for an absolute worktree path. The filter plumbing
 * rejects backslashes and absolute paths, so callers that hold an absolute path
 * normalize through this before handing it to worktreeForm/writeWorktreeFiltered.
 */
export function toRepoRel(repoRoot: string, abs: string): string {
  return path.relative(repoRoot, abs).split(path.sep).join("/");
}

/**
 * Source for materialized worktree content: either an existing committed blob
 * (by sha) or raw bytes. Bytes are content in git's stored/blob form (for
 * example a merge-resolved buffer); they are stored verbatim into the object
 * store (no clean filter reapplied) and then smudged back out, so the
 * round-trip matches a native checkout even under a non-idempotent custom
 * clean filter.
 */
export type MaterializeSource = { blobSha: string } | { bytes: Buffer };

/**
 * Resolve a recorded have-revision to a blob sha before materialization. A
 * changelist entry's have-revision is "0", a blob sha, or the literal "head"
 * sentinel that `sd apply` stamps for every non-add entry. Git resolves that
 * sentinel as a rev to the HEAD commit, so it must become a blob sha before any
 * materialization. Every caller passing a recorded have-revision into
 * worktreeForm must route through this.
 */
export function resolveHaveBlob(haveRev: string, repoRel: string, repoRoot: string): string {
  if (haveRev.toLowerCase() !== "head") {
    return haveRev;
  }
  const blobSha = lookupBlobAt("HEAD", repoRel, repoRoot);
  if (blobSha === null) {
    throw new Error(`cannot resolve have-revision "head" to a blob for ${repoRel}`);
  }
  return blobSha;
}

/**
 * Committed content in the working-tree form git would write for repoRel: the
 * per-path smudge filter plus eol/autocrlf conversion applied. This is the
 * checkout-parity form that git compares the working tree against, so callers
 * that write it leave the path clean instead of falsely modified.
 */
export function worktreeForm(repoRoot: string, repoRel: string, src: MaterializeSource): Buffer {
  const sha = "blobSha" in src ? src.blobSha : hashObjectWrite(src.bytes, repoRoot);
  // Shape alone is not enough: a commit oid is also 40 hex chars, and
  // `git cat-file --filters` still exits 0 on it, writing commit-object text
  // over the tracked file. Reject non-blob object ids before materializing.
  if ("blobSha" in src) {
    assertBlobObjectId(sha, repoRel, repoRoot);
  }
  return catFileFiltered(sha, repoRel, repoRoot);
}

/**
 * Working-tree content in the form git stores for repoRel: the per-path clean
 * filter plus eol conversion applied. This is the counterpart of worktreeForm,
 * for content that was assembled in checkout form but is handed to a consumer
 * that expects stored blob form, such as a pack facet. Round-tripping through
 * the object store is what applies the filter, so the result matches the blob
 * git itself would record for these bytes at this path.
 */
export function blobForm(repoRoot: string, repoRel: string, bytes: Buffer): Buffer {
  return catBlob(hashObjectForPath(bytes, repoRoot, repoRel), repoRoot);
}

/**
 * Uncapped async twin of worktreeForm; use it when materializing a blob that
 * may exceed the synchronous git buffer cap.
 */
export async function worktreeFormAsync(repoRoot: string, repoRel: string, src: MaterializeSource): Promise<Buffer> {
  const sha = "blobSha" in src ? src.blobSha : hashObjectWrite(src.bytes, repoRoot);
  // Same commit-oid trap as worktreeForm: shape checks pass, object type must not.
  if ("blobSha" in src) {
    assertBlobObjectId(sha, repoRel, repoRoot);
  }
  return catFileFilteredAsync(sha, repoRel, repoRoot);
}

/** Materialize a blob whose object type was validated by a batch caller. */
export async function worktreeFormAsyncValidatedBlob(repoRoot: string, repoRel: string, blobSha: string): Promise<Buffer> {
  return catFileFilteredAsync(blobSha, repoRel, repoRoot);
}

/** Stream checkout-form content for worktree writes while preserving entry order. */
export async function forEachWorktreeForm<T extends { path: string; bytes: Buffer | null }>(
  repoRoot: string,
  entries: readonly T[],
  consume: (entry: T, bytes: Buffer | null) => void,
): Promise<void> {
  for (const entry of entries) {
    assertRepoRelativePath(entry.path);
  }

  const requests: Array<{ oid: string; path: string }> = [];
  const attributeBoundaries: number[] = [];
  for (const entry of entries) {
    const isAttributePath = isGitAttributesPath(entry.path);
    if (isAttributePath) {
      attributeBoundaries.push(requests.length);
    }
    if (entry.bytes !== null) {
      requests.push({ oid: hashObjectWrite(entry.bytes, repoRoot), path: entry.path });
    }
    if (isAttributePath) {
      attributeBoundaries.push(requests.length);
    }
  }

  let entryIndex = 0;
  let requestIndex = 0;
  const consumeDeletes = (): void => {
    while (entryIndex < entries.length && entries[entryIndex]!.bytes === null) {
      consume(entries[entryIndex]!, null);
      entryIndex += 1;
    }
  };
  const consumeFiltered = (request: { oid: string; path: string }, bytes: Buffer): void => {
    const expected = requests[requestIndex];
    const entry = entries[entryIndex];
    if (
      !expected ||
      expected.oid !== request.oid ||
      expected.path !== request.path ||
      !entry ||
      entry.bytes === null ||
      entry.path !== request.path
    ) {
      throw new Error(`filtered worktree form callback order mismatch for ${request.path}`);
    }
    consume(entry, bytes);
    entryIndex += 1;
    requestIndex += 1;
    consumeDeletes();
  };
  const consumeRequestSlice = async (start: number, end: number): Promise<void> => {
    if (start === end) {
      return;
    }
    if (end - start === 1) {
      const request = requests[start]!;
      // Hashing establishes blob type; one request keeps the existing singular fast path.
      consumeFiltered(
        request,
        await worktreeFormAsyncValidatedBlob(repoRoot, request.path, request.oid),
      );
      return;
    }
    await forEachFilteredBlob(requests.slice(start, end), repoRoot, consumeFiltered);
  };

  consumeDeletes();
  let sliceStart = 0;
  for (const boundary of attributeBoundaries) {
    consumeDeletes();
    await consumeRequestSlice(sliceStart, boundary);
    consumeDeletes();
    sliceStart = boundary;
  }
  consumeDeletes();
  await consumeRequestSlice(sliceStart, requests.length);
  consumeDeletes();

  if (entryIndex !== entries.length || requestIndex !== requests.length) {
    throw new Error("filtered worktree form did not consume every entry");
  }
}

/**
 * Write committed content to the worktree in git's checkout form for repoRel,
 * so soda-written files are byte-identical to a native `git checkout`. Writing
 * raw blob bytes instead bypasses git's eol/clean-smudge filters and leaves the
 * path spuriously modified on autocrlf, LFS, and custom-filter repos. Returns
 * the bytes written. File mode is left to the platform default so this does not
 * alter existing exec-bit behavior.
 */
export function writeWorktreeFiltered(repoRoot: string, repoRel: string, src: MaterializeSource): Buffer {
  const bytes = worktreeForm(repoRoot, repoRel, src);
  const abs = path.join(repoRoot, ...repoRel.split("/"));
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, bytes);
  return bytes;
}

/**
 * Performs only the worktree write half of materialization so callers can
 * classify a read failure and a write failure differently.
 */
export function writeWorktreeBytes(repoRoot: string, repoRel: string, bytes: Buffer): void {
  const abs = path.join(repoRoot, ...repoRel.split("/"));
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, bytes);
}

function isBlobIdHex(value: string): boolean {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}

function assertBlobObjectId(sha: string, repoRel: string, repoRoot: string): void {
  if (!isBlobIdHex(sha)) {
    throw new Error(`refusing to materialize ${repoRel} from ${sha}: not a blob id`);
  }
  // Prefer loose-object type when available so materialize under autocrlf does
  // not pay a cat-file -t spawn before the already-FS smudge path.
  try {
    const obj = readLoose(mainGitDir(repoRoot), sha.toLowerCase());
    if (obj) {
      if (obj.type !== "blob") {
        throw new Error(`refusing to materialize ${repoRel} from ${sha}: object type is ${obj.type}, not blob`);
      }
      return;
    }
  } catch (err) {
    if (err instanceof Error && err.message.startsWith("refusing to materialize")) {
      throw err;
    }
    // Fall through to git for packed/missing layouts.
  }
  // Route type checks through the pal facade so materialize stays outside the
  // raw git argv allow-list while still rejecting commit/tree oids before
  // cat-file --filters can overwrite the worktree with object text.
  const typed = pal.commit.catFileType(sha, repoRoot);
  if (typed.status !== 0) {
    throw new Error(`refusing to materialize ${repoRel} from ${sha}: not a readable git object`);
  }
  const objectType = typed.stdout.trim();
  if (objectType !== "blob") {
    throw new Error(`refusing to materialize ${repoRel} from ${sha}: object type is ${objectType}, not blob`);
  }
}
