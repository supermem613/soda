"use strict";

const fs = require("node:fs");
const mode = process.argv[2];
if (mode === "challenge") {
  const challenge = Buffer.from(`${require("node:crypto").randomUUID()}\n`);
  let offset = 0;
  while (offset < challenge.length) {
    offset += fs.writeSync(1, challenge, offset, challenge.length - offset);
  }
  const input = fs.readFileSync(0);
  if (input.subarray(0, challenge.length).equals(challenge)) {
    process.stdout.end(input.subarray(challenge.length));
  } else {
    fs.writeSync(2, "owned probe challenge mismatch\n");
    process.exitCode = 23;
  }
  return;
}
if (mode === "hold") {
  fs.watch(__filename, () => {});
  return;
}
if (mode === "reject") {
  fs.writeSync(2, "owned probe rejected input\n");
  fs.closeSync(0);
  process.exit(23);
}
if (mode === "context") {
  fs.writeSync(2, JSON.stringify({
    cwd: fs.realpathSync("."),
    value: process.env.SODA_PROCESS_PROBE,
    removedValue: process.env.SODA_PROCESS_REMOVE ?? "cleared",
  }));
}
process.stdin.on("data", (chunk) => {
  if (!process.stdout.write(chunk)) process.stdin.pause();
});
process.stdout.on("drain", () => process.stdin.resume());
process.stdin.on("end", () => process.stdout.end());
