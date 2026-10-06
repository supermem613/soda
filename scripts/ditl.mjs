import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const STORES = ["conflicts", "transaction", "index", "markers"];
const HERE = dirname(fileURLToPath(import.meta.url));
const DEFAULT_GAPS = join(HERE, "ditl-gaps.json");

export function comparePair(left, right, gaps) {
  const blockers = [];
  const expected = [];
  const presentation = [];
  if (left.exitCode !== right.exitCode) {
    classify(left.id, "exitCode", gaps, blockers, expected);
  }
  for (const store of STORES) {
    if (left.stores[store] !== right.stores[store]) {
      classify(left.id, store, gaps, blockers, expected);
    }
  }
  return { blockers, expected, presentation };
}

export async function runDitl({ left, right, gapsPath = DEFAULT_GAPS }) {
  const gapsFile = JSON.parse(readFileSync(gapsPath, "utf8"));
  if (gapsFile.frozenBeforeRun !== true) {
    throw new Error("gap list must set frozenBeforeRun true before the run");
  }
  const executable = {
    left: realpathSync(left),
    right: realpathSync(right),
  };
  const blockers = [];
  if (executable.left === executable.right) {
    blockers.push({ checkpoint: "setup", store: "executable", rationale: "both lanes resolved to the same executable" });
  }
  const leftRun = captureLane(executable.left);
  const rightRun = captureLane(executable.right);
  const checkpoints = ["happy-path", "edit-edit"].map((id) => {
    const leftCheckpoint = leftRun.checkpoints.find((item) => item.id === id);
    const rightCheckpoint = rightRun.checkpoints.find((item) => item.id === id);
    const compared = comparePair(leftCheckpoint, rightCheckpoint, gapsFile.gaps);
    blockers.push(...compared.blockers);
    return {
      id,
      lanes: { left: leftCheckpoint, right: rightCheckpoint },
      expected: compared.expected,
    };
  });
  return {
    gapsFrozen: true,
    executable,
    checkpoints,
    blockers,
  };
}

function classify(checkpoint, store, gaps, blockers, expected) {
  const gap = gaps.find((item) => item.checkpoint === checkpoint && item.store === store);
  if (gap) {
    expected.push({ checkpoint, store, rationale: gap.rationale });
    return;
  }
  blockers.push({ checkpoint, store });
}

function captureLane(sdPath) {
  const root = join(tmpdir(), `soda-ditl-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2)}`);
  const home = join(root, "home");
  const repo = join(root, "repo");
  const gitConfig = join(home, "empty.gitconfig");
  mkdirSync(home, { recursive: true });
  mkdirSync(repo, { recursive: true });
  writeFileSync(gitConfig, "");
  const env = {
    ...process.env,
    HOME: home,
    USERPROFILE: home,
    GIT_CONFIG_GLOBAL: gitConfig,
    GIT_CONFIG_SYSTEM: gitConfig,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_TERMINAL_PROMPT: "0",
    LOCALAPPDATA: home,
    GIT_AUTHOR_NAME: "tester",
    GIT_AUTHOR_EMAIL: "t@t",
    GIT_AUTHOR_DATE: "2020-01-01T00:00:00Z",
    GIT_COMMITTER_NAME: "tester",
    GIT_COMMITTER_EMAIL: "t@t",
    GIT_COMMITTER_DATE: "2020-01-01T00:00:00Z",
  };
  run(repo, env, "git", ["init", "-b", "main"]);
  run(repo, env, "git", ["config", "user.name", "tester"]);
  run(repo, env, "git", ["config", "user.email", "t@t"]);
  run(repo, env, "git", ["config", "core.autocrlf", "false"]);
  writeFileSync(join(repo, "conf.txt"), "BASE\n");
  run(repo, env, "git", ["add", "conf.txt"]);
  run(repo, env, "git", ["commit", "-m", "seed"]);
  sd(repo, env, sdPath, ["init"]);
  writeFileSync(join(repo, "conf.txt"), "PINNED\n");
  sd(repo, env, sdPath, ["assign", "-c", "default", "conf.txt"]);
  sd(repo, env, sdPath, ["submit", "-d", "base"]);
  const happy = snapshot(repo, env, "happy-path", 0);
  sd(repo, env, sdPath, ["stream", "create", "left"]);
  writeFileSync(join(repo, "conf.txt"), "LEFT\n");
  sd(repo, env, sdPath, ["assign", "-c", "default", "conf.txt"]);
  sd(repo, env, sdPath, ["submit", "-d", "left"]);
  sd(repo, env, sdPath, ["stream", "switch", "default"]);
  sd(repo, env, sdPath, ["stream", "create", "right"]);
  writeFileSync(join(repo, "conf.txt"), "RIGHT\n");
  sd(repo, env, sdPath, ["assign", "-c", "default", "conf.txt"]);
  sd(repo, env, sdPath, ["submit", "-d", "right"]);
  const merge = sd(repo, env, sdPath, ["merge", "left"], true);
  const conflict = snapshot(repo, env, "edit-edit", merge.status ?? 1);
  return { checkpoints: [happy, conflict] };
}

function snapshot(repo, env, id, exitCode) {
  const worktree = findWorktree(repo);
  return {
    id,
    exitCode,
    stores: {
      conflicts: readStore(worktree, "conflicts.json"),
      transaction: readStore(worktree, "merge-transaction.json"),
      index: canonicalText(run(repo, env, "git", ["ls-files", "-u"]).stdout),
      markers: canonicalText(existsSync(join(repo, "conf.txt")) ? readFileSync(join(repo, "conf.txt"), "utf8") : "absent"),
    },
  };
}

function findWorktree(repo) {
  const root = join(repo, ".sd", "worktrees");
  const names = readdirSync(root);
  if (names.length !== 1) {
    throw new Error(`expected one worktree under ${root}, found ${names.join(",")}`);
  }
  return join(root, names[0]);
}

function readStore(worktree, name) {
  const path = join(worktree, name);
  if (!existsSync(path)) return "absent";
  return canonicalText(readFileSync(path, "utf8"));
}

function canonicalText(text) {
  return text
    .replaceAll("\r\n", "\n")
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi, "<ID>")
    .replace(/[0-9a-f]{7,40}/gi, "<HASH>")
    .replace(/\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z/g, "<TIME>");
}

function sd(repo, env, sdPath, args, allowFailure = false) {
  const result = run(repo, env, sdPath, args, allowFailure);
  if (!allowFailure && result.status !== 0) {
    throw new Error(`${sdPath} ${args.join(" ")} failed\n${result.stdout}\n${result.stderr}`);
  }
  return result;
}

function run(cwd, env, command, args, allowFailure = false) {
  const result = spawnSync(command, args, { cwd, env, encoding: "utf8", windowsHide: true });
  if (result.error) {
    throw new Error(`failed to start ${command}: ${result.error.message}`);
  }
  if (!allowFailure && result.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} failed\n${result.stdout}\n${result.stderr}`);
  }
  return result;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const left = readFlag("--left");
  const right = readFlag("--right");
  const gapsPath = readFlag("--gaps") ?? DEFAULT_GAPS;
  const report = await runDitl({ left, right, gapsPath });
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
  process.exit(report.blockers.length === 0 ? 0 : 1);
}

function readFlag(name) {
  const index = process.argv.indexOf(name);
  return index === -1 ? undefined : process.argv[index + 1];
}

