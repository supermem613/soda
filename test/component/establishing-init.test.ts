import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

function assertOkEnvelope(out: { status: number; stdout: string; stderr: string }, command: string): JsonObject {
  assert.equal(out.status, 0, `${command} failed: ${out.stderr || out.stdout}`);
  const js = /* SAFETY: asserted as { ok?: boolean; command?: string; data?: JsonObject }. */ JSON.parse(out.stdout) as { ok?: boolean; command?: string; data?: JsonObject };
  assert.equal(js.ok, true, `${command} returned an error envelope: ${out.stdout}`);
  assert.equal(js.command, command);
  return /* SAFETY: asserted as JsonObject. */ js as JsonObject;
}

function assertCompleteWorkspaceArtifacts(dir: string): void {
  const repoIdPath = path.join(dir, ".sd", "repo-id");
  assert.ok(fs.existsSync(repoIdPath), `expected ${repoIdPath} to exist`);
  const repoId = fs.readFileSync(repoIdPath, "utf8");
  assert.ok(repoId.trim().length > 0, `expected ${repoIdPath} to contain a non-empty repo id`);

  const metaPath = path.join(dir, ".sd", "meta.json");
  assert.ok(fs.existsSync(metaPath), `expected ${metaPath} to exist`);
  const meta = /* SAFETY: asserted as { repoId?: unknown }. */ JSON.parse(fs.readFileSync(metaPath, "utf8")) as { repoId?: unknown };
  assert.equal(runtimeTypeName(meta.repoId), "string", `expected ${metaPath} to contain a string repoId`);
  assert.ok((/* SAFETY: asserted as string. */ meta.repoId as string).trim().length > 0, `expected ${metaPath} repoId to be non-empty`);
}

describe("establishing verbs / initializeOrAdopt", () => {
  it("sd init creates a complete soda workspace", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-establishing-init-"));
    const repo = new TestRepo();
    const emptyDir = path.join(tempRoot, "empty-repo");
    fs.mkdirSync(emptyDir, { recursive: true });

    try {
      const out = await repo.runSdIn(emptyDir, ["init"]);
      assertOkEnvelope(out, "init");
      assertCompleteWorkspaceArtifacts(emptyDir);
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd init preserves the repository default branch when adopting from a feature branch", async () => {
    const repo = new TestRepo({
      autoInit: false,
      seed: [["seed.txt", "seed\n", "seed"]],
    });

    try {
      const remote =
        fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-init-default-")))
        + path.sep
        + "remote.git";
      fs.mkdirSync(remote, { recursive: true });
      fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
      assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0);
      const remoteHead = path.join(repo.cwd, ".git", "refs", "remotes", "origin", "HEAD");
      fs.mkdirSync(path.dirname(remoteHead), { recursive: true });
      fs.writeFileSync(remoteHead, "ref: refs/remotes/origin/main\n");

      const head = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(repo.runGit(["update-ref", "refs/heads/feature", head]).status, 0);
      assert.equal(repo.runGit(["checkout", "-q", "feature"]).status, 0);

      const initOut = await repo.runSd(["init"]);
      assertOkEnvelope(initOut, "init");

      const streamOut = await repo.runSd(["stream", "switch", "default"]);
      assertOkEnvelope(streamOut, "stream");

      const streams = /* SAFETY: asserted as soda streams.json. */ JSON.parse(
        fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8"),
      ) as { defaultBranch?: string };
      assert.equal(
        streams.defaultBranch,
        "main",
        "the default stream must keep the repository default branch",
      );
    } finally {
      repo.destroy();
    }
  });


  it("keeps the git dir inside the repo when the directory already has files", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-establishing-init-nonempty-"));
    const repo = new TestRepo();
    const project = path.join(tempRoot, "project");
    fs.mkdirSync(project, { recursive: true });
    fs.writeFileSync(path.join(project, "README.md"), "seed\n");

    try {
      const out = await repo.runSdIn(project, ["init"]);
      assertOkEnvelope(out, "init");
      assertCompleteWorkspaceArtifacts(project);

      const dotGit = path.join(project, ".git");
      assert.ok(fs.existsSync(dotGit), `expected ${dotGit} to exist`);
      const dotGitStat = fs.statSync(dotGit);
      assert.ok(
        dotGitStat.isDirectory(),
        `expected ${dotGit} to be the git directory itself`,
      );
      assert.equal(fs.readFileSync(path.join(project, "README.md"), "utf8"), "seed\n");
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("re-running sd init on an initialized repo is an idempotent success", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-establishing-init-"));
    const repo = new TestRepo();
    const emptyDir = path.join(tempRoot, "empty-repo");
    fs.mkdirSync(emptyDir, { recursive: true });

    try {
      const firstOut = await repo.runSdIn(emptyDir, ["init"]);
      assertOkEnvelope(firstOut, "init");
      assertCompleteWorkspaceArtifacts(emptyDir);

      const beforeRepoId = fs.readFileSync(path.join(emptyDir, ".sd", "repo-id"), "utf8");
      const beforeMeta = fs.readFileSync(path.join(emptyDir, ".sd", "meta.json"), "utf8");
      const beforeMetaObj = /* SAFETY: asserted as { repoId?: unknown }. */ JSON.parse(beforeMeta) as { repoId?: unknown };

      const secondOut = await repo.runSdIn(emptyDir, ["init"]);
      assertOkEnvelope(secondOut, "init");

      const afterRepoId = fs.readFileSync(path.join(emptyDir, ".sd", "repo-id"), "utf8");
      assert.equal(afterRepoId, beforeRepoId, "expected re-running sd init to leave repo-id unchanged");

      const afterMeta = /* SAFETY: asserted as { repoId?: unknown }. */ JSON.parse(fs.readFileSync(path.join(emptyDir, ".sd", "meta.json"), "utf8")) as { repoId?: unknown };
      assert.equal(afterMeta.repoId, beforeMetaObj.repoId, "expected re-running sd init to leave meta.json repoId unchanged");
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd init materializes matching profile repoDefaults without overwriting workspace values", async () => {
    const repo = new TestRepo({ autoInit: false });
    repo.runGit(["remote", "add", "origin", "https://github.com/supermem613/soda.git"]);
    fs.mkdirSync(path.join(repo.home, ".sd"), { recursive: true });
    fs.writeFileSync(
      path.join(repo.home, ".sd", "config.json"),
      JSON.stringify(
        {
          version: 1,
          repoDefaults: [
            {
              match: "https://github.com/supermem613/soda.git",
              values: {
                "sidequest.root": "C:\\s",
                "sidequest.setup": "off",
                "sidequest.sparse": "src,docs",
              },
            },
          ],
        },
        null,
        2,
      ) + "\n",
      "utf8",
    );

    try {
      const firstOut = await repo.runSd(["init"]);
      assertOkEnvelope(firstOut, "init");
      assert.deepEqual(JSON.parse(fs.readFileSync(path.join(repo.cwd, ".sd", "config.json"), "utf8")), {
        version: 1,
        sidequest: {
          root: "C:\\s",
          setup: "off",
          sparse: "src,docs",
        },
      });

      fs.writeFileSync(
        path.join(repo.cwd, ".sd", "config.json"),
        JSON.stringify({ version: 1, sidequest: { root: "D:\\manual" } }, null, 2) + "\n",
        "utf8",
      );
      const secondOut = await repo.runSd(["init"]);
      assertOkEnvelope(secondOut, "init");
      assert.deepEqual(JSON.parse(fs.readFileSync(path.join(repo.cwd, ".sd", "config.json"), "utf8")), {
        version: 1,
        sidequest: {
          root: "D:\\manual",
          setup: "off",
          sparse: "src,docs",
        },
      });
    } finally {
      repo.destroy();
    }
  });

  it("sd clone creates a complete workspace in the clone target", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-establishing-init-"));
    const repo = new TestRepo({ seed: [["README.md", "# demo\n", "seed"]] });
    const remoteDir = path.join(tempRoot, "remote.git");
    const cloneDir = path.join(tempRoot, "clone");

    try {
      const initOut = await repo.runSd(["init"]);
      assertOkEnvelope(initOut, "init");

      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const cloneOut = await repo.runSd(["clone", remoteDir, cloneDir]);
      assertOkEnvelope(cloneOut, "clone");
      assertCompleteWorkspaceArtifacts(cloneDir);
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd clone excludes its workspace before returning", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-establishing-init-"));
    const repo = new TestRepo({ seed: [["README.md", "# demo\n", "seed"]] });
    const remoteDir = path.join(tempRoot, "remote.git");
    const cloneDir = path.join(tempRoot, "clone");

    try {
      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const cloneOut = await repo.runSd(["clone", remoteDir, cloneDir]);
      assertOkEnvelope(cloneOut, "clone");

      const exclude = fs.readFileSync(path.join(cloneDir, ".git", "info", "exclude"), "utf8");
      assert.match(exclude, /^\/\.sd\/$/m, "clone excludes its Soda workspace before returning");
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd clone materializes matching profile repoDefaults in the clone target", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-establishing-init-"));
    const repo = new TestRepo({ seed: [["README.md", "# demo\n", "seed"]] });
    const remoteDir = path.join(tempRoot, "remote.git");
    const cloneDir = path.join(tempRoot, "clone");
    fs.mkdirSync(path.join(repo.home, ".sd"), { recursive: true });
    fs.writeFileSync(
      path.join(repo.home, ".sd", "config.json"),
      JSON.stringify(
        {
          version: 1,
          repoDefaults: [
            {
              match: remoteDir,
              values: {
                "sidequest.root": "C:\\s",
                "sidequest.setup": "off",
                "sidequest.sparse": "src,docs",
              },
            },
          ],
        },
        null,
        2,
      ) + "\n",
      "utf8",
    );

    try {
      const initOut = await repo.runSd(["init"]);
      assertOkEnvelope(initOut, "init");

      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const cloneOut = await repo.runSd(["clone", remoteDir, cloneDir]);
      assertOkEnvelope(cloneOut, "clone");
      assert.deepEqual(JSON.parse(fs.readFileSync(path.join(cloneDir, ".sd", "config.json"), "utf8")), {
        version: 1,
        sidequest: {
          root: "C:\\s",
          setup: "off",
          sparse: "src,docs",
        },
      });
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("sd connect creates a complete workspace", async () => {
    const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-component-establishing-init-"));
    const repo = new TestRepo({ seed: [["README.md", "# demo\n", "seed"]] });
    const remoteDir = path.join(tempRoot, "remote.git");

    try {
      const initOut = await repo.runSd(["init"]);
      assertOkEnvelope(initOut, "init");

      const bareInit = repo.runGit(["init", "--bare", remoteDir]);
      assert.equal(bareInit.status, 0, `git init --bare failed: ${bareInit.stderr || bareInit.stdout}`);

      const connectOut = await repo.runSd(["connect", remoteDir]);
      assertOkEnvelope(connectOut, "connect");
      assertCompleteWorkspaceArtifacts(repo.cwd);
    } finally {
      repo.destroy();
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });
});
