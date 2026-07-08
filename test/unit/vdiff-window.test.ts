import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { vdiffBrowserProfileDir, vdiffBrowserArgs } from "../../src/vdiff/window.js";
import { recreateVdiffBrowserProfile } from "../../src/vdiff/profile.js";

describe("vdiff window launch", () => {
  it("uses a persistent profile under ~/.sd/vdiff/browser-profile, not a temp dir", () => {
    const home = path.join(os.tmpdir(), "soda-home-fixture");
    const dir = vdiffBrowserProfileDir(home);
    assert.equal(dir, path.join(home, ".sd", "vdiff", "browser-profile"));
    assert.ok(!dir.startsWith(os.tmpdir()) || dir.startsWith(home), "profile is rooted at the user home, not an ephemeral tmp path");
  });

  it("builds browser args with the profile dir, the URL, and first-run/sync suppression flags", () => {
    const profileDir = "/home/u/.sd/vdiff/browser-profile";
    const url = "http://127.0.0.1:5050/?token=abc";
    const args = vdiffBrowserArgs(url, profileDir);

    assert.ok(args.includes(`--user-data-dir=${profileDir}`), "pins the persistent profile dir");
    assert.ok(args.includes(`--app=${url}`), "opens the URL as an app window");
    assert.ok(args.includes("--no-first-run"), "suppresses the first-run experience");
    assert.ok(args.includes("--no-default-browser-check"), "suppresses the default-browser prompt");
    assert.ok(args.includes("--disable-sync"), "suppresses the sync/sign-in prompt");
    assert.ok(
      args.some((a) => a.startsWith("--disable-features=")),
      "disables residual first-run/identity feature nudges",
    );
  });

  it("does not carry the legacy cleanup-marker arg (persistent profile is never deleted)", () => {
    const args = vdiffBrowserArgs("http://127.0.0.1:1/?token=x", "/p");
    assert.ok(!args.some((a) => a.startsWith("--soda-vdiff-profile=")), "no delete-on-close cleanup marker");
  });

  it("preserves an active profile directory when recreating a profile", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-profile-"));
    fs.writeFileSync(path.join(dir, ".active"), "in-use", "utf8");

    recreateVdiffBrowserProfile(dir);

    assert.ok(fs.existsSync(dir), "the profile directory remains present");
    assert.ok(fs.existsSync(path.join(dir, ".active")), "active profile markers are preserved");
  });
});
