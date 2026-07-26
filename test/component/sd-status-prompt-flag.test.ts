import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
const hookPath = resolve(repoRoot, "extensions/oh-my-posh/sd-status.ps1");
const hookSource = readFileSync(hookPath, "utf8");
const setEnvVarStart = hookSource.indexOf("function Set-EnvVar");
assert.notEqual(setEnvVarStart, -1, "Set-EnvVar function should exist in the prompt hook");
const newAliasIndex = hookSource.indexOf("New-Alias", setEnvVarStart);
assert.notEqual(newAliasIndex, -1, "New-Alias should follow the Set-EnvVar body");
const body = hookSource.slice(setEnvVarStart, newAliasIndex);

describe("sd-status.ps1 prompt hook", () => {
  it("Set-EnvVar invokes status with the summary flag", () => {
    assert.match(body, /&\s*\$sdCommand\.Source\s+'status'/);
    assert.match(body, /'status'\s+('-s'|'--summary')/);
    assert.doesNotMatch(body, /&\s*\$sdCommand\.Source\s+'status'(?!\s+('-s'|'--summary'))/);
  });
});
