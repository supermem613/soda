import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";

import { TestRepo } from "../harness.js";
import { readArchive } from "../../../src/pack/zip.js";
import { decodeManifest } from "../../../src/pack/manifest.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string } {
  return JSON.parse(res.stdout);
}

function first(res: { stdout: string }): JsonRecord {
  const data = json(res).data;
  assert.ok(data[0], "expected at least one config record");
  return data[0];
}

describe("sd config", () => {
  it("sets and lists profile repo defaults", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    const match = "https://dev.azure.com/office/ISS/_git/augloop-workflows";
    const sparse =
      ".scopes,.yarn,plugins/.augloop,workflows/odsp-copilot,workflows/copilot-licensing,workflows/sharepoint-knowledge-agent,workflows/odsp-agent-runtime";
    try {
      const rootSet = await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.root", "C:\\s"]);
      assert.equal(rootSet.status, 0, rootSet.stdout);
      const setupSet = await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.setup", "off"]);
      assert.equal(setupSet.status, 0, setupSet.stdout);
      const sparseSet = await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.sparse", sparse]);
      assert.equal(sparseSet.status, 0, sparseSet.stdout);

      const profile = JSON.parse(fs.readFileSync(path.join(r.home, ".sd", "config.json"), "utf8"));
      assert.deepEqual(profile, {
        version: 1,
        repoDefaults: [
          {
            match,
            values: {
              "sidequest.root": "C:\\s",
              "sidequest.setup": "off",
              "sidequest.sparse": sparse,
            },
          },
        ],
      });

      const listed = json(await r.runSd(["config", "repo-defaults", "list", "--profile"])).data;
      assert.deepEqual(listed, [
        {
          match,
          key: "sidequest.root",
          value: "C:\\s",
          scope: "profile",
          sourcePath: path.join(r.home, ".sd", "config.json"),
        },
        {
          match,
          key: "sidequest.setup",
          value: "off",
          scope: "profile",
          sourcePath: path.join(r.home, ".sd", "config.json"),
        },
        {
          match,
          key: "sidequest.sparse",
          value: sparse,
          scope: "profile",
          sourcePath: path.join(r.home, ".sd", "config.json"),
        },
      ]);
    } finally {
      r.destroy();
    }
  });

  it("unsets and removes profile repo defaults", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    const match = "https://dev.azure.com/office/ISS/_git/augloop-workflows";
    try {
      assert.equal((await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.root", "C:\\s"])).status, 0);
      assert.equal((await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.setup", "off"])).status, 0);

      const unset = await r.runSd(["config", "repo-defaults", "unset", "--profile", match, "sidequest.setup"]);
      assert.equal(unset.status, 0, unset.stdout);
      assert.deepEqual(JSON.parse(fs.readFileSync(path.join(r.home, ".sd", "config.json"), "utf8")), {
        version: 1,
        repoDefaults: [{ match, values: { "sidequest.root": "C:\\s" } }],
      });

      const remove = await r.runSd(["config", "repo-defaults", "remove", "--profile", match]);
      assert.equal(remove.status, 0, remove.stdout);
      assert.deepEqual(JSON.parse(fs.readFileSync(path.join(r.home, ".sd", "config.json"), "utf8")), {
        version: 1,
      });
    } finally {
      r.destroy();
    }
  });

  it("applies profile repo defaults to the current workspace without overwriting existing values", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    const match = "https://dev.azure.com/office/ISS/_git/augloop-workflows";
    const sparse = ".scopes,.yarn,plugins/.augloop";
    try {
      r.runGit(["remote", "add", "origin", match]);
      assert.equal((await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.root", "C:\\s"])).status, 0);
      assert.equal((await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.setup", "off"])).status, 0);
      assert.equal((await r.runSd(["config", "repo-defaults", "set", "--profile", match, "sidequest.sparse", sparse])).status, 0);
      assert.equal((await r.runSd(["config", "set", "sidequest.root", "D:\\manual"])).status, 0);

      const workspacePath = path.join(r.cwd, ".sd", "config.json");
      const beforeDryRun = fs.readFileSync(workspacePath, "utf8");
      const dryRun = json(await r.runSd(["config", "repo-defaults", "apply", "--dry-run"])).data;
      assert.deepEqual(dryRun, [
        { match, key: "sidequest.root", value: "C:\\s", action: "skip-existing", scope: "workspace", sourcePath: workspacePath },
        { match, key: "sidequest.setup", value: "off", action: "would-apply", scope: "workspace", sourcePath: workspacePath },
        { match, key: "sidequest.sparse", value: sparse, action: "would-apply", scope: "workspace", sourcePath: workspacePath },
      ]);
      assert.equal(fs.readFileSync(workspacePath, "utf8"), beforeDryRun);

      const applied = json(await r.runSd(["config", "repo-defaults", "apply"])).data;
      assert.deepEqual(applied, [
        { match, key: "sidequest.root", value: "C:\\s", action: "skip-existing", scope: "workspace", sourcePath: workspacePath },
        { match, key: "sidequest.setup", value: "off", action: "applied", scope: "workspace", sourcePath: workspacePath },
        { match, key: "sidequest.sparse", value: sparse, action: "applied", scope: "workspace", sourcePath: workspacePath },
      ]);
      assert.deepEqual(JSON.parse(fs.readFileSync(workspacePath, "utf8")), {
        version: 1,
        sidequest: {
          root: "D:\\manual",
          setup: "off",
          sparse,
        },
      });
    } finally {
      r.destroy();
    }
  });

  it("writes workspace config and reports origins", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const set = await r.runSd(["config", "set", "pack.client", "WORKSPACE-CLIENT"]);
      assert.equal(set.status, 0, set.stdout);

      const get = await r.runSd(["config", "get", "pack.client", "--show-origin"]);
      assert.equal(get.status, 0, get.stdout);
      const rec = first(get);
      assert.equal(rec.key, "pack.client");
      assert.equal(rec.value, "WORKSPACE-CLIENT");
      assert.equal(rec.scope, "workspace");
      assert.equal(rec.sourceType, "workspace");
      assert.equal(rec.sourcePath, path.join(r.cwd, ".sd", "config.json"));

      const config = JSON.parse(fs.readFileSync(path.join(r.cwd, ".sd", "config.json"), "utf8"));
      assert.deepEqual(config, { version: 1, pack: { client: "WORKSPACE-CLIENT" } });
    } finally {
      r.destroy();
    }
  });

  it("lets workspace config override profile config", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      assert.equal((await r.runSd(["config", "set", "user.name", "Profile User", "--profile"])).status, 0);
      assert.equal((await r.runSd(["config", "set", "user.name", "Workspace User"])).status, 0);

      const rec = first(await r.runSd(["config", "get", "user.name", "--show-origin"]));
      assert.equal(rec.value, "Workspace User");
      assert.equal(rec.scope, "workspace");

      const profile = first(await r.runSd(["config", "get", "user.name", "--profile", "--show-origin"]));
      assert.equal(profile.value, "Profile User");
      assert.equal(profile.scope, "profile");
    } finally {
      r.destroy();
    }
  });

  it("bootstraps missing values from git and can migrate them into profile config", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      r.setGitConfig("user.name", "Git User");
      r.setGitConfig("user.email", "git@example.com");
      r.setGitConfig("soda.client", "GIT-CLIENT");

      const boot = first(await r.runSd(["config", "get", "pack.client", "--show-origin"]));
      assert.equal(boot.value, "GIT-CLIENT");
      assert.equal(boot.sourceType, "git");

      const migrated = await r.runSd(["config", "migrate", "--profile"]);
      assert.equal(migrated.status, 0, migrated.stdout);
      const profilePath = path.join(r.home, ".sd", "config.json");
      const profile = JSON.parse(fs.readFileSync(profilePath, "utf8"));
      assert.deepEqual(profile, {
        version: 1,
        user: { name: "Git User", email: "git@example.com" },
        pack: { client: "GIT-CLIENT" },
      });
    } finally {
      r.destroy();
    }
  });

  it("uses resolved config in pack metadata", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      assert.equal((await r.runSd(["config", "set", "user.name", "Pack User"])).status, 0);
      assert.equal((await r.runSd(["config", "set", "pack.client", "PACK-CLIENT"])).status, 0);
      await r.open("edit", ["a.txt"], { content: "b\n" });

      const outPath = path.join(r.cwd, "configured.dpk");
      const pack = await r.runSd(["pack", "default", "-o", outPath]);
      assert.equal(pack.status, 0, pack.stdout);

      const manifest = (await readArchive(outPath)).get("_MANIFEST");
      assert.ok(manifest, "archive must contain a manifest");
      const decoded = decodeManifest(manifest.toString("utf8"));
      assert.equal(decoded.meta.user, "Pack User");
      assert.equal(decoded.meta.client, "PACK-CLIENT");
    } finally {
      r.destroy();
    }
  });

  it("uses resolved config for submit identity", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      assert.equal((await r.runSd(["config", "set", "user.name", "Submit User"])).status, 0);
      assert.equal((await r.runSd(["config", "set", "user.email", "submit@example.com"])).status, 0);
      await r.open("edit", ["a.txt"], { content: "submitted\n" });

      const submit = await r.runSd(["submit", "-d", "configured identity"]);
      assert.equal(submit.status, 0, submit.stdout);
      const author = r.runGit(["show", "-s", "--format=%an <%ae>", "HEAD"]).stdout.trim();
      assert.equal(author, "Submit User <submit@example.com>");
    } finally {
      r.destroy();
    }
  });

  it("rejects empty config values before they reach pack or submit", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const result = await r.runSd(["config", "set", "user.name", ""]);
      assert.notEqual(result.status, 0);
      assert.match(json(result).error ?? "", /cannot be empty/);
    } finally {
      r.destroy();
    }
  });

  it("ignores empty Git bootstrap values instead of treating the origin as the value", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      r.setGitConfig("user.name", "");
      const rec = first(await r.runSd(["config", "get", "user.name", "--show-origin"]));
      assert.equal(rec.value, "soda");
      assert.equal(rec.sourceType, "default");
    } finally {
      r.destroy();
    }
  });
});
