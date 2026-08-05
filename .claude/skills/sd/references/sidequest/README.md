# Sidequest workflows

Use these references when sidequest work needs an isolated worktree or a
published sidequest must stay bound while reconciling its PR target through `sd`.

- [Start a sidequest](start.md)
- [Finish a sidequest](finish.md)
- [Pull a PR target into a bound sidequest](target-pull.md)
- Ordinary `sd sync` on a bound sidequest pulls and pushes only its bound source
  branch. If it conflicts, `sd continue` finalizes and publishes that branch;
  do not run sync again. Target pull remains explicit and separate from sync.
- Explicit push target syntax is `sd push <branch> --target <target>`.
  Explicit target metadata supplies target provenance; the repository-default
  target is the fallback when it is unavailable.
- A target-contained update is permitted only when fast-forward and may produce
  an empty review because the target changes are already contained.
- Published sidequests use close or abandon rather than local finish.
- Review and inspect finished sidequests with `sd sidequest finish <name> --dry-run`, `sd sidequest history`, `sd sidequest review <name>`, and `sd sidequest inspect <mergeCommit|name>`.
