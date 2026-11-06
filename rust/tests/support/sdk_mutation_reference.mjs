import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [mode, source, root, operation, target] = process.argv.slice(2);
const owned = fs.realpathSync(root);
if (fs.realpathSync(process.cwd()) !== owned) {
  throw new Error("SDK reference escaped disposable fixture");
}
if (mode === "driver") {
  const log = path.join(path.dirname(owned), "home", "sdk-driver-events.jsonl");
  const event = (phase, code) => fs.appendFileSync(log, `${JSON.stringify({
    phase, code, pid: process.pid, operation, cwd: owned,
  })}\n`);
  event("start", null);
  process.on("exit", code => event("exit", code));
  process.argv = [process.execPath, source, operation];
  await import(pathToFileURL(source).href);
} else if (mode === "reference") {
  const backend = await import(pathToFileURL(source).href);
  const commands = {
    stage: ["add", "--", "tracked.txt"],
    path: ["checkout", target, "--", "tracked.txt"],
    path_at: ["checkout", target, "--", "tracked.txt"],
    detached: ["checkout", "--detach", target],
    branch: ["checkout", "target"],
    reset: ["reset", "--hard", target],
    merge_ff: ["merge", "--ff-only", target],
    restore_head: ["reset", "--hard", target],
  };
  if (!Object.hasOwn(commands, operation)) {
    throw new Error(`unknown SDK reference operation: ${operation}`);
  }
  const args = commands[operation];
  backend.setGitBackend({
    run(argv, options) {
      if (fs.realpathSync(options.cwd) !== owned) {
        throw new Error("frozen PAL Git call escaped owned fixture");
      }
      return backend.realGitRun(argv, options);
    },
    readHead(cwd) {
      if (fs.realpathSync(cwd) !== owned) throw new Error("PAL HEAD escaped fixture");
      return backend.readHeadShaRef(cwd);
    },
  });
  const { pal } = await import(pathToFileURL(path.join(path.dirname(source), "chunk-EV4QPXXP.js")).href);
  const calls = {
    // The frozen PAL has no staging entry. Its backend supplies the Git primitive.
    stage: () => backend.realGitRun(args, { cwd: owned }),
    path: () => pal.worktree.checkoutPath(target, "tracked.txt", owned),
    path_at: () => pal.worktree.checkoutPath(target, "tracked.txt", owned),
    detached: () => pal.worktree.checkoutDetach(target, owned),
    branch: () => pal.worktree.checkout("target", owned),
    reset: () => pal.worktree.resetHard(target, owned),
    merge_ff: () => pal.merge.mergeFfOnly(target, owned),
    restore_head: () => pal.worktree.resetHard(target, owned),
  };
  const result = await calls[operation]();
  const version = backend.realGitRun(["--version"], { cwd: owned });
  if (version.status !== 0) throw new Error("reference Git version probe failed");
  const log = path.join(path.dirname(owned), "home", "sdk-driver-events.jsonl");
  const children = fs.existsSync(log)
    ? fs.readFileSync(log, "utf8").trim().split("\n").map(line => JSON.parse(line))
        .filter(event => event.phase === "exit").map(event => {
          try {
            process.kill(event.pid, 0);
          } catch (error) {
            if (error.code !== "ESRCH") throw error;
            return { pid: event.pid, terminated: true };
          }
          throw new Error(`owned filter remains live: ${event.pid}`);
        })
    : [];
  process.stdout.write(JSON.stringify({
    provenance: operation === "stage" ? "frozen backend / owned Git add" : "frozen product PAL / owned mutation",
    args,
    status: result.status,
    stdout: result.stdout.toString("utf8"),
    stderr: result.stderr,
    children,
    gitVersion: version.stdout.toString("utf8").trim(),
    node: { executable: process.execPath, version: process.version },
  }));
} else {
  throw new Error(`unknown SDK probe mode: ${mode}`);
}
