import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema } from "../../src/registry.js";

interface SchemaCommand {
  path: string[];
  summary?: string;
  description?: string;
  pitfalls?: string[];
}

describe("stream bind schema", () => {
  it("documents bind/unbind and default-stream positional refuse", () => {
    const schema = /* SAFETY: asserted as { commands: SchemaCommand[] }. */ buildSchema("0.1.0") as {
      commands: SchemaCommand[];
    };
    const byPath = new Map(schema.commands.map((command) => [command.path.join(" "), command]));
    const bind = byPath.get("stream bind");
    const unbind = byPath.get("stream unbind");
    const pull = byPath.get("pull");
    const push = byPath.get("push");
    assert.ok(bind, "schema includes stream bind");
    assert.match(bind.summary ?? "", /Git upstream/);
    assert.ok(unbind, "schema includes stream unbind");
    assert.match(unbind.summary ?? "", /reattach the recorded repository default/);
    assert.ok(pull, "schema includes pull");
    assert.match(pull.description ?? "", /sd stream bind/);
    assert.ok(push, "schema includes push");
    assert.match(push.description ?? "", /sd stream bind/);
  });
});
