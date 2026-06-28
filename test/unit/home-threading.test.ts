import assert from "node:assert/strict";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { ConfigResolver } from "../../src/config/resolver.js";

test("homeDir option pins the profile config path", () => {
  const r = new ConfigResolver({ homeDir: "/tmp/sdhome" });
  assert.equal(r.pathFor("profile"), path.join("/tmp/sdhome", ".sd", "config.json"));
});

test("default profile path uses os.homedir", () => {
  const r2 = new ConfigResolver({});
  assert.equal(r2.pathFor("profile"), path.join(os.homedir(), ".sd", "config.json"));
});
