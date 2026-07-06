import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import {
  decodeManifest,
  encodeManifest,
  facetNames,
  facetStem,
  ocdPresent,
  SODA_WRITE_VERSION,
  type PackMeta,
  type PackRecord,
} from "../../src/pack/manifest.js";
import { SodaError } from "../../src/errors.js";

const META: PackMeta = {
  versionRead: SODA_WRITE_VERSION,
  port: "OFFDEPOT1:4000",
  user: "REDMOND\\marcusm",
  client: "AUDACITY-1",
  datime: 1454090129,
  description: "test pack",
};

function rec(seqno: number, action: PackRecord["action"], type: PackRecord["type"], ocd: string, depot: string, base: number): PackRecord {
  return { seqno, action, type, ocd, depotSpec: depot, baseRev: base, mappedSpec: depot };
}

describe("manifest encode / decode", () => {
  it("round-trips a minimal v6 manifest with one add record", () => {
    const text = encodeManifest(META, [rec(0, "add", "text", "_c_", "//depot/foo.txt", 0)]);
    const dec = decodeManifest(text);
    assert.equal(dec.meta.versionRead, 6);
    assert.equal(dec.meta.port, "OFFDEPOT1:4000");
    assert.equal(dec.meta.user, "REDMOND\\marcusm");
    assert.equal(dec.meta.client, "AUDACITY-1");
    assert.equal(dec.meta.datime, 1454090129);
    assert.equal(dec.meta.description, "test pack");
    assert.equal(dec.records.length, 1);
    assert.deepEqual(dec.records[0], { seqno: 0, action: "add", type: "text", ocd: "_c_", depotSpec: "//depot/foo.txt", baseRev: 0, mappedSpec: "//depot/foo.txt" });
  });

  it("round-trips multi-line description preserving LF separators exactly", () => {
    const meta = { ...META, description: "first line\nsecond line\nthird line" };
    const text = encodeManifest(meta, []);
    const dec = decodeManifest(text);
    assert.equal(dec.meta.description, "first line\nsecond line\nthird line");
  });

  it("round-trips an empty description as empty string", () => {
    const meta = { ...META, description: "" };
    const text = encodeManifest(meta, []);
    const dec = decodeManifest(text);
    assert.equal(dec.meta.description, "");
  });

  it("round-trips all action and ocd combinations soda writes", () => {
    const records: PackRecord[] = [
      rec(0, "edit", "text", "oc_", "//depot/edit-text.txt", 1),
      rec(1, "edit", "binary", "oc_", "//depot/edit-binary.bin", 1),
      rec(2, "add", "text", "_c_", "//depot/add-text.txt", 0),
      rec(3, "add", "binary", "_c_", "//depot/add-binary.bin", 0),
      rec(4, "delete", "text", "o__", "//depot/delete-text.txt", 1),
      rec(5, "delete", "binary", "___", "//depot/delete-binary.bin", 1),
    ];
    const text = encodeManifest(META, records);
    const dec = decodeManifest(text);
    assert.deepEqual(dec.records, records);
  });

  it("decodes a real-corpus minimal manifest verbatim", () => {
    const text = [
      "VerSDPak:6",
      "Port:OFFDEPOT1:4000",
      "User:REDMOND\\marcusm",
      "Client:AUDACITY-1",
      "Datime:1454090129",
      "Description:ds.api.docs - 01/29/16 09:55:29",
      "0:add:text:_c_://depot/devmain/liblet/documentstorage/public/Error.h:0://depot/devmain/liblet/documentstorage/public/Error.h",
      "",
    ].join("\n");
    const dec = decodeManifest(text);
    assert.equal(dec.records.length, 1);
    assert.equal(dec.records[0].depotSpec, "//depot/devmain/liblet/documentstorage/public/Error.h");
    assert.equal(dec.records[0].mappedSpec, "//depot/devmain/liblet/documentstorage/public/Error.h");
    assert.equal(dec.records[0].action, "add");
    assert.equal(dec.records[0].ocd, "_c_");
  });

  it("tolerates trailing CR on every line (CRLF inputs)", () => {
    const text = [
      "VerSDPak:6",
      "Port:OFFDEPOT1:4000",
      "User:u",
      "Client:c",
      "Datime:1",
      "Description:hi",
      "0:add:text:_c_://depot/a:0://depot/a",
    ].join("\r\n") + "\r\n";
    const dec = decodeManifest(text);
    assert.equal(dec.records.length, 1);
    assert.equal(dec.records[0].depotSpec, "//depot/a");
  });

  it("accepts all three OCD absent markers on read (_, -, ~)", () => {
    for (const absent of ["_", "-", "~"]) {
      const ocd = `${absent}c${absent}`;
      const text = encodeManifest(META, [rec(0, "add", "text", ocd, "//depot/x", 0)]);
      const dec = decodeManifest(text);
      assert.equal(dec.records[0].ocd, ocd, `OCD ${ocd}`);
    }
  });

  it("decodes a v3 manifest without OCD field", () => {
    const text = [
      "VerSDPak:3",
      "Port:OFFDEPOT1:4000",
      "User:u",
      "Client:c",
      "Datime:1",
      "Description:legacy",
      "0:add:text://depot/x:0://depot/x",
      "",
    ].join("\n");
    const dec = decodeManifest(text);
    assert.equal(dec.records.length, 1);
    assert.equal(dec.records[0].depotSpec, "//depot/x");
    assert.equal(dec.records[0].ocd, "");
  });

  it("decodes a version-1 manifest with the legacy 4-field record layout", () => {
    const text = [
      "VerSDPak:1",
      "User:u",
      "Client:c",
      "Datime:1",
      "Description:ancient",
      "0:add:text://depot/x:0",
      "",
    ].join("\n");
    const dec = decodeManifest(text);
    assert.equal(dec.records.length, 1);
    assert.equal(dec.records[0].depotSpec, "//depot/x");
    assert.equal(dec.records[0].mappedSpec, "//depot/x");
  });

  it("parses seqnos beyond 99 as multi-digit values", () => {
    const text = encodeManifest(META, [
      rec(99, "add", "text", "_c_", "//depot/a", 0),
      rec(100, "add", "text", "_c_", "//depot/b", 0),
      rec(150, "add", "text", "_c_", "//depot/c", 0),
    ]);
    const dec = decodeManifest(text);
    assert.deepEqual(dec.records.map((r) => r.seqno), [99, 100, 150]);
  });

  it("parses a v4-style integration adjunct record", () => {
    const text = [
      "VerSDPak:6",
      "Port:p:1",
      "User:u",
      "Client:c",
      "Datime:1",
      "Description:integ",
      "0:integrate:text:oc_://depot/dest:5://depot/dest",
      "0+0:merge from://depot/donor:2:5",
      "",
    ].join("\n");
    const dec = decodeManifest(text);
    assert.equal(dec.integrations.length, 1);
    assert.equal(dec.integrations[0].parentSeqno, 0);
    assert.equal(dec.integrations[0].donorSpec, "//depot/donor");
    assert.equal(dec.integrations[0].startRev, 2);
    assert.equal(dec.integrations[0].endRev, 5);
  });

  it("rejects unsupported version on read", () => {
    const text = [
      "VerSDPak:99",
      "Port:p:1",
      "User:u",
      "Client:c",
      "Datime:1",
      "Description:future",
      "",
    ].join("\n");
    assert.throws(() => decodeManifest(text), SodaError);
  });

  it("rejects malformed OCD on encode", () => {
    assert.throws(
      () => encodeManifest(META, [rec(0, "add", "text", "xyz", "//depot/x", 0)]),
      SodaError,
    );
  });

  it("rejects record with non-depot path", () => {
    const text = [
      "VerSDPak:6",
      "Port:p:1",
      "User:u",
      "Client:c",
      "Datime:1",
      "Description:bad",
      "0:add:text:_c_:relative/path:0:relative/path",
      "",
    ].join("\n");
    assert.throws(() => decodeManifest(text), SodaError);
  });

  it("rejects record with unknown action", () => {
    const text = [
      "VerSDPak:6",
      "Port:p:1",
      "User:u",
      "Client:c",
      "Datime:1",
      "Description:bad",
      "0:scramble:text:_c_://depot/x:0://depot/x",
      "",
    ].join("\n");
    assert.throws(() => decodeManifest(text), SodaError);
  });
});

describe("production manifest taxonomy", () => {
  it("keeps pal manifest and interop migration metadata in sync", () => {
    const manifestText = readFileSync(new URL("../pal-manifest.json", import.meta.url), "utf8");
    const manifest = JSON.parse(manifestText) as {
      interop: string[];
      productionEntries?: Record<string, {
        classification: string;
        destination: unknown;
        reason: string;
        notes: string;
      }>;
    };

    const migrationText = readFileSync(new URL("../interop-migration-map.json", import.meta.url), "utf8");
    const migrationMap = JSON.parse(migrationText) as {
      allowedClassifications: string[];
      entries: Array<{
        file: string;
        classification: string;
        destination: unknown;
        reason: string;
        notes: string;
        coverage?: {
          kind?: string;
          card?: string;
          reason?: string;
        };
      }>;
    };
 
    assert.ok(Array.isArray(manifest.interop));
    assert.deepEqual(
      manifest.interop.slice().sort(),
      migrationMap.entries.map((entry) => entry.file).slice().sort(),
    );

    for (const allowed of ["contract-card", "memory-scenario", "smoke-ring"]) {
      assert.ok(
        migrationMap.allowedClassifications.includes(allowed),
        `allowed classifications should include ${allowed}`,
      );
    }

    const manifestEntries = manifest.productionEntries ?? {};
    assert.equal(Object.keys(manifestEntries).length, manifest.interop.length);

    for (const file of manifest.interop) {
      const manifestEntry = manifestEntries[file];
      assert.ok(manifestEntry, `missing manifest metadata for ${file}`);
      assert.ok(
        migrationMap.allowedClassifications.includes(manifestEntry.classification),
        `unexpected classification for ${file}`,
      );
 
      const mapEntry = migrationMap.entries.find((entry) => entry.file === file);
      assert.ok(mapEntry, `missing map entry for ${file}`);
      assert.equal(mapEntry.classification, manifestEntry.classification);
      assert.deepEqual(mapEntry.destination, manifestEntry.destination);
      assert.equal(mapEntry.reason, manifestEntry.reason);
      assert.equal(mapEntry.notes, manifestEntry.notes);

      assert.ok(mapEntry.coverage, `missing coverage metadata for ${file}`);
      assert.ok(
        typeof mapEntry.coverage?.kind === "string" && mapEntry.coverage.kind.trim().length > 0,
        `coverage.kind missing for ${file}`,
      );
      assert.ok(
        mapEntry.coverage.kind === "contract-card" || mapEntry.coverage.kind === "smoke-exemption",
        `unsupported coverage kind ${mapEntry.coverage.kind} for ${file}`,
      );

      if (mapEntry.coverage.kind === "contract-card") {
        assert.ok(
          typeof mapEntry.coverage.card === "string" && mapEntry.coverage.card.trim().length > 0,
          `contract-card coverage missing card for ${file}`,
        );
      } else {
        assert.ok(
          typeof mapEntry.coverage.reason === "string" && mapEntry.coverage.reason.trim().length > 0,
          `smoke-exemption coverage missing reason for ${file}`,
        );
      }
    }
  });
});

describe("facet naming", () => {
  it("builds stem from seqno, leaf, and rev", () => {
    assert.equal(facetStem(0, "//depot/foo/bar.txt", 3), "00_bar.txt_v3");
    assert.equal(facetStem(7, "//depot/a/b/c", 12), "07_c_v12");
  });

  it("zero-pads seqno to two digits but allows more digits past 99", () => {
    assert.equal(facetStem(99, "//depot/x", 1), "99_x_v1");
    assert.equal(facetStem(100, "//depot/x", 1), "100_x_v1");
  });

  it("derives orig / changed / diff names from stem", () => {
    const n = facetNames("00_a.txt_v1");
    assert.equal(n.orig, "00_a.txt_v1");
    assert.equal(n.changed, "00_a.txt_v1_changed");
    assert.equal(n.diff, "00_a.txt_v1_diff");
  });

  it("rejects depot spec with empty leaf", () => {
    assert.throws(() => facetStem(0, "//depot/", 1), SodaError);
  });
});

describe("ocdPresent", () => {
  it("decodes common patterns", () => {
    assert.deepEqual(ocdPresent("oc_"), { orig: true, changed: true, diff: false });
    assert.deepEqual(ocdPresent("_c_"), { orig: false, changed: true, diff: false });
    assert.deepEqual(ocdPresent("o__"), { orig: true, changed: false, diff: false });
    assert.deepEqual(ocdPresent("___"), { orig: false, changed: false, diff: false });
    assert.deepEqual(ocdPresent("o_d"), { orig: true, changed: false, diff: true });
    assert.deepEqual(ocdPresent("_cd"), { orig: false, changed: true, diff: true });
  });
});
