import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { buildProgram } from "../../src/cli-main.js";

const ESC = String.fromCharCode(27);

interface StreamShape {
  columns?: number;
  isTTY?: boolean;
}

function withStreamShape<T>(stream: NodeJS.WriteStream, shape: StreamShape, run: () => T): T {
  const columnsDescriptor = Object.getOwnPropertyDescriptor(stream, "columns");
  const isTtyDescriptor = Object.getOwnPropertyDescriptor(stream, "isTTY");
  Object.defineProperty(stream, "columns", { configurable: true, value: shape.columns });
  Object.defineProperty(stream, "isTTY", { configurable: true, value: shape.isTTY });
  try {
    return run();
  } finally {
    if (columnsDescriptor) {
      Object.defineProperty(stream, "columns", columnsDescriptor);
    } else {
      Reflect.deleteProperty(stream, "columns");
    }
    if (isTtyDescriptor) {
      Object.defineProperty(stream, "isTTY", isTtyDescriptor);
    } else {
      Reflect.deleteProperty(stream, "isTTY");
    }
  }
}

function withOutputShapes<T>(shapes: { stdout?: StreamShape; stderr?: StreamShape }, run: () => T): T {
  return withStreamShape(process.stdout, shapes.stdout ?? {}, () =>
    withStreamShape(process.stderr, shapes.stderr ?? {}, run));
}

describe("top-level help formatting", () => {
  it("keeps non-tty help detailed and grouped", () => {
    const help = withOutputShapes({ stderr: { columns: undefined, isTTY: false } }, () => buildProgram({}).helpInformation());

    assert.match(help, / {2}== Workspace ==\n {2}- chunks \[options\] \[file\]\n {4}List the per-chunk ownership/);
    assert.match(help, / {2}== Changelists ==\n {2}- abort \[options\]\n {4}Abort the active conflict transaction/);
    assert.match(help, / {2}- change \[options\] \[cl\]\n {4}Create, delete, or protect\/unprotect/);
    assert.ok(help.indexOf("  == Workspace ==") < help.indexOf("  == Changelists =="));
    assert.equal(help.includes(`${ESC}[`), false);
  });

  it("flows wrapped command cards horizontally when the terminal is wide", () => {
    const help = withOutputShapes({ stderr: { columns: 160, isTTY: false } }, () => buildProgram({}).helpInformation());

    assert.match(help, / {2}- chunks \[options\] \[file\]\s+\|\s+- conflicts \[options\]/);
    assert.match(help, / {4}List the per-chunk ownership.+List carried conflicts/);
    assert.match(help, /freshness tokens/);
  });

  it("styles section names and command names when stderr is interactive", () => {
    const help = withOutputShapes({
      stdout: { columns: 160, isTTY: false },
      stderr: { columns: 160, isTTY: true },
    }, () => buildProgram({}).helpInformation());

    assert.ok(help.includes(`${ESC}[1m${ESC}[36m== Workspace ==${ESC}[0m`));
    assert.ok(help.includes(`${ESC}[1m${ESC}[33m- chunks [options] [file]`));
    assert.ok(help.includes(`- chunks [options] [file]${ESC}[0m  `));
    assert.equal(help.includes(`${ESC}[33m    List the per-chunk ownership`), false);
  });
});
