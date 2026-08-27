import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";

import { TestRepo } from "./harness.js";
import { fs } from "../../src/platform/hostFs.js";

interface ConfigEnvelope {
  ok: boolean;
  command: string;
  data: Array<JsonObject>;
}

function configEnvelope(stdout: string): ConfigEnvelope {
  return /* SAFETY: asserted as ConfigEnvelope. */ JSON.parse(stdout) as ConfigEnvelope;
}

async function disableSidequests(r: TestRepo): Promise<void> {
  const result = await r.runSd(["config", "set", "sidequest.enabled", "false"]);
  if (result.status !== 0) {
    throw new Error(`failed to disable sidequests: ${result.stdout || result.stderr}`);
  }
}

describe("sidequest.enabled config", () => {
  it("reports sidequests enabled by default", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const result = await r.runSd(["config", "get", "sidequest.enabled"]);

      assert.equal(result.status, 0, result.stdout);
      assert.deepEqual(configEnvelope(result.stdout).data, [
        { key: "sidequest.enabled", value: "true" },
      ]);
    } finally {
      r.destroy();
    }
  });

  it("rejects non-boolean values", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const result = await r.runSd(["config", "set", "sidequest.enabled", "off"]);

      assert.notEqual(result.status, 0, result.stdout);
      assert.match(
        result.stdout,
        /soda: config key sidequest\.enabled must be true or false\./,
      );
    } finally {
      r.destroy();
    }
  });

  it("rejects non-boolean values read from the config file", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);
      fs.writeFileSync(
        path.join(r.cwd, ".sd", "config.json"),
        `${JSON.stringify({ version: 1, sidequest: { enabled: "off" } }, null, 2)}\n`,
        "utf8",
      );

      const result = await r.runSd(["config", "get", "sidequest.enabled"]);
      const envelope = /* SAFETY: asserted as { error?: string }. */ JSON.parse(result.stdout) as { error?: string };

      assert.notEqual(result.status, 0, result.stdout);
      assert.match(
        envelope.error ?? "",
        /field "sidequest\.enabled" must be true or false\./,
      );
    } finally {
      r.destroy();
    }
  });

  it("blocks sidequest creation when disabled", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);

      const result = await r.runSd(["sidequest", "start", "blocked"]);
      const envelope = /* SAFETY: asserted as { error?: string; detail?: unknown; }. */ JSON.parse(result.stdout) as {
        error?: string;
        detail?: unknown;
      };

      assert.equal(result.status, 1, result.stdout);
      assert.equal(envelope.error, "soda: sidequests are disabled in this repo.");
      assert.deepEqual(envelope.detail, { enabled: false });
    } finally {
      r.destroy();
    }
  });

  it("blocks every state-advancing sidequest command when disabled", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);
      const commands = [
        ["sidequest", "finish", "blocked"],
        ["sidequest", "refresh", "blocked"],
        ["sidequest", "recover", "blocked", "-t", "HEAD"],
      ];

      for (const args of commands) {
        const result = await r.runSd(args);
        const envelope = /* SAFETY: asserted as { error?: string; detail?: unknown; }. */ JSON.parse(result.stdout) as {
          error?: string;
          detail?: unknown;
        };

        assert.equal(
          envelope.error,
          "soda: sidequests are disabled in this repo.",
          `${args.join(" ")}: ${result.stdout}`,
        );
        assert.deepEqual(envelope.detail, { enabled: false });
      }
    } finally {
      r.destroy();
    }
  });

  it("blocks ordinary sync from an existing sidequest when disabled", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const started = await r.runSd(["sidequest", "start", "existing"]);
      if (started.status !== 0) {
        throw new Error(`failed to create test sidequest: ${started.stdout || started.stderr}`);
      }
      const path = ((/* SAFETY: asserted as { data: Array<{ path: string }> }. */ JSON.parse(started.stdout) as { data: Array<{ path: string }> }).data[0])?.path;
      if (!path) {
        throw new Error(`sidequest start did not return a path: ${started.stdout}`);
      }
      await disableSidequests(r);

      const result = await r.runSdIn(path, ["sync", "-n"]);
      const envelope = /* SAFETY: asserted as { error?: string; detail?: unknown; }. */ JSON.parse(result.stdout) as {
        error?: string;
        detail?: unknown;
      };

      assert.equal(envelope.error, "soda: sidequests are disabled in this repo.");
      assert.deepEqual(envelope.detail, { enabled: false });
    } finally {
      r.destroy();
    }
  });

  it("blocks recover before legacy sidequest migration mutates repository state", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);
      const workspaceDir = r.workspaceRepoDir();
      const legacyPath = path.join(workspaceDir, "sidequests.json");
      fs.writeFileSync(
        legacyPath,
        JSON.stringify({
          version: 1,
          sidequests: {
            legacy: {
              name: "legacy",
              path: path.join(workspaceDir, "worktrees", "legacy"),
              wtName: "legacy",
              originWtName: "main",
              stream: "legacy",
              originStream: "default",
              originRef: "refs/heads/main",
              baseSha: "0".repeat(40),
              state: "active",
              createdAt: new Date(0).toISOString(),
            },
          },
        }),
        "utf8",
      );

      await r.runSd(["sidequest", "recover", "legacy", "-t", "HEAD"]);

      const legacyRegistry = /* SAFETY: asserted as { sidequests: JsonObject; }. */ JSON.parse(fs.readFileSync(legacyPath, "utf8")) as {
        sidequests: JsonObject;
      };
      assert.ok(legacyRegistry.sidequests.legacy, "the blocked command must leave the legacy entry in place");
    } finally {
      r.destroy();
    }
  });

  it("reports disabled state from sidequest list", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);

      const result = await r.runSd(["sidequest", "list"]);

      assert.equal(result.status, 0, result.stdout);
      assert.deepEqual(
        (/* SAFETY: asserted as { data: unknown }. */ JSON.parse(result.stdout) as { data: unknown }).data,
        [{ enabled: false }],
      );
    } finally {
      r.destroy();
    }
  });

  it("allows inspection and cleanup of an existing sidequest while disabled", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const started = await r.runSd(["sidequest", "start", "existing"]);
      if (started.status !== 0) {
        throw new Error(`failed to create test sidequest: ${started.stdout || started.stderr}`);
      }
      await disableSidequests(r);

      const status = await r.runSd(["sidequest", "status", "existing"]);
      assert.equal(status.status, 0, status.stdout);
      assert.equal(
        ((/* SAFETY: asserted as { data: Array<{ enabled?: boolean }> }. */ JSON.parse(status.stdout) as { data: Array<{ enabled?: boolean }> }).data[0])?.enabled,
        false,
      );

      const abandoned = await r.runSd(["sidequest", "abandon", "existing", "-f"]);
      assert.equal(abandoned.status, 0, abandoned.stdout);
      assert.equal(
        ((/* SAFETY: asserted as { data: Array<{ enabled?: boolean }> }. */ JSON.parse(abandoned.stdout) as { data: Array<{ enabled?: boolean }> }).data[0])?.enabled,
        false,
      );
    } finally {
      r.destroy();
    }
  });

  it("reports disabled state on read and cleanup errors", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);

      const result = await r.runSd(["sidequest", "status", "missing"]);
      const envelope = /* SAFETY: asserted as { error?: string; detail?: unknown; }. */ JSON.parse(result.stdout) as {
        error?: string;
        detail?: unknown;
      };

      assert.equal(result.status, 1, result.stdout);
      assert.equal(envelope.error, "soda: no such sidequest missing.");
      assert.deepEqual(envelope.detail, { enabled: false });
    } finally {
      r.destroy();
    }
  });

  it("allows sidequest creation after explicit re-enable", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);
      const enabled = await r.runSd(["config", "set", "sidequest.enabled", "true"]);
      if (enabled.status !== 0) {
        throw new Error(`failed to enable sidequests: ${enabled.stdout || enabled.stderr}`);
      }

      const result = await r.runSd(["sidequest", "start", "enabled-again"]);

      assert.equal(result.status, 0, result.stdout);
    } finally {
      r.destroy();
    }
  });

  it("restores the enabled default when the key is unset", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      await disableSidequests(r);
      const unset = await r.runSd(["config", "unset", "sidequest.enabled"]);
      if (unset.status !== 0) {
        throw new Error(`failed to unset sidequest.enabled: ${unset.stdout || unset.stderr}`);
      }

      const result = await r.runSd(["config", "get", "sidequest.enabled"]);

      assert.equal(result.status, 0, result.stdout);
      assert.deepEqual(configEnvelope(result.stdout).data, [
        { key: "sidequest.enabled", value: "true" },
      ]);
    } finally {
      r.destroy();
    }
  });
});
