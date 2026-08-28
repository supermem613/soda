import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";

import { doctorCommand } from "../../../src/commands/doctor.js";
import { ExitSignal, type PlatformHost } from "../../../src/platform/host.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: doctor must detect an autocrlf phantom-dirty path, leave
// it untouched without fix, and restore it under fix. MemoryPal cannot host the
// status/diff split under core.autocrlf=true.
//
// BOUNDARY is the phantom-dirty check only. Full "sd doctor" / "sd doctor fix"
// CLI arms re-ran every other doctor check twice for no extra contract value.

interface DoctorRecord {
  name: string;
  ok: boolean;
  detail: string;
  issueKind?: string;
  path?: string;
  action?: string;
  fixStatus?: string;
}

async function runPhantomDoctor(r: RealSdRepo, fix: boolean): Promise<DoctorRecord[]> {
  let stdout = "";
  let exitCode = 0;
  const host: PlatformHost = {
    out: (text) => {
      stdout += text;
    },
    err: () => {},
    setExitCode: (code) => {
      exitCode = code;
    },
    exit: (code) => {
      throw new ExitSignal(code);
    },
    exitCode: () => exitCode,
    homeDir: () => r.home,
  };
  // Match RealSdRepo.runSd env pin so FS status/heal stay zero-spawn under the
  // fixture HOME/GIT_CONFIG_* isolation (no host autocrlf leak).
  const saved = new Map<string, string | undefined>();
  for (const key of ["HOME", "USERPROFILE", "LOCALAPPDATA", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0"] as const) {
    saved.set(key, process.env[key]);
  }
  process.env.HOME = r.home;
  process.env.USERPROFILE = r.home;
  process.env.LOCALAPPDATA = path.join(r.home, "AppData", "Local");
  process.env.GIT_CONFIG_GLOBAL = path.join(r.home, ".gitconfig-empty");
  process.env.GIT_CONFIG_SYSTEM = process.platform === "win32" ? "NUL" : "/dev/null";
  process.env.GIT_CONFIG_COUNT = "1";
  process.env.GIT_CONFIG_KEY_0 = "safe.bareRepository";
  process.env.GIT_CONFIG_VALUE_0 = "all";
  try {
    await doctorCommand({ fix, only: ["phantom-dirty"] }, { workingDir: r.cwd, host });
  } finally {
    for (const [k, v] of saved) {
      if (v === undefined) {
        delete process.env[k];
      } else {
        process.env[k] = v;
      }
    }
  }
  const parsed = /* SAFETY: asserted as { data: DoctorRecord[] }. */ JSON.parse(stdout) as { data: DoctorRecord[] };
  return parsed.data;
}

describe("sd doctor repairs a phantom-dirty working tree", () => {
  it("reports a phantom without fix, then restores it under fix", async () => {
    // Zero-git tip: conf.txt CRLF under autocrlf=true (LF blob in object DB).
    const r = new RealSdRepo({ seed: "autocrlf-phantom" });
    try {
      // Adopt once so FS status/heal paths are available (same as runSd).
      await r.adopt();
      // Plant the autocrlf phantom: raw LF worktree bytes for an LF blob tip.
      r.writeFile("conf.txt", "a\nb\n");
      assert.equal(r.readBytes("conf.txt").toString("utf8"), "a\nb\n", "precondition: planted LF phantom bytes");

      const reportData = await runPhantomDoctor(r, false);
      const flagged = reportData.find((record) => record.issueKind === "phantom-dirty" && record.path === "conf.txt");
      assert.ok(flagged, "doctor must flag the phantom-dirty path: " + JSON.stringify(reportData));
      assert.equal(flagged?.ok, false, "the un-fixed phantom-dirty record must report ok:false");
      assert.equal(r.readBytes("conf.txt").toString("utf8"), "a\nb\n", "doctor without fix must not mutate the worktree");

      const fixData = await runPhantomDoctor(r, true);
      const repaired = fixData.find(
        (record) => record.issueKind === "phantom-dirty" && record.path === "conf.txt" && record.ok === true,
      );
      assert.ok(
        repaired,
        "doctor fix must report a repaired phantom-dirty record for conf.txt: " + JSON.stringify(fixData),
      );
      assert.equal(repaired?.fixStatus, "restored", "the phantom-dirty record must report it was restored");
      assert.equal(r.readBytes("conf.txt").toString("utf8"), "a\r\nb\r\n", "the worktree must be smudge-clean after doctor fix");
    } finally {
      r.destroy();
    }
  });
});
