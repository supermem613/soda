import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  decodeManifest,
  facetNames,
  facetStem
} from "./chunk-WS73DXWQ.js";
import {
  readArchive
} from "./chunk-QCC7B5UR.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  depotToRepoRel
} from "./chunk-IPXSZ7BA.js";
import {
  diffTokens,
  pal,
  readBlobsAtBatch
} from "./chunk-EV4QPXXP.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/diff/bundleStore.ts
import crypto from "node:crypto";
var INLINE_MAX_BYTES = 16 * 1024;
function createBundleStore() {
  return { entries: {} };
}
function buildContentReference(bytes, depotPath, fallbackPath, bundleStore) {
  if (!bytes) {
    return null;
  }
  const sha256 = crypto.createHash("sha256").update(bytes).digest("hex");
  const size = bytes.length;
  if (shouldInlineContent(bytes)) {
    return (
      /* SAFETY: asserted as SdDiffContentReference. */
      {
        kind: "inline",
        content: bytes.toString("utf8"),
        path: depotPath,
        encoding: "utf8",
        sha256,
        size
      }
    );
  }
  const store = bundleStore ?? createBundleStore();
  const ref = `content:${sha256}:${size}`;
  const entry = store.entries[ref];
  if (!entry) {
    const isText = !bytes.includes(0);
    store.entries[ref] = {
      kind: isText ? "inline" : "opaque",
      content: isText ? bytes.toString("utf8") : bytes.toString("base64"),
      path: fallbackPath,
      encoding: isText ? "utf8" : "base64",
      sha256,
      size
    };
  }
  return (
    /* SAFETY: asserted as SdDiffContentReference. */
    {
      kind: "bundleRef",
      ref,
      path: fallbackPath,
      encoding: bytes.includes(0) ? "base64" : "utf8",
      sha256,
      size
    }
  );
}
function toTextContent(bytes) {
  if (!bytes || !shouldInlineContent(bytes)) {
    return null;
  }
  return bytes.toString("utf8");
}
function toFullText(bytes) {
  if (!bytes || bytes.includes(0)) {
    return null;
  }
  return bytes.toString("utf8");
}
function resolveContentReferences(value, bundleStore) {
  return (
    /* SAFETY: asserted as T. */
    resolveContentReferencesImpl(value, bundleStore)
  );
}
function readDiffBundleStore(value) {
  if (!value || Array.isArray(value) || !isObjectOrNull(value)) {
    return void 0;
  }
  const rawEntries = value.entries;
  if (!rawEntries || Array.isArray(rawEntries) || !isObjectOrNull(rawEntries)) {
    return void 0;
  }
  const entries = {};
  for (const [key, rawEntry] of Object.entries(rawEntries)) {
    if (!rawEntry || Array.isArray(rawEntry) || !isObjectOrNull(rawEntry)) {
      continue;
    }
    const kind = rawEntry.kind;
    const encoding = rawEntry.encoding;
    if (kind !== "inline" && kind !== "opaque" || encoding !== "utf8" && encoding !== "base64") {
      continue;
    }
    if (!isRuntimeString(rawEntry.content) || !isRuntimeString(rawEntry.path) || !isRuntimeString(rawEntry.sha256) || !isRuntimeNumber(rawEntry.size)) {
      continue;
    }
    entries[key] = {
      kind,
      content: rawEntry.content,
      path: rawEntry.path,
      encoding,
      sha256: rawEntry.sha256,
      size: rawEntry.size
    };
  }
  return { entries };
}
function resolveContentReferencesImpl(value, bundleStore) {
  if (Array.isArray(value)) {
    return value.map((item) => resolveContentReferencesImpl(item, bundleStore));
  }
  if (value && isObjectOrNull(value)) {
    const record = (
      /* SAFETY: asserted as JsonObject. */
      value
    );
    if (record.kind === "bundleRef" && isRuntimeString(record.ref)) {
      const entry = bundleStore?.entries[record.ref];
      if (entry) {
        return {
          ...entry,
          path: isRuntimeString(record.path) ? record.path : entry.path,
          encoding: entry.encoding,
          sha256: entry.sha256,
          size: entry.size
        };
      }
    }
    const next = {};
    const nestedStore = readDiffBundleStore(record.bundleStore) ?? bundleStore;
    for (const [key, child] of Object.entries(record)) {
      if (key === "bundleStore") {
        continue;
      }
      next[key] = resolveContentReferencesImpl(child, nestedStore);
    }
    return next;
  }
  return (
    /* SAFETY: asserted as JsonValue. */
    value
  );
}
function shouldInlineContent(bytes) {
  return !bytes.includes(0) && bytes.length <= INLINE_MAX_BYTES;
}

// src/diff/dpkTransform.ts
import path from "node:path";

// src/git/diff.ts
function splitLines(buf) {
  const s = buf.toString("utf8");
  if (s.length === 0) {
    return [];
  }
  const lines = [];
  let start = 0;
  for (let i = 0; i < s.length; i += 1) {
    if (s[i] === "\n") {
      lines.push(s.slice(start, i + 1));
      start = i + 1;
    }
  }
  if (start < s.length) {
    lines.push(s.slice(start));
  }
  return lines;
}
function myers(a, b) {
  const ops = [];
  let i = 0;
  let j = 0;
  for (const op of diffTokens(a, b)) {
    if (op === "=") {
      ops.push({ t: "=", s: a[i] });
      i += 1;
      j += 1;
    } else if (op === "-") {
      ops.push({ t: "-", s: a[i] });
      i += 1;
    } else {
      ops.push({ t: "+", s: b[j] });
      j += 1;
    }
  }
  return ops;
}
var FUNC = /^[A-Za-z$_]/;
function capHeading(text) {
  if (Buffer.byteLength(text, "utf8") <= HEADING_BYTES) {
    return text.replace(/\s+$/, "");
  }
  let end = 0;
  let bytes = 0;
  for (const character of text) {
    const width = Buffer.byteLength(character, "utf8");
    if (bytes + width > HEADING_BYTES) {
      break;
    }
    bytes += width;
    end += character.length;
  }
  return text.slice(0, end).replace(/\s+$/, "");
}
var HEADING_BYTES = 80;
function compactOps(ops) {
  const aLines = [];
  const bLines = [];
  const aChanged = [];
  const bChanged = [];
  for (const op of ops) {
    if (op.t !== "+") {
      aLines.push(op.s);
      aChanged.push(op.t === "-");
    }
    if (op.t !== "-") {
      bLines.push(op.s);
      bChanged.push(op.t === "+");
    }
  }
  slideAllRuns(aLines, aChanged, bLines, bChanged);
  const out = [];
  let i = 0;
  let j = 0;
  while (i < aLines.length || j < bLines.length) {
    if (i < aLines.length && aChanged[i]) {
      out.push({ t: "-", s: aLines[i] });
      i += 1;
      continue;
    }
    if (j < bLines.length && bChanged[j]) {
      out.push({ t: "+", s: bLines[j] });
      j += 1;
      continue;
    }
    out.push({ t: "=", s: aLines[i] });
    i += 1;
    j += 1;
  }
  return out;
}
function pairUnchanged(aChanged, bChanged) {
  const aToB = new Array(aChanged.length).fill(-1);
  const bToA = new Array(bChanged.length).fill(-1);
  let i = 0;
  let j = 0;
  while (i < aChanged.length && j < bChanged.length) {
    if (aChanged[i]) {
      i += 1;
    } else if (bChanged[j]) {
      j += 1;
    } else {
      aToB[i] = j;
      bToA[j] = i;
      i += 1;
      j += 1;
    }
  }
  return { aToB, bToA };
}
function slideOnce(lines, changed, otherChanged, toOther) {
  for (let start = 0; start < changed.length; start += 1) {
    if (!changed[start] || start > 0 && changed[start - 1] || start === 0) {
      continue;
    }
    let end = start;
    while (end < changed.length && changed[end]) {
      end += 1;
    }
    if (lines[start - 1] !== lines[end - 1]) {
      continue;
    }
    const sameSide = start >= 2 && changed[start - 2];
    const partner = toOther[start - 1];
    const otherSide = partner > 0 && otherChanged[partner - 1];
    if (!sameSide && !otherSide) {
      continue;
    }
    changed[start - 1] = true;
    changed[end - 1] = false;
    return true;
  }
  return false;
}
function slideAllRuns(aLines, aChanged, bLines, bChanged) {
  for (; ; ) {
    const { aToB, bToA } = pairUnchanged(aChanged, bChanged);
    if (slideOnce(aLines, aChanged, bChanged, aToB)) {
      continue;
    }
    if (slideOnce(bLines, bChanged, aChanged, bToA)) {
      continue;
    }
    return;
  }
}
function isBinary(buf) {
  const n = Math.min(buf.length, 8e3);
  for (let i = 0; i < n; i += 1) {
    if (buf[i] === 0) {
      return true;
    }
  }
  return false;
}
function formatHunks(aLines, bLines) {
  const ops = compactOps(myers(aLines, bLines));
  const ctx = 3;
  const changeIdx = [];
  ops.forEach((op, i) => {
    if (op.t !== "=") {
      changeIdx.push(i);
    }
    void op;
  });
  if (changeIdx.length === 0) {
    return "";
  }
  const groups = [];
  let gStart = changeIdx[0];
  let gEnd = changeIdx[0];
  for (let i = 1; i < changeIdx.length; i += 1) {
    if (changeIdx[i] - gEnd - 1 <= 2 * ctx) {
      gEnd = changeIdx[i];
    } else {
      groups.push([gStart, gEnd]);
      gStart = changeIdx[i];
      gEnd = changeIdx[i];
    }
  }
  groups.push([gStart, gEnd]);
  let out = "";
  for (const [cs, ce] of groups) {
    const lo = Math.max(0, cs - ctx);
    const hi = Math.min(ops.length - 1, ce + ctx);
    let aStart = 0;
    let bStart = 0;
    for (let i = 0; i < lo; i += 1) {
      if (ops[i].t !== "+") {
        aStart += 1;
      }
      if (ops[i].t !== "-") {
        bStart += 1;
      }
    }
    let aCount = 0;
    let bCount = 0;
    for (let i = lo; i <= hi; i += 1) {
      if (ops[i].t !== "+") {
        aCount += 1;
      }
      if (ops[i].t !== "-") {
        bCount += 1;
      }
    }
    const aHdr = aCount === 1 ? `${aStart + 1}` : `${aCount === 0 ? aStart : aStart + 1},${aCount}`;
    const bHdr = bCount === 1 ? `${bStart + 1}` : `${bCount === 0 ? bStart : bStart + 1},${bCount}`;
    let heading = "";
    for (let j = aStart - 1; j >= 0; j -= 1) {
      const content = aLines[j].endsWith("\n") ? aLines[j].slice(0, -1) : aLines[j];
      if (FUNC.test(content)) {
        heading = capHeading(content);
        break;
      }
    }
    out += `@@ -${aHdr} +${bHdr} @@${heading ? ` ${heading}` : ""}
`;
    for (let i = lo; i <= hi; i += 1) {
      const op = ops[i];
      const prefix = op.t === "=" ? " " : op.t;
      if (op.s.endsWith("\n")) {
        out += `${prefix}${op.s}`;
      } else {
        out += `${prefix}${op.s}
\\ No newline at end of file
`;
      }
    }
  }
  return out;
}
function diffHunks(leftBuf, rightBuf) {
  if (isBinary(leftBuf) || isBinary(rightBuf)) {
    return "";
  }
  return formatHunks(splitLines(leftBuf), splitLines(rightBuf));
}

// src/diff/dpkTransform.ts
function transformDiffBundleToDpk(bundlePath) {
  const resolvedPath = path.isAbsolute(bundlePath) ? bundlePath : path.resolve(process.cwd(), bundlePath);
  if (!fs.existsSync(resolvedPath)) {
    throw new SodaError({ sdMessage: `soda: cannot open ${bundlePath}: file not found` });
  }
  const parsed = JSON.parse(fs.readFileSync(resolvedPath, "utf8"));
  const rawRecords = extractBundleRecords(parsed);
  const records = [];
  const entries = [];
  let bundleStore;
  for (const rawRecord of rawRecords) {
    const fields = toFieldMap(rawRecord);
    if (fields.kind === "meta") {
      bundleStore = readBundleStore(fields.bundleStore) ?? bundleStore;
    }
  }
  let seq = 0;
  for (const rawRecord of rawRecords) {
    const fields = toFieldMap(rawRecord);
    const kind = isRuntimeString(fields.kind) ? fields.kind : void 0;
    if (kind === "meta") {
      continue;
    }
    if (kind !== void 0 && kind !== "file") {
      throw new SodaError({ sdMessage: `soda: diff bundle row has unsupported kind "${kind}".` });
    }
    const action = normalizeAction(fields.action);
    if (!action) {
      throw new SodaError({ sdMessage: "soda: diff bundle row is not a file record." });
    }
    const resolvedFields = resolveContentReferences(fields, bundleStore);
    const type = normalizeType(resolvedFields.format ?? resolvedFields.type);
    const ocd = normalizeOcd(resolvedFields.ocd, action, type);
    const depotSpec = normalizeDepotSpec(resolvedFields.depotSpec ?? resolvedFields.path);
    const baseRev = normalizeBaseRev(resolvedFields.baseRev, action);
    const mappedSpec = normalizeDepotSpec(resolvedFields.mappedSpec ?? depotSpec);
    const orig = readFacetData(resolvedFields, "orig");
    const changed = readFacetData(resolvedFields, "changed");
    const hasOrig = ocd.charAt(0) === "o" ? orig !== null : true;
    const hasChanged = ocd.charAt(1) === "c" ? changed !== null : true;
    if (!hasOrig || !hasChanged) {
      const missing = [];
      if (!hasOrig) {
        missing.push("orig");
      }
      if (!hasChanged) {
        missing.push("changed");
      }
      const rowPath = isRuntimeString(resolvedFields.path) ? resolvedFields.path : depotSpec || "unknown";
      throw new SodaError({ sdMessage: `soda: diff bundle file ${rowPath} is missing resolvable ${missing.join(" and ")} content.` });
    }
    const record = {
      seqno: seq,
      action,
      type,
      ocd,
      depotSpec,
      baseRev,
      mappedSpec
    };
    records.push(record);
    const stem = facetStem(seq, depotSpec, baseRev);
    const names = facetNames(stem);
    if (ocd.charAt(0) === "o") {
      entries.push({ name: names.orig, data: orig });
    }
    if (ocd.charAt(1) === "c") {
      entries.push({ name: names.changed, data: changed });
    }
    seq++;
  }
  return {
    records,
    entries,
    description: describeBundle(parsed)
  };
}
async function buildDpkDiffResultSet(baseDir, dpkPath, bundle) {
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
        { tag: "archive", value: resolvedPath }
      ],
      `dpk ${path.basename(resolvedPath)}`
    );
  }
  for (const record of manifest.records) {
    const repoRel = depotToRepoRel(record.depotSpec);
    const reconstructable = isCanonicalRecord(record) && (record.type === "text" || record.type === "binary");
    if (!reconstructable) {
      const opaqueData = JSON.stringify({
        seqno: record.seqno,
        action: record.action,
        type: record.type,
        ocd: record.ocd,
        depotSpec: record.depotSpec,
        baseRev: record.baseRev,
        mappedSpec: record.mappedSpec,
        facetStem: facetStem(record.seqno, record.depotSpec, record.baseRev)
      });
      const fields2 = [
        ...bundle ? [{ tag: "kind", value: "opaque" }] : [],
        { tag: "path", value: repoRel },
        { tag: "opaqueType", value: "record" },
        { tag: "opaqueData", value: opaqueData }
      ];
      rs.addRecord(fields2, `opaque ${repoRel}`);
      continue;
    }
    const names = facetNames(facetStem(record.seqno, record.depotSpec, record.baseRev));
    const origEntry = archive.get(names.orig);
    const changedEntry = archive.get(names.changed);
    const hasOrig = record.ocd ? record.ocd.charAt(0) === "o" : origEntry !== void 0;
    const hasChanged = record.ocd ? record.ocd.charAt(1) === "c" : changedEntry !== void 0;
    const origBuf = hasOrig ? origEntry ?? Buffer.alloc(0) : Buffer.alloc(0);
    const changedBuf = hasChanged ? changedEntry ?? Buffer.alloc(0) : Buffer.alloc(0);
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
      ...bundle ? [{ tag: "kind", value: "file" }] : [],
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
      ...record.ocd ? [{ tag: "ocd", value: record.ocd }] : [],
      { tag: "depotSpec", value: record.depotSpec },
      { tag: "baseRev", value: record.baseRev },
      { tag: "mappedSpec", value: record.mappedSpec },
      { tag: "passthrough", value: describeFacetPresence(archive, record) }
    ];
    rs.addRecord(fields, `${record.action} ${repoRel}`);
  }
  return rs;
}
function isCanonicalRecord(record) {
  return record.action === "edit" || record.action === "add" || record.action === "delete";
}
function extractBundleRecords(bundle) {
  if (Array.isArray(bundle)) {
    return bundle;
  }
  if (bundle && isObjectOrNull(bundle)) {
    const container = (
      /* SAFETY: asserted as JsonObject. */
      bundle
    );
    for (const key of ["data", "records", "items", "results", "resultSet", "entries"]) {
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
function toFieldMap(record) {
  if (!record || !isObjectOrNull(record)) {
    return {};
  }
  if (Array.isArray(record)) {
    return record.reduce((acc, entry) => {
      if (entry && isObjectOrNull(entry)) {
        const field = (
          /* SAFETY: asserted as JsonObject. */
          entry
        );
        const tag = isRuntimeString(field.tag) ? field.tag : void 0;
        if (tag !== void 0) {
          acc[tag] = field.value;
        }
      }
      return acc;
    }, {});
  }
  return (
    /* SAFETY: asserted as JsonObject. */
    record
  );
}
function normalizeAction(action) {
  if (action === "add" || action === "edit" || action === "delete") {
    return (
      /* SAFETY: asserted as PackRecord["action"]. */
      action
    );
  }
  return null;
}
function normalizeType(type) {
  return type === "binary" ? "binary" : "text";
}
function normalizeOcd(ocd, action, type) {
  if (isRuntimeString(ocd) && ocd.length === 3) {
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
function normalizeDepotSpec(spec) {
  if (isRuntimeString(spec) && spec.length > 0) {
    if (spec.startsWith("//depot/")) {
      return spec;
    }
    return `//depot/${spec.replace(/^\/+/, "")}`;
  }
  return "";
}
function normalizeBaseRev(baseRev, action) {
  if (isRuntimeNumber(baseRev)) {
    return baseRev;
  }
  return action === "add" ? 0 : 1;
}
function describeBundle(bundle) {
  if (bundle && isObjectOrNull(bundle)) {
    const container = (
      /* SAFETY: asserted as JsonObject. */
      bundle
    );
    const description = container.description;
    if (isRuntimeString(description) && description.length > 0) {
      return description;
    }
    const meta = container.meta;
    if (meta && isObjectOrNull(meta)) {
      const metaDescription = (
        /* SAFETY: asserted as JsonObject. */
        meta.description
      );
      if (isRuntimeString(metaDescription) && metaDescription.length > 0) {
        return metaDescription;
      }
    }
  }
  return void 0;
}
function readFacetData(fields, facet) {
  const candidates = [
    facet,
    `${facet}Data`,
    `${facet}Blob`,
    `${facet}Bytes`,
    `${facet}Content`,
    `${facet}Text`,
    `${facet}Value`,
    `${facet}Base64`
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
    const nested = (
      /* SAFETY: asserted as JsonObject. */
      payload[facet]
    );
    const data = decodeFacetValue(nested);
    if (data !== null) {
      return data;
    }
  }
  const facets = fields.facets;
  if (facets && isObjectOrNull(facets)) {
    const nested = (
      /* SAFETY: asserted as JsonObject. */
      facets[facet]
    );
    const data = decodeFacetValue(nested);
    if (data !== null) {
      return data;
    }
  }
  return null;
}
function decodeFacetValue(value) {
  if (value === void 0 || value === null) {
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
    const container = (
      /* SAFETY: asserted as JsonObject. */
      value
    );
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
      return Buffer.from(container.content, container.encoding === "base64" ? "base64" : "utf8");
    }
  }
  return null;
}
function readBundleStore(value) {
  if (!value || Array.isArray(value) || !isObjectOrNull(value)) {
    return void 0;
  }
  const rawEntries = (
    /* SAFETY: asserted as JsonObject. */
    value.entries
  );
  if (!rawEntries || Array.isArray(rawEntries) || !isObjectOrNull(rawEntries)) {
    return void 0;
  }
  const entries = {};
  for (const [key, rawEntry] of Object.entries(rawEntries)) {
    if (!rawEntry || Array.isArray(rawEntry) || !isObjectOrNull(rawEntry)) {
      continue;
    }
    const entry = (
      /* SAFETY: asserted as JsonObject. */
      rawEntry
    );
    if (entry.kind !== "inline" && entry.kind !== "opaque" || entry.encoding !== "utf8" && entry.encoding !== "base64" || !isRuntimeString(entry.content) || !isRuntimeString(entry.path) || !isRuntimeString(entry.sha256) || !isRuntimeNumber(entry.size)) {
      continue;
    }
    entries[key] = {
      kind: entry.kind,
      content: entry.content,
      path: entry.path,
      encoding: entry.encoding,
      sha256: entry.sha256,
      size: entry.size
    };
  }
  return { entries };
}
function describeFacetPresence(archive, record) {
  const stem = facetStem(record.seqno, record.depotSpec, record.baseRev);
  const names = facetNames(stem);
  const present = Object.entries(names).filter(([, name]) => archive.has(name)).map(([label, name]) => `${label}:${name}`);
  return present.join(",");
}
function findManifestEntry(archive, archivePath) {
  for (const [, buffer] of archive.entries()) {
    try {
      decodeManifest(buffer.toString("utf8"));
      return { buffer };
    } catch {
    }
  }
  throw new SodaError({ sdMessage: `soda: cannot find a DPK manifest in ${archivePath}.` });
}

// src/diff/historyTarget.ts
async function enumerateCommittedHistoryManifestItems(repoRoot, baseTree, tipTree, perf) {
  const items = await readNameStatusItems(repoRoot, baseTree, tipTree, perf);
  return items.map((item) => ({
    repoRel: item.repoRel,
    status: item.status,
    action: actionForStatus(item.status),
    type: "text"
  }));
}
async function readBatchedBlobContents(repoRoot, treeish, paths) {
  return readBlobsAtBatch(treeish, paths, repoRoot);
}
async function enumerateCommittedHistoryItems(repoRoot, baseTree, tipTree, perf) {
  const items = await readNameStatusItems(repoRoot, baseTree, tipTree, perf);
  const oldPaths = [];
  const newPaths = [];
  for (const item of items) {
    if (item.status !== "A") {
      oldPaths.push(item.repoRel);
    }
    if (item.status !== "D") {
      newPaths.push(item.repoRel);
    }
  }
  const oldBlobsByPath = await runPerfSpanAsync(
    perf,
    "vdiff:history:read-old-blobs",
    async () => readBatchedBlobContents(repoRoot, baseTree, oldPaths)
  );
  const newBlobsByPath = await runPerfSpanAsync(
    perf,
    "vdiff:history:read-new-blobs",
    async () => readBatchedBlobContents(repoRoot, tipTree, newPaths)
  );
  return runPerfSpanAsync(perf, "vdiff:history:build-items", async () => {
    const out = [];
    for (const item of items) {
      let ocd;
      let baseRev;
      const action = actionForStatus(item.status);
      switch (item.status) {
        case "A":
          ocd = "_c_";
          baseRev = 0;
          break;
        case "M":
          ocd = "oc_";
          baseRev = 1;
          break;
        case "D":
          baseRev = 1;
          ocd = "o__";
          break;
        default:
          throw new SodaError({ sdMessage: `${item.repoRel} - unsupported diff status "${item.status}".` });
      }
      const newBlob = action === "delete" ? null : newBlobsByPath.get(item.repoRel) ?? null;
      const oldBlob = action === "add" ? null : oldBlobsByPath.get(item.repoRel) ?? null;
      const probe = newBlob ?? oldBlob ?? Buffer.alloc(0);
      const type = isBinaryBuf(probe) ? "binary" : "text";
      if (action === "delete" && type === "binary") {
        ocd = "___";
      }
      out.push({
        repoRel: item.repoRel,
        status: item.status,
        action,
        type,
        ocd,
        baseRev,
        oldBlob,
        newBlob
      });
    }
    return out;
  });
}
async function readNameStatusItems(repoRoot, baseTree, tipTree, perf) {
  return runPerfSpanAsync(perf, "vdiff:history:name-status", async () => {
    const diff = pal.diff.nameStatusZBetween(baseTree, tipTree, repoRoot);
    if (diff.status !== 0) {
      throw new SodaError({ sdMessage: `soda: diff ${baseTree} ${tipTree} failed: ${diff.stderr.trim()}` });
    }
    const items = parseDiffNameStatusZ(diff.stdout);
    items.sort((a, b) => a.repoRel.localeCompare(b.repoRel));
    return items;
  });
}
function actionForStatus(status) {
  switch (status) {
    case "A":
      return "add";
    case "M":
      return "edit";
    case "D":
      return "delete";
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
function parseDiffNameStatusZ(stdout) {
  const out = [];
  const tokens = stdout.split("\0");
  for (let i = 0; i + 1 < tokens.length; i += 2) {
    const status = tokens[i];
    const repoRel = tokens[i + 1];
    if (status === "A" || status === "M" || status === "D") {
      out.push({ status, repoRel });
    }
  }
  return out;
}
function isBinaryBuf(buf) {
  const probe = buf.subarray(0, Math.min(buf.length, 8192));
  return probe.indexOf(0) >= 0;
}

export {
  createBundleStore,
  buildContentReference,
  toTextContent,
  toFullText,
  resolveContentReferences,
  transformDiffBundleToDpk,
  buildDpkDiffResultSet,
  enumerateCommittedHistoryManifestItems,
  enumerateCommittedHistoryItems
};
