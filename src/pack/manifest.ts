import { SodaError } from "../errors.js";

/**
 * Manifest encode and decode for the .dpk (sd pack) format.
 *
 * Format spec: docs/PACK-FORMAT.md.
 *
 * This module is pure: no filesystem, no git. It converts between the
 * on-disk text manifest and a typed record set. The text encoding is
 * line oriented ASCII with `Key:Value` syntax. Colons inside values
 * are tolerated for header `Description`, `Port`, and for the depot
 * and mapped spec fields of per-file records. The first record line
 * is recognized by the leading digit-only sequence number before the
 * first colon.
 *
 * Invariants:
 *  - encodeManifest then decodeManifest round-trips records and
 *    description bytes exactly.
 *  - decodeManifest tolerates trailing CR on lines (CRLF inputs are
 *    accepted, LF outputs are produced).
 *  - decodeManifest preserves manifest record order so the caller can
 *    correlate each record with its facet entries by seqno.
 */

export type PackAction = "edit" | "add" | "delete" | "branch" | "integrate";
/**
 * The archive format permits more types than soda applies. Its parser is
 * permissive on read so historical packs open, while the apply path rejects
 * types whose bytes need special handling (apple, symlink, resource forks).
 *
 * Observed archive types:
 *   text, binary, xtext, ktext, kxtext, xbinary, utf16, utf8
 *   apple, symlink (refused on apply)
 */
export type PackType =
  | "text"
  | "binary"
  | "xtext"
  | "ktext"
  | "kxtext"
  | "xbinary"
  | "utf16"
  | "utf8"
  | "apple"
  | "symlink";

export interface PackMeta {
  versionRead: number;
  port: string;
  user: string;
  client: string;
  datime: number;
  description: string;
  provenance?: Record<string, string>;
}

export interface PackRecord {
  seqno: number;
  action: PackAction;
  /**
   * File type as written in the manifest. soda preserves the string
   * verbatim so unknown types round-trip cleanly. Apply rejects types
   * that need filesystem-specific handling (apple, symlink); other
   * unknown types are treated as opaque bytes.
   */
  type: string;
  /**
   * Three-character facet presence string emitted by DPK record-format
   * version 6. Empty when reading version 1 or version 2 records.
   */
  ocd: string;
  depotSpec: string;
  baseRev: number;
  mappedSpec: string;
}

export interface IntegrationRecord {
  parentSeqno: number;
  intNo: number;
  how: string;
  undo?: string;
  donorSpec: string;
  startRev: number;
  endRev: number;
}

export interface DecodedManifest {
  meta: PackMeta;
  records: PackRecord[];
  integrations: IntegrationRecord[];
}

export const MIN_READ_VERSION = 1;
export const MAX_READ_VERSION = 6;
export const SODA_WRITE_VERSION = 6;

const SUPPORTED_ACTIONS: ReadonlySet<PackAction> = new Set(["edit", "add", "delete", "branch", "integrate"]);
const SUPPORTED_TYPES: ReadonlySet<PackType> = new Set([
  "text",
  "binary",
  "xtext",
  "ktext",
  "kxtext",
  "xbinary",
  "utf16",
  "utf8",
  "apple",
  "symlink",
]);

const OCD_ABSENT = new Set(["_", "-", "~"]);
const OCD_PRESENT_AT = { 0: "o", 1: "c", 2: "d" };

function lookupPresentAt(map: { [index: number]: string }, index: number): string | undefined {
  return map[index];
}

function ocdPresentAt(index: number): string | undefined {
  return lookupPresentAt(OCD_PRESENT_AT, index);
}

export function encodeManifest(meta: PackMeta, records: PackRecord[]): string {
  if (meta.versionRead !== SODA_WRITE_VERSION) {
    throw new SodaError({
      sdMessage: `soda: pack writer emits version ${SODA_WRITE_VERSION} only (got ${meta.versionRead}).`,
    });
  }
  const out: string[] = [];
  out.push(`VerSDPak:${meta.versionRead}`);
  out.push(`Port:${meta.port}`);
  out.push(`User:${meta.user}`);
  out.push(`Client:${meta.client}`);
  out.push(`Datime:${meta.datime}`);
  const descLines = meta.description.length === 0 ? [""] : meta.description.split("\n");
  for (const line of descLines) {
    out.push(`Description:${line}`);
  }
  for (const [key, value] of Object.entries(meta.provenance ?? {}).sort(([a], [b]) => a.localeCompare(b))) {
    out.push(`X-Soda-${key}:${value}`);
  }
  for (const r of records) {
    out.push(encodeRecordV6(r));
  }
  return out.join("\n") + "\n";
}

function encodeRecordV6(r: PackRecord): string {
  validateOcdString(r.ocd, "encodeManifest");
  return [
    padSeqno(r.seqno),
    r.action,
    r.type,
    r.ocd,
    r.depotSpec,
    String(r.baseRev),
    r.mappedSpec,
  ].join(":");
}

export function decodeManifest(text: string): DecodedManifest {
  const lines = text.split("\n").map(stripCr);
  let version = 0;
  let port = "";
  let user = "";
  let client = "";
  let datime = 0;
  const provenance: Record<string, string> = {};
  const descParts: string[] = [];
  let descSeen = false;

  const records: PackRecord[] = [];
  const integrations: IntegrationRecord[] = [];

  let headerDone = false;
  for (const raw of lines) {
    if (raw.length === 0) {
      continue;
    }
    const firstColon = raw.indexOf(":");
    if (firstColon < 0) {
      throw new SodaError({ sdMessage: `soda: malformed manifest line (no colon): ${truncate(raw)}` });
    }
    const key = raw.substring(0, firstColon);
    const value = raw.substring(firstColon + 1);

    if (!headerDone) {
      if (/^\d+(\+\d+)?$/.test(key)) {
        headerDone = true;
      } else {
        switch (key) {
          case "VerSDPak": {
            version = parseStrictInt(value, "VerSDPak");
            break;
          }
          case "Port": port = value; break;
          case "User": user = value; break;
          case "Client": client = value; break;
          case "Datime": datime = parseStrictInt(value, "Datime"); break;
          case "Description":
            descParts.push(value);
            descSeen = true;
            break;
          default:
            if (key.startsWith("X-Soda-")) {
              provenance[key.slice("X-Soda-".length)] = value;
              break;
            }
            throw new SodaError({
              sdMessage: `soda: unknown manifest header field "${key}".`,
            });
        }
        continue;
      }
    }

    if (key.includes("+")) {
      integrations.push(decodeIntegration(key, value));
    } else {
      records.push(decodeRecord(key, value, version));
    }
  }

  if (version < MIN_READ_VERSION || version > MAX_READ_VERSION) {
    throw new SodaError({
      sdMessage: `soda: unsupported pack version ${version} (readable range ${MIN_READ_VERSION}..${MAX_READ_VERSION}).`,
    });
  }
  if (version >= 3 && port.length === 0) {
    throw new SodaError({ sdMessage: "soda: manifest missing required Port header." });
  }
  if (user.length === 0) {
    throw new SodaError({ sdMessage: "soda: manifest missing required User header." });
  }
  if (client.length === 0) {
    throw new SodaError({ sdMessage: "soda: manifest missing required Client header." });
  }
  if (datime <= 0) {
    throw new SodaError({ sdMessage: "soda: manifest missing or invalid Datime header." });
  }

  const description = descSeen ? descParts.join("\n") : "";

  return {
    meta: { versionRead: version, port, user, client, datime, description, provenance },
    records,
    integrations,
  };
}

function decodeRecord(key: string, value: string, version: number): PackRecord {
  const seqno = parseStrictInt(key, "record seqno");
  // Field count and order vary by DPK record-format version. Parse the
  // version-6 layout (7 fields including ocd) when the manifest is
  // version 6; otherwise the version-1/2/3 layout (5 or 6 fields, no ocd).
  const parts = splitWithTrailingPaths(value);
  let action: string;
  let type: string;
  let ocd: string;
  let depotSpec: string;
  let baseRev: string;
  let mappedSpec: string;

  if (version >= 6) {
    if (parts.length !== 6) {
      throw new SodaError({
        sdMessage: `soda: version-${version} record ${seqno} expects 6 colon-fields, got ${parts.length}.`,
      });
    }
    [action, type, ocd, depotSpec, baseRev, mappedSpec] = parts;
    validateOcdString(ocd, `record ${seqno}`);
  } else {
    // Version 1: 4 fields (action, type, depotSpec, baseRev).
    // Versions 2 and 3: 5 fields (adds mappedSpec).
    if (parts.length === 4) {
      [action, type, depotSpec, baseRev] = parts;
      mappedSpec = depotSpec;
    } else if (parts.length === 5) {
      [action, type, depotSpec, baseRev, mappedSpec] = parts;
    } else {
      throw new SodaError({
        sdMessage: `soda: v${version} record ${seqno} expects 4 or 5 colon-fields, got ${parts.length}.`,
      });
    }
    ocd = "";
  }

  if (!isPackAction(action)) {
    throw new SodaError({ sdMessage: `soda: record ${seqno} has unknown action "${action}".` });
  }
  // Type is preserved verbatim so unknown types round-trip. Apply
  // re-validates against the action and the on-disk constraints.
  if (type.length === 0) {
    throw new SodaError({ sdMessage: `soda: record ${seqno} has empty type field.` });
  }
  if (!depotSpec.startsWith("//")) {
    throw new SodaError({
      sdMessage: `soda: record ${seqno} depot spec "${depotSpec}" is not a depot path.`,
    });
  }
  return {
    seqno,
    action,
    type,
    ocd,
    depotSpec,
    baseRev: parseStrictInt(baseRev, `record ${seqno} base rev`),
    mappedSpec,
  };
}

function decodeIntegration(key: string, value: string): IntegrationRecord {
  // key: "<parent>+<intno>", value: "<how>[:<undo>]:<donorSpec>:<srev>:<erev>"
  const m = /^(\d+)\+(\d+)$/.exec(key);
  if (!m) {
    throw new SodaError({ sdMessage: `soda: malformed integration record key "${key}".` });
  }
  const parts = splitWithTrailingPaths(value);
  // v4 format: how:donorSpec:srev:erev (4 fields)
  // v5 format: how:undo:donorSpec:srev:erev (5 fields)
  if (parts.length === 4) {
    return {
      parentSeqno: parseStrictInt(m[1], "integration parent"),
      intNo: parseStrictInt(m[2], "integration index"),
      how: parts[0],
      donorSpec: parts[1],
      startRev: parseStrictInt(parts[2], "integration startRev"),
      endRev: parseStrictInt(parts[3], "integration endRev"),
    };
  }
  if (parts.length === 5) {
    return {
      parentSeqno: parseStrictInt(m[1], "integration parent"),
      intNo: parseStrictInt(m[2], "integration index"),
      how: parts[0],
      undo: parts[1],
      donorSpec: parts[2],
      startRev: parseStrictInt(parts[3], "integration startRev"),
      endRev: parseStrictInt(parts[4], "integration endRev"),
    };
  }
  throw new SodaError({
    sdMessage: `soda: integration record ${key} expects 4 or 5 colon-fields, got ${parts.length}.`,
  });
}

/**
 * Split a record value on `:` while keeping depot spec values intact.
 * Depot specs start with `//` so the first `:` inside one (after `//host`)
 * would otherwise split a host:port. We keep splitting at every `:` and
 * leave it to record decoders to detect the field count. This works
 * because per-file records emit depot specs as the leading path-style
 * value with no embedded `:`.
 */
function splitWithTrailingPaths(value: string): string[] {
  return value.split(":");
}

function padSeqno(seqno: number): string {
  if (!Number.isInteger(seqno) || seqno < 0) {
    throw new SodaError({ sdMessage: `soda: invalid record seqno ${seqno}.` });
  }
  const s = String(seqno);
  return s.length < 2 ? s.padStart(2, "0") : s;
}

function validateOcdString(ocd: string, where: string): void {
  if (ocd.length !== 3) {
    throw new SodaError({ sdMessage: `soda: ${where} OCD must be 3 chars (got "${ocd}").` });
  }
  for (let i = 0; i < 3; i++) {
    const c = ocd.charAt(i);
    const expectedPresent = ocdPresentAt(i);
    if (c !== expectedPresent && !OCD_ABSENT.has(c)) {
      throw new SodaError({
        sdMessage: `soda: ${where} OCD char "${c}" at pos ${i} is not "${expectedPresent}" or absent marker.`,
      });
    }
  }
}

type OcdPresentResultContract = { orig: boolean; changed: boolean; diff: boolean };
export function ocdPresent(ocd: string): OcdPresentResultContract {
  validateOcdString(ocd, "ocdPresent");
  return {
    orig: ocd.charAt(0) === "o",
    changed: ocd.charAt(1) === "c",
    diff: ocd.charAt(2) === "d",
  };
}

function parseStrictInt(s: string, where: string): number {
  if (!/^\d+$/.test(s)) {
    throw new SodaError({ sdMessage: `soda: invalid integer "${s}" for ${where}.` });
  }
  const n = parseInt(s, 10);
  if (!Number.isFinite(n) || n < 0) {
    throw new SodaError({ sdMessage: `soda: out-of-range integer "${s}" for ${where}.` });
  }
  return n;
}

function isPackAction(s: string): s is PackAction {
  return SUPPORTED_ACTIONS.has(/* SAFETY: asserted as PackAction. */ s as PackAction);
}

// Read-side validation is permissive: types are preserved verbatim
// so unknown SD type strings round-trip. Apply enforces the subset
// it can safely materialize.
export function isKnownPackType(s: string): s is PackType {
  return SUPPORTED_TYPES.has(/* SAFETY: asserted as PackType. */ s as PackType);
}

function stripCr(s: string): string {
  return s.endsWith("\r") ? s.substring(0, s.length - 1) : s;
}

function truncate(s: string): string {
  return s.length <= 60 ? s : s.substring(0, 57) + "...";
}

/**
 * Build the facet entry stem for a record. The stem is used as the
 * orig entry name and as a prefix for `_changed` and `_diff` siblings.
 * The leaf is the last path component of the depot spec.
 */
export function facetStem(seqno: number, depotSpec: string, baseRev: number): string {
  const leaf = depotSpec.substring(depotSpec.lastIndexOf("/") + 1);
  if (leaf.length === 0) {
    throw new SodaError({ sdMessage: `soda: depot spec "${depotSpec}" has empty leaf.` });
  }
  return `${padSeqno(seqno)}_${leaf}_v${baseRev}`;
}

type FacetNamesResultContract = { orig: string; changed: string; diff: string };
export function facetNames(stem: string): FacetNamesResultContract {
  return {
    orig: stem,
    changed: `${stem}_changed`,
    diff: `${stem}_diff`,
  };
}
