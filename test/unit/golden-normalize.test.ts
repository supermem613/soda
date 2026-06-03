import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { normalize } from "../e2e/harness.js";

describe("golden normalize", () => {
  it("normalizes case handling across case-sensitive and case-insensitive filesystems", () => {
    // Guards the GitHub Actions Linux failure where info goldens captured on
    // Windows expected "insensitive" but Linux correctly reported "sensitive".
    const textSensitive = normalize("Case Handling: sensitive\n", { cwd: "C:\\repo" });
    const textInsensitive = normalize("Case Handling: insensitive\n", { cwd: "C:\\repo" });
    const jsonSensitive = normalize('{"caseHandling":"sensitive"}\n', { cwd: "C:\\repo" });
    const jsonInsensitive = normalize('{"caseHandling":"insensitive"}\n', { cwd: "C:\\repo" });

    assert.equal(textSensitive, "Case Handling: <CASE_HANDLING>\n");
    assert.equal(textInsensitive, "Case Handling: <CASE_HANDLING>\n");
    assert.equal(jsonSensitive, '{"caseHandling":"<CASE_HANDLING>"}\n');
    assert.equal(jsonInsensitive, '{"caseHandling":"<CASE_HANDLING>"}\n');
  });
});
