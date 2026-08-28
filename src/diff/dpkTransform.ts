import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { SodaError } from "../errors.js";
import { diffHunks } from "../git/diff.js";
import { depotToRepoRel } from "../runtime.js";
import { decodeManifest, facetNames, facetStem, type PackRecord } from "../pack/manifest.js";
import { readArchive, type DpkEntry } from "../pack/zip.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

export interface DiffBundleTransformResult {
  records: PackRecord[];
  entries: DpkEntry[];
  description?: string;
}

export function transformDiffBundleToDpk(bundlePath: string): DiffBundleTransformResult {
  const resolvedPath = path.isAbsolute(bundlePath) ? bundlePath : path.resolve(process.cwd(), bundlePath);
  if (!fs.existsSync(resolvedPath)) {
    throw new SodaError({ sdMessage: `soda: cannot open ${bundlePath}: file not found` });
  }

  const parsed = JSON.parse(fs.readFileSync(resolvedPath, "utf8"));
  const rawRecords = extractBundleRecords(parsed);
  const records: PackRecord[] = [];
  const entries: DpkEntry[] = [];

  let seq = 0;
  for (const rawRecord of rawRecords) {
    const fields = toFieldMap(rawRecord);
    const kind = isRuntimeString(fields.kind) ? fields.kind : undefined;
    if (kind === "meta") {
      continue;
    }
    const action = normalizeAction(fields.action);
    if (!action) {
      continue;
    }

    const type = normalizeType(fields.format ?? fields.type);
    const ocd = normalizeOcd(fields.ocd, action, type);
    const depotSpec = normalizeDepotSpec(fields.depotSpec ?? fields.path);
    const baseRev = normalizeBaseRev(fields.baseRev, action);
    const mappedSpec = normalizeDepotSpec(fields.mappedSpec ?? depotSpec);

    const orig = readFacetData(fields, "orig");
    const changed = readFacetData(fields, "changed");
    const hasOrig = ocd.charAt(0) === "o" ? orig !== null : true;
    const hasChanged = ocd.charAt(1) === "c" ? changed !== null : true;
    if (!hasOrig || !hasChanged) {
      continue;
    }

    const record: PackRecord = {
      seqno: seq,
      action,
      type,
      ocd,
      depotSpec,
      baseRev,
      mappedSpec,
    };
    records.push(record);

    const stem = facetStem(seq, depotSpec, baseRev);
    const names = facetNames(stem);
    if (ocd.charAt(0) === "o") {
      entries.push({ name: names.orig, data: orig! });
    }
    if (ocd.charAt(1) === "c") {
      entries.push({ name: names.changed, data: changed! });
    }
    seq++;
  }

  return {
    records,
    entries,
    description: describeBundle(parsed),
  };
}

export async function buildDpkDiffResultSet(
  baseDir: string,
  dpkPath: string,
  bundle: boolean,
): Promise<ResultSet> {
  const resolvedPath = path.isAbsolute(dpkPath) ? dpkPath : path.resolve(baseDir, dpkPath);
  if (!fs.existsSync(resolvedPath)) {
    throw new SodaError({ sdMessage: `soda: cannot open ${dpkPath}: file not found` });
  }

  const archive = await readArchive(resolvedPath);
  const manifestEntry = findManifestEntry(archive, resolvedPath);
  const manifest = decodeManifest(manifestEntry.buffer.toString("utf8"));
  const rs = new ResultSet("diff");

  if (bundle) {
    rs.addRecord(
      [
        { tag: "kind", value: "meta" },
        { tag: "source", value: "dpk" },
        { tag: "readOnly", value: true },
        { tag: "archive", value: resolvedPath },
      ],
      `dpk ${path.basename(resolvedPath)}`,
    );
  }

  for (const record of manifest.records) {
    const repoRel = depotToRepoRel(record.depotSpec);
    // Only edit/add/delete text or binary records reconstruct into a unified
    // diff. Non-canonical actions and exotic legacy filetypes (utf16, apple,
    // symlink, xbinary) cannot be rendered as hunks, so they are surfaced
    // opaque rather than mis-diffed as UTF-8.
    const reconstructable =
      isCanonicalRecord(record) && (record.type === "text" || record.type === "binary");
    if (!reconstructable) {
      const opaqueData = JSON.stringify({
        seqno: record.seqno,
        action: record.action,
        type: record.type,
        ocd: record.ocd,
        depotSpec: record.depotSpec,
        baseRev: record.baseRev,
        mappedSpec: record.mappedSpec,
        facetStem: facetStem(record.seqno, record.depotSpec, record.baseRev),
      });
      const fields = [
        ...(bundle ? [{ tag: "kind", value: "opaque" }] : []),
        { tag: "path", value: repoRel },
        { tag: "opaqueType", value: "record" },
        { tag: "opaqueData", value: opaqueData },
      ];
      rs.addRecord(fields, `opaque ${repoRel}`);
      continue;
    }

    const names = facetNames(facetStem(record.seqno, record.depotSpec, record.baseRev));
    const origEntry = archive.get(names.orig);
    const changedEntry = archive.get(names.changed);
    // v6 packs advertise facet presence in `ocd`. Legacy v1-v3 packs omit that
    // field, so fall back to the archive entries actually present. This also
    // avoids reading charAt on an empty ocd.
    const hasOrig = record.ocd ? record.ocd.charAt(0) === "o" : origEntry !== undefined;
    const hasChanged = record.ocd ? record.ocd.charAt(1) === "c" : changedEntry !== undefined;
    const origBuf = hasOrig ? (origEntry ?? Buffer.alloc(0)) : Buffer.alloc(0);
    const changedBuf = hasChanged ? (changedEntry ?? Buffer.alloc(0)) : Buffer.alloc(0);
    // Normalize CRLF to LF so EOL-only changes are ignored.
    const normalizedOrigBuf = record.type === "binary" ? origBuf : Buffer.from(origBuf.toString("utf8").replace(/\r\n/g, "\n"));
    const normalizedChangedBuf = record.type === "binary" ? changedBuf : Buffer.from(changedBuf.toString("utf8").replace(/\r\n/g, "\n"));
    const diffBody = record.type === "binary" ? "" : diffHunks(normalizedOrigBuf, normalizedChangedBuf);
    let additions = 0;
    let deletions = 0;
    for (const line of diffBody.split("\n")) {
      if (line.startsWith("+")) {
        additions += 1;
      } else if (line.startsWith("-")) {
        deletions += 1;
      }
    }

    const fields = [
      ...(bundle ? [{ tag: "kind", value: "file" }] : []),
      { tag: "path", value: repoRel },
      { tag: "readOnly", value: true },
      { tag: "action", value: record.action },
      { tag: "oldPath", value: repoRel },
      { tag: "newPath", value: repoRel },
      { tag: "format", value: record.type },
      { tag: "additions", value: additions },
      { tag: "deletions", value: deletions },
      { tag: "diff", value: diffBody },
      { tag: "type", value: record.type },
      ...(record.ocd ? [{ tag: "ocd", value: record.ocd }] : []),
      { tag: "depotSpec", value: record.depotSpec },
      { tag: "baseRev", value: record.baseRev },
      { tag: "mappedSpec", value: record.mappedSpec },
      { tag: "passthrough", value: describeFacetPresence(archive, record) },
    ];
    rs.addRecord(fields, `${record.action} ${repoRel}`);
  }

  return rs;
}

function isCanonicalRecord(record: PackRecord): boolean {
  return record.action === "edit" || record.action === "add" || record.action === "delete";
}

function extractBundleRecords<TUnparsed>(bundle: TUnparsed): unknown[] {
  if (Array.isArray(bundle)) {
    return bundle;
  }
  if (bundle && isObjectOrNull(bundle)) {
    const container = /* SAFETY: asserted as JsonObject. */ bundle as JsonObject;
    for (const key of ["records", "items", "results", "resultSet", "entries"]) {
      const value = container[key];
      if (Array.isArray(value)) {
        return value;
      }
    }
    if (isObjectOrNull(container.record) && container.record !== null) {
      return [container.record];
    }
  }
  return [];
}

function toFieldMap<TUnparsed>(record: TUnparsed): JsonObject {
  if (!record || !isObjectOrNull(record)) {
    return {};
  }
  if (Array.isArray(record)) {
    return record.reduce<JsonObject>((acc, entry) => {
      if (entry && isObjectOrNull(entry)) {
        const field = /* SAFETY: asserted as JsonObject. */ entry as JsonObject;
        const tag = isRuntimeString(field.tag) ? field.tag : undefined;
        if (tag !== undefined) {
          acc[tag] = field.value;
        }
      }
      return acc;
    }, {});
  }
  return /* SAFETY: asserted as JsonObject. */ record as JsonObject;
}

function normalizeAction<TUnparsed>(action: TUnparsed): PackRecord["action"] | null {
  if (action === "add" || action === "edit" || action === "delete") {
    return /* SAFETY: asserted as PackRecord["action"]. */ action as PackRecord["action"];
  }
  return null;
}

function normalizeType<TUnparsed>(type: TUnparsed): PackRecord["type"] {
  return type === "binary" ? "binary" : "text";
}

function normalizeOcd<TUnparsed>(ocd: TUnparsed, action: PackRecord["action"], type: PackRecord["type"]): string {
  if (isRuntimeString(ocd) && ocd.length >= 2) {
    return ocd;
  }
  switch (action) {
    case "add":
      return "_c_";
    case "edit":
      return "oc_";
    case "delete":
      return type === "binary" ? "___" : "o__";
    default:
      return "";
  }
}

function normalizeDepotSpec<TUnparsed>(spec: TUnparsed): string {
  if (isRuntimeString(spec) && spec.length > 0) {
    if (spec.startsWith("//depot/")) {
      return spec;
    }
    return `//depot/${spec.replace(/^\/+/, "")}`;
  }
  return "";
}

function normalizeBaseRev<TUnparsed>(baseRev: TUnparsed, action: PackRecord["action"]): number {
  if (isRuntimeNumber(baseRev)) {
    return baseRev;
  }
  return action === "add" ? 0 : 1;
}

function describeBundle<TUnparsed>(bundle: TUnparsed): string | undefined {
  if (bundle && isObjectOrNull(bundle)) {
    const container = /* SAFETY: asserted as JsonObject. */ bundle as JsonObject;
    const description = container.description;
    if (isRuntimeString(description) && description.length > 0) {
      return description;
    }
    const meta = container.meta;
    if (meta && isObjectOrNull(meta)) {
      const metaDescription = (/* SAFETY: asserted as JsonObject. */ meta as JsonObject).description;
      if (isRuntimeString(metaDescription) && metaDescription.length > 0) {
        return metaDescription;
      }
    }
  }
  return undefined;
}

function readFacetData(fields: JsonObject, facet: "orig" | "changed"): Buffer | null {
  const candidates = [
    facet,
    `${facet}Data`,
    `${facet}Blob`,
    `${facet}Bytes`,
    `${facet}Content`,
    `${facet}Text`,
    `${facet}Value`,
    `${facet}Base64`,
  ];

  for (const key of candidates) {
    const value = fields[key];
    const data = decodeFacetValue(value);
    if (data !== null) {
      return data;
    }
  }

  const payload = fields.payload;
  if (payload && isObjectOrNull(payload)) {
    const nested = (/* SAFETY: asserted as JsonObject. */ payload as JsonObject)[facet];
    const data = decodeFacetValue(nested);
    if (data !== null) {
      return data;
    }
  }

  const facets = fields.facets;
  if (facets && isObjectOrNull(facets)) {
    const nested = (/* SAFETY: asserted as JsonObject. */ facets as JsonObject)[facet];
    const data = decodeFacetValue(nested);
    if (data !== null) {
      return data;
    }
  }

  return null;
}

function decodeFacetValue<TUnparsed>(value: TUnparsed): Buffer | null {
  if (value === undefined || value === null) {
    return null;
  }
  if (Buffer.isBuffer(value)) {
    return value;
  }
  if (value instanceof Uint8Array) {
    return Buffer.from(value);
  }
  if (Array.isArray(value)) {
    return Buffer.from(value);
  }
  if (isRuntimeString(value)) {
    const trimmed = value.trim();
    if (trimmed.length === 0) {
      return Buffer.alloc(0);
    }
    if (trimmed.startsWith("data:")) {
      const comma = trimmed.indexOf(",");
      if (comma >= 0) {
        const payload = trimmed.slice(comma + 1);
        return Buffer.from(payload, "base64");
      }
    }
    if (/^[A-Za-z0-9+/]+=*$/.test(trimmed) && trimmed.length % 4 === 0) {
      return Buffer.from(trimmed, "base64");
    }
    return Buffer.from(trimmed, "utf8");
  }
  if (isObjectOrNull(value)) {
    const container = /* SAFETY: asserted as JsonObject. */ value as JsonObject;
    if (isRuntimeString(container.base64)) {
      return Buffer.from(container.base64, "base64");
    }
    if (isRuntimeString(container.data)) {
      return Buffer.from(container.data, "utf8");
    }
    if (isRuntimeString(container.buffer)) {
      return Buffer.from(container.buffer, "utf8");
    }
    if (isRuntimeString(container.value)) {
      return Buffer.from(container.value, "utf8");
    }
    if (isRuntimeString(container.content)) {
      return Buffer.from(container.content, "utf8");
    }
  }
  return null;
}

function describeFacetPresence(archive: Map<string, Buffer>, record: PackRecord): string {
  const stem = facetStem(record.seqno, record.depotSpec, record.baseRev);
  const names = facetNames(stem);
  const present = Object.entries(names)
    .filter(([, name]) => archive.has(name))
    .map(([label, name]) => `${label}:${name}`);
  return present.join(",");
}

type FindManifestEntryResultContract = { buffer: Buffer };
function findManifestEntry(archive: Map<string, Buffer>, archivePath: string): FindManifestEntryResultContract {
  for (const [, buffer] of archive.entries()) {
    try {
      decodeManifest(buffer.toString("utf8"));
      return { buffer };
    } catch {
      // Try the next candidate entry. DPK facets are binary and should not
      // decode as a manifest; the first manifest-shaped entry wins.
    }
  }
  throw new SodaError({ sdMessage: `soda: cannot find a DPK manifest in ${archivePath}.` });
}
