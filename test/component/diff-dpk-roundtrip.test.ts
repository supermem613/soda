import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { buildContext } from "../../src/context.js";
import { buildDiffResultSet } from "../../src/commands/diff.js";
import { formatResult } from "../../src/formatters/index.js";
import { transformDiffBundleToDpk } from "../../src/diff/dpkTransform.js";
import { decodeManifest, encodeManifest, facetNames, facetStem } from "../../src/pack/manifest.js";
import { buildMeta } from "../../src/pack/pending.js";
import { readArchive, writeArchive } from "../../src/pack/zip.js";
import { registerPack } from "../../src/commands/pack.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

function patchStdout() {
  const chunks: string[] = [];
  const orig = process.stdout.write.bind(process.stdout);
  process.stdout.write = /* SAFETY: asserted as typeof process.stdout.write. */ ((chunk: string | Uint8Array, encoding?: BufferEncoding | ((err?: Error) => void), cb?: (err?: Error) => void) => {
    if (isRuntimeString(chunk)) {
      chunks.push(chunk);
    } else if (chunk instanceof Uint8Array) {
      chunks.push(Buffer.from(chunk).toString("utf8"));
    }
    if (isRuntimeFunction(encoding)) {
      encoding();
    } else if (isRuntimeFunction(cb)) {
      cb();
    }
    return true;
  }) as typeof process.stdout.write;
  return {
    chunks,
    restore: () => {
      process.stdout.write = orig;
    },
  };
}

async function createPendingDpk(repo: TestRepo, outPath: string): Promise<void> {
  const patched = patchStdout();
  try {
    await registerPack({ workingDir: repo.cwd })("default", /* SAFETY: asserted as never. */ { o: outPath } as never);
  } finally {
    patched.restore();
  }
}

async function buildCanonicalBundleFromDpk(repoRoot: string, dpkPath: string): Promise<JsonObject[]> {
  const archive = await readArchive(dpkPath);
  const manifestText = archive.get("_MANIFEST")?.toString("utf8");
  assert.ok(manifestText, "pack manifest is present");
  const manifest = decodeManifest(manifestText);
  const bundle = [];
  for (const record of manifest.records) {
    const stem = facetStem(record.seqno, record.depotSpec, record.baseRev);
    const names = facetNames(stem);
    const pathValue = record.depotSpec.replace(/^\/\/depot\//, "");
    const bundleRecord: JsonObject = {
      kind: "file",
      path: pathValue,
      action: record.action,
      format: record.type,
      type: record.type,
      ocd: record.ocd,
      depotSpec: record.depotSpec,
      baseRev: record.baseRev,
      mappedSpec: record.mappedSpec,
    };
    if (record.ocd.charAt(0) === "o") {
      const origBytes = archive.get(names.orig);
      assert.ok(origBytes, `orig facet exists for ${record.depotSpec}`);
      bundleRecord.orig = { kind: "inline", content: origBytes.toString("utf8"), path: record.depotSpec, encoding: "utf8" };
    }
    if (record.ocd.charAt(1) === "c") {
      const changedBytes = archive.get(names.changed);
      assert.ok(changedBytes, `changed facet exists for ${record.depotSpec}`);
      bundleRecord.changed = { kind: "inline", content: changedBytes.toString("utf8"), path: record.depotSpec, encoding: "utf8" };
    }
    bundle.push(bundleRecord);
  }
  return bundle;
}

async function packBundleToDpk(bundlePath: string, repoRoot: string, outPath: string): Promise<void> {
  const transform = transformDiffBundleToDpk(bundlePath);
  const meta = await buildMeta(repoRoot, "canonical bundle", path.join(repoRoot, ".sd"));
  const manifestText = encodeManifest(meta, transform.records);
  await writeArchive(outPath, [{ name: "_MANIFEST", data: Buffer.from(manifestText, "utf8") }, ...transform.entries]);
}

async function bundleFromWorkspaceDiff(repo: TestRepo): Promise<JsonObject[]> {
  const ctx = await buildContext({ cwd: repo.cwd, globals: { workingDir: repo.cwd } });
  const rs = await buildDiffResultSet(ctx, [], {}, true);
  const payload = /* SAFETY: asserted as Array<JsonObject>. */ JSON.parse(formatResult(rs)).data as Array<JsonObject>;
  return payload
    .filter((record) => record.kind === "file")
    .map((record) => {
      let ocd = record.ocd;
      if (!isRuntimeString(ocd) || ocd.length !== 3) {
        if (record.action === "add") {
          ocd = "_c_";
        } else if (record.action === "delete") {
          ocd = record.type === "binary" ? "___" : "o__";
        } else {
          ocd = "oc_";
        }
      }
      return {
        ...record,
        ocd,
        mappedSpec: record.depotSpec,
      };
    });
}

interface PackEnvelopeRef {
  kind?: string;
  ref?: string;
}

interface PackEnvelopeRow {
  kind?: string;
  previewKind?: string;
  readOnly?: boolean;
  orig?: PackEnvelopeRef;
  changed?: PackEnvelopeRef;
  bundleStore?: {
    entries?: Record<string, PackEnvelopeRef>;
  };
}

describe("diff bundle / DPK round trip", () => {
  it("round-trips a DPK through a canonical diff bundle back into an applyable DPK", async () => {
    const source = new TestRepo({ seed: [["a.txt", "before\n", "init"]] });
    const target = new TestRepo({ seed: [["a.txt", "before\n", "init"]] });
    try {
      await source.open("edit", ["a.txt"], { content: "after\n" });

      const sourceDpk = path.join(source.cwd, "source.dpk");
      await createPendingDpk(source, sourceDpk);

      const bundlePath = path.join(source.cwd, "bundle.json");
      const bundle = await buildCanonicalBundleFromDpk(source.cwd, sourceDpk);
      fs.writeFileSync(bundlePath, JSON.stringify(bundle));

      const repackedDpk = path.join(source.cwd, "repacked.dpk");
      await packBundleToDpk(bundlePath, source.cwd, repackedDpk);

      const apply = await target.runSd(["apply", repackedDpk]);
      assert.equal(apply.status, 0, apply.stderr || apply.stdout);
      assert.equal(target.readFile("a.txt"), "after\n");
    } finally {
      source.destroy();
      target.destroy();
    }
  });

  it("packs a review-created canonical bundle with changed facets into an applyable DPK", async () => {
    const source = new TestRepo({ seed: [["a.txt", "before\n", "init"]] });
    const target = new TestRepo({ seed: [["a.txt", "before\n", "init"]] });
    try {
      await source.open("edit", ["a.txt"], { content: "after\n" });

      const bundlePath = path.join(source.cwd, "review-bundle.json");
      const bundle = await bundleFromWorkspaceDiff(source);
      assert.ok(bundle.some((record) => record.changed), "bundle includes changed facet data");
      fs.writeFileSync(bundlePath, JSON.stringify(bundle));

      const outPath = path.join(source.cwd, "review.dpk");
      await packBundleToDpk(bundlePath, source.cwd, outPath);

      const apply = await target.runSd(["apply", outPath]);
      assert.equal(apply.status, 0, apply.stderr || apply.stdout);
      assert.equal(target.readFile("a.txt"), "after\n");

      const archive = await readArchive(outPath);
      const manifestText = archive.get("_MANIFEST")?.toString("utf8");
      assert.ok(manifestText, "packed DPK has a manifest");
      const manifest = decodeManifest(manifestText);
      assert.equal(manifest.records[0].ocd, "oc_");
    } finally {
      source.destroy();
      target.destroy();
    }
  });

  it("packs a read-only revrange envelope with bundle references without modifying its input", async () => {
    const baseContent = `base\n${"b".repeat(16 * 1024)}`;
    const changedContent = `changed\n${"c".repeat(16 * 1024)}`;
    const source = new TestRepo({ seed: [["large.txt", baseContent, "base"]] });
    const target = new TestRepo({ seed: [["large.txt", baseContent, "base"]] });
    try {
      const base = source.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const tip = source.externalCommit("large.txt", changedContent, "large range change");

      const diff = await source.runSd(["diff", "-i", base, "-t", tip]);
      assert.equal(diff.status, 0, `${diff.stdout}\n${diff.stderr}`);
      const envelope = /* SAFETY: sd diff stdout is a JSON result envelope. Later asserts check ok, command, and row fields. */ JSON.parse(diff.stdout) as {
        ok: boolean;
        command: string;
        data: PackEnvelopeRow[];
      };
      assert.equal(envelope.ok, true);
      assert.equal(envelope.command, "diff");
      const meta = envelope.data.find((record) => record.kind === "meta");
      assert.equal(meta?.previewKind, "revrange");
      assert.equal(meta?.readOnly, true);
      const file = envelope.data.find((record) => record.kind === "file");
      assert.equal(file?.readOnly, true);
      const orig = file?.orig;
      const changed = file?.changed;
      assert.equal(orig?.kind, "bundleRef");
      assert.equal(changed?.kind, "bundleRef");
      assert.ok(orig?.ref);
      assert.ok(changed?.ref);

      const inputPath = path.join(source.cwd, "revrange.json");
      const inputBytes = Buffer.from(diff.stdout, "utf8");
      fs.writeFileSync(inputPath, inputBytes);
      const inputBeforePack = fs.readFileSync(inputPath);
      const dpkPath = path.join(source.cwd, "revrange.dpk");
      const pack = await source.runSd(["pack", "-p", inputPath, "-o", dpkPath]);
      assert.equal(pack.status, 0, `${pack.stdout}\n${pack.stderr}`);
      const bundleStore = meta?.bundleStore;
      assert.deepEqual(Object.keys(bundleStore?.entries ?? {}).sort(), [orig.ref, changed.ref].sort());
      assert.deepEqual(fs.readFileSync(inputPath), inputBeforePack);

      const apply = await target.runSd(["apply", dpkPath]);
      assert.equal(apply.status, 0, `${apply.stdout}\n${apply.stderr}`);
      assert.equal(target.readFile("large.txt"), changedContent);
    } finally {
      source.destroy();
      target.destroy();
    }
  });
});
