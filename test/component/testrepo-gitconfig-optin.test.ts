import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "../support/testRepo.js";

const crlfBytes = "alpha\r\nbeta\r\n";
const lfBytes = "alpha\nbeta\n";

function writeFixtureFile(repo: TestRepo, rel: string, content: string): void {
  const full = path.join(repo.cwd, rel);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, content);
}

function configValue(repo: TestRepo, key: string): string {
  const result = repo.runGit(["config", "--get", key]);
  return result.status === 0 ? result.stdout.trim() : "";
}

function storedBytes(repo: TestRepo, rel: string): string {
  return repo.runGit(["cat-file", "blob", `HEAD:${rel}`]).stdout;
}

function filteredBytes(repo: TestRepo, rel: string): string {
  const oid = repo.runGit(["rev-parse", `HEAD:${rel}`]).stdout.trim();
  return repo.runGit(["cat-file", "--filters", "--path", rel, oid]).stdout;
}

function commitFixture(repo: TestRepo, rels: string[], msg: string): void {
  repo.runGit(["add", ...rels]);
  repo.runGit(["commit", "-qm", msg]);
}

function message(fixture: string, key: string, expected: string, actual: string): string {
  return `${fixture} fixture ${key}: expected ${JSON.stringify(expected)}, actual ${JSON.stringify(actual)}`;
}

test("a fixture that opts in to core.autocrlf=true gets it, and the default fixture does not", () => {
  const defaultRepo = new TestRepo();
  try {
    const key = "core.autocrlf";
    const actualConfig = configValue(defaultRepo, key);
    assert.ok(
      actualConfig === "" || actualConfig === "false",
      message("default", key, "false or unset", actualConfig),
    );

    const rel = "default-crlf.txt";
    writeFixtureFile(defaultRepo, rel, crlfBytes);
    commitFixture(defaultRepo, [rel], "default crlf bytes");
    const actualStored = storedBytes(defaultRepo, rel);
    assert.equal(actualStored, crlfBytes, message("default", key, crlfBytes, actualStored));
  } finally {
    defaultRepo.destroy();
  }

  const optInRepo = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
  try {
    const key = "core.autocrlf";
    const rel = "opt-in-crlf.txt";
    writeFixtureFile(optInRepo, rel, crlfBytes);
    commitFixture(optInRepo, [rel], "opt in crlf bytes");

    const actualConfig = configValue(optInRepo, key);
    const actualStored = storedBytes(optInRepo, rel);
    assert.deepEqual(
      { config: actualConfig, bytes: actualStored },
      { config: "true", bytes: lfBytes },
      message("opt-in", key, lfBytes, actualStored),
    );
  } finally {
    optInRepo.destroy();
  }

  const attrRepo = new TestRepo();
  try {
    const key = "core.autocrlf";
    const rel = "attr-crlf.txt";
    writeFixtureFile(attrRepo, ".gitattributes", `${rel} text eol=crlf\n`);
    writeFixtureFile(attrRepo, rel, lfBytes);
    commitFixture(attrRepo, [".gitattributes", rel], "attribute crlf worktree bytes");

    const actualFiltered = filteredBytes(attrRepo, rel);
    assert.equal(actualFiltered, crlfBytes, message("attribute", key, crlfBytes, actualFiltered));
  } finally {
    attrRepo.destroy();
  }
});
