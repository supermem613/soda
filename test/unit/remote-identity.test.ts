import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { repositoryFromRemoteUrl } from "../../src/git/plumbing.js";

describe("repositoryFromRemoteUrl", () => {
  it("normalizes an https URL with a .git suffix to owner/name", () => {
    assert.equal(repositoryFromRemoteUrl("https://github.com/supermem613/soda.git"), "supermem613/soda");
  });

  it("normalizes an https URL without a .git suffix to owner/name", () => {
    assert.equal(repositoryFromRemoteUrl("https://github.com/supermem613/soda"), "supermem613/soda");
  });

  it("normalizes an scp-style ssh URL to owner/name", () => {
    assert.equal(repositoryFromRemoteUrl("git@github.com:supermem613/soda.git"), "supermem613/soda");
  });

  it("normalizes an ssh:// URL to owner/name", () => {
    assert.equal(repositoryFromRemoteUrl("ssh://git@github.com/supermem613/soda.git"), "supermem613/soda");
  });

  it("tolerates a trailing slash", () => {
    assert.equal(repositoryFromRemoteUrl("https://github.com/supermem613/soda/"), "supermem613/soda");
  });

  it("returns null when no remote URL is configured", () => {
    assert.equal(repositoryFromRemoteUrl(null), null);
  });
});
