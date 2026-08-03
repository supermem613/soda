export function verbOf(argv) {
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "-c") {
      i += 1;
      continue;
    }
    if (!argv[i].startsWith("-")) {
      return argv[i];
    }
  }
  return "unknown";
}

export const CONSTRUCTIVE_VERBS = new Set([
  "init", "clone", "config", "add", "commit", "branch", "checkout", "remote",
  "update-ref", "update-index", "read-tree", "write-tree", "commit-tree",
  "symbolic-ref", "reset", "merge", "revert", "mktree", "tag", "worktree",
  "sparse-checkout", "fetch", "push", "hash-object",
]);
