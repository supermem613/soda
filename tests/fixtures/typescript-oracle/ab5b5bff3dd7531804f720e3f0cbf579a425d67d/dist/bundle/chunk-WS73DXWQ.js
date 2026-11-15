import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  SodaError
} from "./chunk-4KH43DDD.js";

// src/pack/manifest.ts
var MIN_READ_VERSION = 1;
var MAX_READ_VERSION = 6;
var SODA_WRITE_VERSION = 6;
var SUPPORTED_ACTIONS = /* @__PURE__ */ new Set(["edit", "add", "delete", "branch", "integrate"]);
var OCD_ABSENT = /* @__PURE__ */ new Set(["_", "-", "~"]);
var OCD_PRESENT_AT = { 0: "o", 1: "c", 2: "d" };
function lookupPresentAt(map, index) {
  return map[index];
}
function ocdPresentAt(index) {
  return lookupPresentAt(OCD_PRESENT_AT, index);
}
function encodeManifest(meta, records) {
  if (meta.versionRead !== SODA_WRITE_VERSION) {
    throw new SodaError({
      sdMessage: `soda: pack writer emits version ${SODA_WRITE_VERSION} only (got ${meta.versionRead}).`
    });
  }
  const out = [];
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
function encodeRecordV6(r) {
  validateOcdString(r.ocd, "encodeManifest");
  return [
    padSeqno(r.seqno),
    r.action,
    r.type,
    r.ocd,
    r.depotSpec,
    String(r.baseRev),
    r.mappedSpec
  ].join(":");
}
function decodeManifest(text) {
  const lines = text.split("\n").map(stripCr);
  let version = 0;
  let port = "";
  let user = "";
  let client = "";
  let datime = 0;
  const provenance = {};
  const descParts = [];
  let descSeen = false;
  const records = [];
  const integrations = [];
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
          case "Port":
            port = value;
            break;
          case "User":
            user = value;
            break;
          case "Client":
            client = value;
            break;
          case "Datime":
            datime = parseStrictInt(value, "Datime");
            break;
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
              sdMessage: `soda: unknown manifest header field "${key}".`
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
      sdMessage: `soda: unsupported pack version ${version} (readable range ${MIN_READ_VERSION}..${MAX_READ_VERSION}).`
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
    integrations
  };
}
function decodeRecord(key, value, version) {
  const seqno = parseStrictInt(key, "record seqno");
  const parts = splitWithTrailingPaths(value);
  let action;
  let type;
  let ocd;
  let depotSpec;
  let baseRev;
  let mappedSpec;
  if (version >= 6) {
    if (parts.length !== 6) {
      throw new SodaError({
        sdMessage: `soda: version-${version} record ${seqno} expects 6 colon-fields, got ${parts.length}.`
      });
    }
    [action, type, ocd, depotSpec, baseRev, mappedSpec] = parts;
    validateOcdString(ocd, `record ${seqno}`);
  } else {
    if (parts.length === 4) {
      [action, type, depotSpec, baseRev] = parts;
      mappedSpec = depotSpec;
    } else if (parts.length === 5) {
      [action, type, depotSpec, baseRev, mappedSpec] = parts;
    } else {
      throw new SodaError({
        sdMessage: `soda: v${version} record ${seqno} expects 4 or 5 colon-fields, got ${parts.length}.`
      });
    }
    ocd = "";
  }
  if (!isPackAction(action)) {
    throw new SodaError({ sdMessage: `soda: record ${seqno} has unknown action "${action}".` });
  }
  if (type.length === 0) {
    throw new SodaError({ sdMessage: `soda: record ${seqno} has empty type field.` });
  }
  if (!depotSpec.startsWith("//")) {
    throw new SodaError({
      sdMessage: `soda: record ${seqno} depot spec "${depotSpec}" is not a depot path.`
    });
  }
  return {
    seqno,
    action,
    type,
    ocd,
    depotSpec,
    baseRev: parseStrictInt(baseRev, `record ${seqno} base rev`),
    mappedSpec
  };
}
function decodeIntegration(key, value) {
  const m = /^(\d+)\+(\d+)$/.exec(key);
  if (!m) {
    throw new SodaError({ sdMessage: `soda: malformed integration record key "${key}".` });
  }
  const parts = splitWithTrailingPaths(value);
  if (parts.length === 4) {
    return {
      parentSeqno: parseStrictInt(m[1], "integration parent"),
      intNo: parseStrictInt(m[2], "integration index"),
      how: parts[0],
      donorSpec: parts[1],
      startRev: parseStrictInt(parts[2], "integration startRev"),
      endRev: parseStrictInt(parts[3], "integration endRev")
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
      endRev: parseStrictInt(parts[4], "integration endRev")
    };
  }
  throw new SodaError({
    sdMessage: `soda: integration record ${key} expects 4 or 5 colon-fields, got ${parts.length}.`
  });
}
function splitWithTrailingPaths(value) {
  return value.split(":");
}
function padSeqno(seqno) {
  if (!Number.isInteger(seqno) || seqno < 0) {
    throw new SodaError({ sdMessage: `soda: invalid record seqno ${seqno}.` });
  }
  const s = String(seqno);
  return s.length < 2 ? s.padStart(2, "0") : s;
}
function validateOcdString(ocd, where) {
  if (ocd.length !== 3) {
    throw new SodaError({ sdMessage: `soda: ${where} OCD must be 3 chars (got "${ocd}").` });
  }
  for (let i = 0; i < 3; i++) {
    const c = ocd.charAt(i);
    const expectedPresent = ocdPresentAt(i);
    if (c !== expectedPresent && !OCD_ABSENT.has(c)) {
      throw new SodaError({
        sdMessage: `soda: ${where} OCD char "${c}" at pos ${i} is not "${expectedPresent}" or absent marker.`
      });
    }
  }
}
function ocdPresent(ocd) {
  validateOcdString(ocd, "ocdPresent");
  return {
    orig: ocd.charAt(0) === "o",
    changed: ocd.charAt(1) === "c",
    diff: ocd.charAt(2) === "d"
  };
}
function parseStrictInt(s, where) {
  if (!/^\d+$/.test(s)) {
    throw new SodaError({ sdMessage: `soda: invalid integer "${s}" for ${where}.` });
  }
  const n = parseInt(s, 10);
  if (!Number.isFinite(n) || n < 0) {
    throw new SodaError({ sdMessage: `soda: out-of-range integer "${s}" for ${where}.` });
  }
  return n;
}
function isPackAction(s) {
  return SUPPORTED_ACTIONS.has(
    /* SAFETY: asserted as PackAction. */
    s
  );
}
function stripCr(s) {
  return s.endsWith("\r") ? s.substring(0, s.length - 1) : s;
}
function truncate(s) {
  return s.length <= 60 ? s : s.substring(0, 57) + "...";
}
function facetStem(seqno, depotSpec, baseRev) {
  const leaf = depotSpec.substring(depotSpec.lastIndexOf("/") + 1);
  if (leaf.length === 0) {
    throw new SodaError({ sdMessage: `soda: depot spec "${depotSpec}" has empty leaf.` });
  }
  return `${padSeqno(seqno)}_${leaf}_v${baseRev}`;
}
function facetNames(stem) {
  return {
    orig: stem,
    changed: `${stem}_changed`,
    diff: `${stem}_diff`
  };
}

export {
  SODA_WRITE_VERSION,
  encodeManifest,
  decodeManifest,
  ocdPresent,
  facetStem,
  facetNames
};
