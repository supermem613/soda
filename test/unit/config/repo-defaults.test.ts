import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { matchRepoDefaults, normalizeRepoUri } from "../../../src/config/repoDefaults.js";
import type { RepoDefaultConfigEntry } from "../../../src/config/schema.js";

describe("repo defaults", () => {
  it("normalizes common git remotes into comparable repo identifiers", () => {
    assert.equal(normalizeRepoUri("https://github.com/supermem613/soda.git"), "github.com/supermem613/soda");
    assert.equal(normalizeRepoUri("git@github.com:supermem613/soda.git"), "github.com/supermem613/soda");
    assert.equal(normalizeRepoUri("ssh://git@github.com/supermem613/soda.git"), "github.com/supermem613/soda");
    assert.equal(
      normalizeRepoUri("https://dev.azure.com/office/augloop/_git/augloop-workflows"),
      "dev.azure.com/office/augloop/augloop-workflows",
    );
    assert.equal(
      normalizeRepoUri("git@ssh.dev.azure.com:v3/office/augloop/augloop-workflows"),
      "dev.azure.com/office/augloop/augloop-workflows",
    );
  });

  it("matches exact repo URI defaults and broad org wildcard defaults in order", () => {
    const entries: RepoDefaultConfigEntry[] = [
      {
        match: "github.com/supermem613/*",
        values: {
          "sidequest.root": "C:\\s",
          "sidequest.setup": "off",
        },
      },
      {
        match: "https://github.com/supermem613/soda.git",
        values: {
          "sidequest.sparse": "src,docs",
          "sidequest.setup": "install",
        },
      },
    ];

    assert.deepEqual(matchRepoDefaults(entries, "git@github.com:supermem613/soda.git"), {
      "sidequest.root": "C:\\s",
      "sidequest.setup": "install",
      "sidequest.sparse": "src,docs",
    });
  });

  it("does not match wildcards across multiple path segments", () => {
    const entries: RepoDefaultConfigEntry[] = [
      {
        match: "github.com/*/soda",
        values: { "sidequest.root": "C:\\s" },
      },
    ];

    assert.deepEqual(matchRepoDefaults(entries, "github.com/org/team/soda"), {});
  });
});
