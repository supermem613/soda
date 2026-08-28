import { before, describe, it } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const srcDir = fileURLToPath(new URL("../../src", import.meta.url));
const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

// readHeadBlob returns HEAD in git's clean/blob form. That form only agrees with
// bytes read from the working tree on a repo with no eol conversion, no LFS and
// no custom filter. Chunk alignment, chunk synthesis and the line ranges
// persisted in pending.json are all expressed in checkout form, so feeding them
// a blob-form pre-image silently mis-segments the file. That has already caused
// commits that contained none of their edit, and reverts that discarded a
// sibling changelist's chunks.
//
// Every raw HEAD read is therefore listed here by its exact source line and must
// fall into one of two buckets. INTENTIONAL_BLOB is a decision: the consumer
// genuinely wants stored blob form. KNOWN_DEFERRED is debt: the consumer mixes
// forms and has not been repaired yet. The two are kept apart so debt can never
// be mistaken for a decision. A new raw read that is in neither bucket fails
// this test, which forces the choice to be made deliberately.
//
// The counts matter: two call sites in one file can share identical text, so an
// entry records how many occurrences of that line are accounted for.
type SiteCounts = Record<string, Record<string, number>>;

const INTENTIONAL_BLOB = {
  // Both read HEAD raw and then immediately convert with
  // worktreeFormAsync(repoRoot, rel, { bytes }) before comparing, which is the
  // documented way to compare against the checkout form just written. They use
  // the uncapped async twin because a restored blob may exceed the synchronous
  // git buffer cap, which previously failed a 264.8 MB restore outright.
  //
  // The edit and delete restores used to hold one such read each. They now
  // share confirmRestoredAgainstHead, which reaches this read only when the
  // restored blob differs from HEAD; when they match it compares the bytes it
  // already wrote and reads no HEAD at all.
  "src/commands/revert.ts": {
    "const headBlob = await readHeadBlobAsync(repoRoot, rel);": 1,
    "const headBytes = await readHeadBlobAsync(repoRoot, rel);": 1,
  },
  // Reached only for a path this invocation already proved no filter applies to,
  // where the smudge is the identity and the raw read is the correct fast path.
  // It exists because a path containing a newline cannot be addressed through
  // the batched tree read.
  "src/commands/diff.ts": {
    'return rel.includes("\\n") || rel.includes("\\r") ? readHeadBlob(ctx.repoRoot, rel) : headBlobs.get(rel) ?? null;': 1,
  },
  // The result is used only as a null test to choose between removing the path
  // and restoring it. The restore itself goes through pal.worktree.checkoutPath,
  // so git writes the checkout form and no byte comparison happens here.
  "src/commands/reconcileShared.ts": {
    "const liveHead = readHeadBlob(ctx.repoRoot, c.repoRel);": 1,
  },
  // Pack facets are stored in blob form on purpose. apply compares the orig
  // facet against a raw HEAD read and hands the changed facet to
  // writeWorktreeFiltered, whose byte source is documented as blob form. Storing
  // a facet in checkout form would double-smudge under a non-idempotent filter.
  "src/pack/pending.ts": {
    "const orig = readHeadBlobBuf(f.workspacePath, repoRoot);": 1,
  },
};

// Empty: every raw HEAD read that mixes forms has been repaired. A new entry
// here should be temporary and carry the reason it cannot be fixed yet.
const KNOWN_DEFERRED: SiteCounts = {};

// Calls to the shared reader and to any file-local duplicate of it. The async
// twin is included: it returns the same blob form and carries the same
// mis-segmentation hazard, so it must be listed just as deliberately.
const RAW_HEAD_CALL = /\breadHeadBlob(?:Buf|Async)?\s*\(/;
// The declarations themselves, which are not call sites.
const RAW_HEAD_DECL = /\bfunction\s+readHeadBlob(?:Buf|Async)?\b/;
// A bespoke HEAD blob read spelled inline rather than routed through the shared
// reader. Three exist and each is a duplicate of the same three lines, so they
// are listed individually: a fourth should be a deliberate decision, not a
// copy-paste.
const INLINE_HEAD_BLOB = /["'`]HEAD:/;

const INTENTIONAL_INLINE = {
  // The shared reader itself, and its uncapped async twin for blobs past the
  // synchronous git buffer cap.
  "src/chunks/reconstruct.ts": {
    "const r = pal.objects.showBlob(`HEAD:${repoRel}`, repoRoot);": 1,
    "const r = await pal.objects.showBlobAsync(`HEAD:${repoRel}`, repoRoot);": 1,
  },
  // Reads by workspace path to build the blob-form orig facet.
  "src/pack/pending.ts": {
    "const r = pal.objects.showBlob(`HEAD:${rel}`, repoRoot);": 1,
  },
  // apply compares HEAD against the pack's orig facet to detect a base-revision
  // mismatch. The facet is stored in blob form, so this comparison must stay in
  // blob form too; converting either side would break the equality check that
  // guards against applying a pack onto the wrong base.
  "src/commands/apply.ts": {
    "const r = pal.objects.showBlob(`HEAD:${rel}`, repoRoot);": 1,
  },
};

function walkTsFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkTsFiles(full));
    } else if (entry.isFile() && entry.name.endsWith(".ts")) {
      out.push(full);
    }
  }
  return out;
}

function relPath(file: string): string {
  return path.relative(repoRoot, file).split(path.sep).join("/");
}

function siteCount(map: SiteCounts, file: string, text: string): number {
  return map[file]?.[text] ?? 0;
}

function allowedCount(file: string, text: string): number {
  return siteCount(INTENTIONAL_BLOB, file, text) + siteCount(KNOWN_DEFERRED, file, text);
}

describe("mixed byte-form guard", () => {
  // One walk + one read of src. All three guards share the inventory so the
  // suite does not pay a second or third full-tree IO pass for the same files.
  let srcFiles: string[] = [];
  let linesByFile = new Map<string, string[]>();
  let rawHeadReads: SiteCounts = {};

  before(() => {
    srcFiles = walkTsFiles(srcDir);
    linesByFile = new Map();
    for (const file of srcFiles) {
      linesByFile.set(file, readFileSync(file, "utf8").split(/\r?\n/));
    }

    // Every raw HEAD read call site, as file -> exact source line -> occurrences.
    rawHeadReads = {};
    for (const file of srcFiles) {
      const rel = relPath(file);
      for (const line of linesByFile.get(file) ?? []) {
        const text = line.trim();
        if (!RAW_HEAD_CALL.test(text) || RAW_HEAD_DECL.test(text)) {
          continue;
        }
        rawHeadReads[rel] ??= {};
        rawHeadReads[rel][text] = (rawHeadReads[rel][text] ?? 0) + 1;
      }
    }
  });

  it("every raw HEAD read is either an intentional blob consumer or listed debt", () => {
    for (const [file, lines] of Object.entries(rawHeadReads)) {
      for (const [text, count] of Object.entries(lines)) {
        const allowed = allowedCount(file, text);
        assert.ok(
          allowed > 0,
          `unlisted raw HEAD read in ${file}: ${text}\n` +
            "Blob-form HEAD bytes must not reach chunk alignment or synthesis, which work in checkout form. " +
            "Use readHeadWorktreeForm, or add the site to INTENTIONAL_BLOB with the reason it wants stored blob form.",
        );
        assert.equal(
          count,
          allowed,
          `${file} has ${count} occurrences of "${text}" but ${allowed} are accounted for; ` +
            "update the guard lists so each raw HEAD read stays a deliberate choice.",
        );
      }
    }
  });

  it("the guard lists carry no entries that no longer exist", () => {
    for (const [label, table] of [
      ["INTENTIONAL_BLOB", INTENTIONAL_BLOB],
      ["KNOWN_DEFERRED", KNOWN_DEFERRED],
    ] as const) {
      for (const [file, lines] of Object.entries(table)) {
        for (const text of Object.keys(lines)) {
          assert.ok(
            (rawHeadReads[file]?.[text] ?? 0) > 0,
            `${label} lists ${file}: ${text}, which no longer exists; remove the stale entry.`,
          );
        }
      }
    }
  });

  it("HEAD blob reads are spelled through a listed reader, not copied inline", () => {
    for (const file of srcFiles) {
      const rel = relPath(file);
      for (const line of linesByFile.get(file) ?? []) {
        const text = line.trim();
        if (!INLINE_HEAD_BLOB.test(text)) {
          continue;
        }
        assert.ok(
          siteCount(INTENTIONAL_INLINE, rel, text) > 0,
          `inline HEAD blob read in ${rel}: ${text}\n` +
            "Route it through readHeadWorktreeForm, or through readHeadBlob if stored blob form is genuinely wanted.",
        );
      }
    }
  });
});
