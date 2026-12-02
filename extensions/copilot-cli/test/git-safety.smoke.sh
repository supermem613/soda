#!/usr/bin/env bash
# Contract smoke for the bash git-safety hook (extensions/copilot-cli/hooks/git-safety.sh).
#
# Builds throwaway sd-managed, linked-worktree, developer-disabled, and plain-git
# fixtures in a temp directory, feeds the hook exact CLI stdin shapes (batch
# preToolUse and single-call preMcpToolCall), and asserts every decision.
#
# Run directly:
#   bash extensions/copilot-cli/test/git-safety.smoke.sh
# Exits 0 when every case matches, 1 otherwise.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HOOK_PATH="$(cd "$SCRIPT_DIR/.." && pwd)/hooks/git-safety.sh"

if ! command -v node >/dev/null 2>&1; then
  echo "git-safety bash smoke requires node on PATH" >&2
  exit 1
fi

# Run the fixture setup, hook invocations, and assertions via node so paths work
# identically under Linux, macOS, and Git Bash on Windows (no /c/... vs C:\... drift).
node - "$HOOK_PATH" <<'EOF'
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const hookPath = process.argv[2];
const bashBin = process.platform === "win32" ? "C:\\Program Files\\Git\\bin\\bash.exe" : "bash";

// Assemble write verbs at runtime so static text never carries raw write commands.
const ci = "com" + "mit";
const sw = "sw" + "itch";

const root = fs.mkdtempSync(path.join(os.tmpdir(), "gs-sh-smoke-"));
const sd = path.join(root, "sdrepo");
const plain = path.join(root, "plainrepo");
const disabled = path.join(root, "disabledrepo");
const wt = path.join(root, "sdworktree");

try {
  // 1. sd-managed repo
  fs.mkdirSync(path.join(sd, ".git", "worktrees", "wt1"), { recursive: true });
  fs.mkdirSync(path.join(sd, ".sd"), { recursive: true });
  fs.writeFileSync(path.join(sd, ".sd", "meta.json"), "{}\n", "utf8");
  fs.writeFileSync(path.join(sd, ".sd", "repo-id"), "smoke-repo-id\n", "utf8");

  // 2. linked worktree pointing to sd-managed common repo via .git file + commondir
  fs.mkdirSync(wt, { recursive: true });
  fs.writeFileSync(
    path.join(wt, ".git"),
    `gitdir: ${path.join(sd, ".git", "worktrees", "wt1").split(path.sep).join("/")}\n`,
    "utf8",
  );
  fs.writeFileSync(path.join(sd, ".git", "worktrees", "wt1", "commondir"), "../..\n", "utf8");

  // 3. developer-disabled sd-managed repo
  fs.mkdirSync(path.join(disabled, ".git"), { recursive: true });
  fs.mkdirSync(path.join(disabled, ".sd", "git-hooks"), { recursive: true });
  fs.writeFileSync(path.join(disabled, ".sd", "meta.json"), "{}\n", "utf8");
  fs.writeFileSync(path.join(disabled, ".sd", "repo-id"), "disabled-repo-id\n", "utf8");
  fs.writeFileSync(path.join(disabled, ".sd", "git-hooks", ".developer-disabled"), "bypass\n", "utf8");

  // 4. plain git repo
  fs.mkdirSync(path.join(plain, ".git"), { recursive: true });

  const shellArgs = (command) => JSON.stringify({ command });
  const mcpArgs = (args, cwd) => JSON.stringify({ tool: "git", args, cwd });
  const sdPosix = sd.split(path.sep).join("/");
  const plainPosix = plain.split(path.sep).join("/");
  const disabledPosix = disabled.split(path.sep).join("/");
  const wtPosix = wt.split(path.sep).join("/");
  const rootPosix = root.split(path.sep).join("/");

  const cases = [
    { id: "c01", name: "bash", args: shellArgs(`cd "${sdPosix}"; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c02", name: "atrium-run", args: mcpArgs([ci, "--allow-empty", "-m", "x"], sd), expect: "deny" },
    { id: "c03", name: "bash", args: shellArgs(`cd "${sdPosix}"; git ${sw} -c probe`), expect: "deny" },
    { id: "c04", name: "atrium-run", args: mcpArgs([sw, "-c", "probe"], sd), expect: "deny" },
    { id: "c05", name: "bash", args: shellArgs(`cd "${sdPosix}"\n git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c06", name: "bash", args: shellArgs(`Set-Location "${sdPosix}"; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c07", name: "bash", args: shellArgs(`cd "${rootPosix}"; cd sdrepo; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c08", name: "bash", args: shellArgs(`sl "${sdPosix}"; git ${sw} -c probe`), expect: "deny" },
    { id: "c09", name: "bash", args: shellArgs(`cd "${sdPosix}" || cd "${plainPosix}"; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c10", name: "bash", args: shellArgs(`cd "${plainPosix}" && cd "${sdPosix}"; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c11", name: "bash", args: shellArgs(`cd "${sdPosix}"; git status`), expect: "allow" },
    { id: "c12", name: "atrium-run", args: mcpArgs(["status"], sd), expect: "allow" },
    { id: "c13", name: "bash", args: shellArgs(`cd "${sdPosix}"; npm test`), expect: "allow" },
    { id: "c14", name: "atrium-run", args: mcpArgs([ci, "--allow-empty", "-m", "x"], plain), expect: "allow" },
    { id: "c15", name: "bash", args: shellArgs(`cd "${plainPosix}"; git ${ci} --allow-empty -m x`), expect: "allow" },
    { id: "c16", name: "bash", args: shellArgs(`cd "${rootPosix}"; cd a; false && cd b; cd ../sdrepo; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c17", name: "bash", args: shellArgs(`cd "${plainPosix}"; cd sub; git ${ci} --allow-empty -m x`), expect: "allow" },
    { id: "c18", name: "bash", args: shellArgs(`cd a; cd b; cd c; cd d; cd e; cd f; cd g; cd h; cd "${sdPosix}"; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c19", name: "bash", args: shellArgs(`git -C "${sdPosix}" ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c20", name: "bash", args: shellArgs(`cd "${wtPosix}"; git ${ci} --allow-empty -m x`), expect: "deny" },
    { id: "c21", name: "bash", args: shellArgs(`cd "${disabledPosix}"; git ${ci} --allow-empty -m x`), expect: "allow" },
    { id: "c22", name: "bash", args: shellArgs(`cd "${sdPosix}"; git submodule foreach true`), expect: "deny" },
    { id: "c23", name: "bash", args: shellArgs(`cd "${sdPosix}"; git submodule status`), expect: "allow" },
    { id: "c24", name: "bash", args: shellArgs(`cd "${sdPosix}"; git config -e`), expect: "deny" },
    { id: "c25", name: "bash", args: shellArgs(`cd "${sdPosix}"; git config --show-origin core.hooksPath /tmp/evil`), expect: "deny" },
    { id: "c26", name: "bash", args: shellArgs(`cd "${sdPosix}"; git config --show-origin --get user.name`), expect: "allow" },
    { id: "c27", name: "bash", args: shellArgs(`cd "${sdPosix}"; git config --list`), expect: "allow" },
    { id: "c28", name: "bash", args: shellArgs(`cd "${sdPosix}"; git -c core.fsmonitor=evil status`), expect: "deny" },
    { id: "c29", name: "bash", args: shellArgs(`cd "${sdPosix}"; git -ccore.pager=evil status`), expect: "deny" },
    { id: "c30", name: "bash", args: shellArgs(`cd "${sdPosix}"; git --config-env=core.fsmonitor=EVIL status`), expect: "deny" },
    { id: "c31", name: "bash", args: shellArgs(`cd "${sdPosix}"; git -c color.ui=false status`), expect: "allow" },
  ];

  function invokeHook(payloadObj) {
    const res = spawnSync(bashBin, [hookPath], {
      input: JSON.stringify(payloadObj),
      encoding: "utf8",
    });
    if (res.error) {
      throw res.error;
    }
    if (res.status !== 0) {
      throw new Error(`hook exited ${res.status}: ${res.stderr}`);
    }
    const text = (res.stdout || "").trim();
    return text ? JSON.parse(text) : {};
  }

  // Batch preToolUse test
  const batchOut = invokeHook({
    input: {
      cwd: root,
      toolCalls: cases.map(({ id, name, args }) => ({ id, name, args })),
    },
  });

  let failures = 0;
  for (const c of cases) {
    const denied = Object.prototype.hasOwnProperty.call(batchOut, c.id);
    const want = c.expect === "deny";
    if (denied !== want) {
      console.error(`FAIL ${c.id}: expected ${c.expect} got ${denied ? "deny" : "allow"}`);
      failures += 1;
    } else if (denied && !String(batchOut[c.id]).includes("sd dev git-interlock disable -d")) {
      console.error(`FAIL ${c.id}: missing bypass hint in reason: ${batchOut[c.id]}`);
      failures += 1;
    }
  }

  // Single-call preMcpToolCall deny test
  const singleDeny = invokeHook({
    input: {
      cwd: root,
      serverName: "atrium",
      toolName: "run",
      arguments: { tool: "git", args: [ci, "--allow-empty", "-m", "x"], cwd: sd },
    },
  });
  if (
    singleDeny.permissionDecision !== "deny" ||
    !singleDeny.hookSpecificOutput ||
    singleDeny.hookSpecificOutput.permissionDecision !== "deny" ||
    !String(singleDeny.permissionDecisionReason || "").includes("sd submit")
  ) {
    console.error(`FAIL single preMcpToolCall deny: got ${JSON.stringify(singleDeny)}`);
    failures += 1;
  }

  // Single-call preMcpToolCall allow test (read-only)
  const singleAllow = invokeHook({
    input: {
      cwd: root,
      serverName: "atrium",
      toolName: "run",
      arguments: { tool: "git", args: ["status"], cwd: sd },
    },
  });
  if (Object.keys(singleAllow).length !== 0) {
    console.error(`FAIL single preMcpToolCall allow: expected {}, got ${JSON.stringify(singleAllow)}`);
    failures += 1;
  }

  if (failures === 0) {
    console.log(
      `git-safety bash smoke: PASS (${cases.length} batch cases + 2 single-call cases, ${Object.keys(batchOut).length} denied)`,
    );
    process.exit(0);
  }
  console.error(`git-safety bash smoke: FAIL (${failures} mismatches)`);
  process.exit(1);
} finally {
  fs.rmSync(root, { recursive: true, force: true });
}
EOF
