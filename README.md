# soda

> Agent-first version control for ordinary git repos. Drive the day-to-day loop
> through one binary, `sd`, with Source Depot-style **changelists**,
> **agent-ready JSON output**, a **divergence-unioning `sd pull`/`sd push`/`sd
> sync`**, and portable **DPK packs**.

`soda` ships a binary called **`sd`** that wraps git while keeping the target
workspace a normal git repo. Use `sd` for the normal loop — status, branch,
switch, diff, sync, submit — and drop to raw `git` only for the few workflows
outside soda's daily authoring surface. Output is **JSON-first and
schema-driven**, including visualizer-ready `sd diff` records with repo-relative
paths, change counts, format metadata, and chunk text. Pass `--text` for the
human-readable form.

What soda adds on top of git:

- **Changelists (CLs)** — a CL is a *named level of a multi-level git stage*.
  Where git has one staging area (the index), soda has N named, stackable
  stages over the working tree. An agent can keep each step of its work in its
  own CL, then revert, pack, shelve, or submit that step independently.
- **`sd pull` / `sd push` / `sd sync`** — a divergence reconciler that removes
  git push/pull friction on shared branches. `sd pull` reconciles inbound and
  fast-forwards the workspace, `sd push` publishes, and `sd sync` does both. All
  union append-only / disjoint-path divergence, aborting loudly only on a true
  same-path conflict.
- **DPK packs** — pack a CL into a portable `.dpk` archive to back it up,
  rewind to it, ship it to another machine, or replay it later. Packs live
  outside the branch, so abandoning or replaying an approach never rewrites
  git history. The `.dpk` format stays byte-compatible with real Source Depot
  SDPack archives.

`soda` is an independent project. It is **not** derived from, built on, or
distributing any Microsoft-owned source. It is a clean-room implementation
written from scratch in TypeScript and released under MIT. The working tree is
a normal git repo you can also drive with `git`, VS Code, or any other git
client.

The **core scenarios** soda must always serve — multi-changelist editing,
reconcile under pending work, the branchless daily loop, and stream → PR
iteration — are enshrined as the project's north star in
[`docs/SCENARIOS.md`](./docs/SCENARIOS.md).

## Why

Git is friction-heavy for the way coding agents actually work: a long series
of small, revisable steps, often across machines, often appending to shared
files. `soda` removes that friction without forking git:

- **A CL per step** keeps each agent turn isolated and individually
  revertible, instead of one mutable index or a pile of provisional commits.
- **Pack-per-step** gives cheap, portable, rewindable checkpoints that never
  touch git history.
- **`sd sync`** turns the false-conflict push/pull dance on shared
  append-only state into a single reconciling command (use `sd pull` for the
  inbound half, `sd push` for the publish half).

If you also happen to remember `sd opened` from Source Depot, that muscle
memory still works.

## Quick start

```bash
git clone <this repo> ~/repos/soda
cd ~/repos/soda
npm install
npm run build
npm link           # makes `sd` available on PATH
```

Then in any git repo:

```bash
cd ~/repos/my-git-project
sd status
# edit src/foo.ts in your editor — soda auto-discovers the change
sd opened
sd submit -d "fix foo"
sd changes -m 5
```

Output is JSON by default (agentic-first). Add `--text` for the
human-readable form or `-ztag` for the legacy tagged form.

Requires Node 22+ and git on PATH.

### Agentic quick start

Driving `soda` from a coding agent (Copilot CLI, Claude Code, …)? Snapshot
every step as a portable pack and submit once at the end:

```bash
STEPS=~/.sd/steps/myproject   # snapshots live under soda's home, not the repo
mkdir -p "$STEPS"
# edit files for a step (soda auto-discovers them into the default CL)
sd pack default -o "$STEPS/01-first-step.dpk"
# edit files for the next step
sd pack default -o "$STEPS/02-next-step.dpk"
# rewind to an earlier step at any time
sd revert -a && sd apply -f "$STEPS/01-first-step.dpk"
# land the finished work as one commit
sd submit -d "what the change does"
```

See [`docs/AGENTIC.md`](./docs/AGENTIC.md) for the full pack-per-step
workflow, including replay across machines and `sd sync`.

## Command surface

Opened-files surface. soda has no mark-for-edit step: edit, add, or delete
files normally and the change auto-tracks into the `default` changelist.

| Command | What it does |
| --- | --- |
| `sd opened` | Lists opened files grouped by pending changelist (each CL header followed by its files). Absorbs the old `sd pending`. |
| `sd reopen -c <cl> <files...>` | Move opened files between pending CLs (auto-creates the target). Globs (`*.ts`, `dir/...`) match against opened files. |
| `sd chunk -c <cl> <file>:<a>-<b>` | Assign a file's changed lines to a changelist so one dirty file splits across several CLs. `-d` returns the chunk to default. |
| `sd chunks [<file>]` | List the per-chunk ownership of opened text files (worktree range, HEAD anchor, owning CL) as JSON. The structured read paired with `sd chunk`. |
| `sd revert <path>` | Reverts an open file (drops it from any pending CL). |
| `sd diff [<path>]` | Diffs opened files against their have-revision (HEAD). |
| `sd submit [-d <desc>] [-c <cl>]` | Builds a git commit from a pending CL and advances HEAD via CAS. |

Git daily loop:

| Command | What it does |
| --- | --- |
| `sd status` | Unified working-tree view: branch, upstream ahead/behind, and opened files grouped by CL. |
| `sd branch [<name>] [-d <name>]` | List, create, or delete branches. |
| `sd switch <name> [-c]` | Switch branches (`-c` creates the branch first). |
| `sd stream [<name>]` | List streams, or create/switch a hidden line of work (branchless; see [`docs/STREAMS.md`](./docs/STREAMS.md)). |

Changelist / workspace surface:

| Command | What it does |
| --- | --- |
| `sd sync [<rev>]` | Reconcile inbound and publish (pull + push) in one step. Bare-form unions append-only / disjoint-path divergence, fast-forwards the workspace, and publishes via a fast-forward CAS. Also supports `@<cl>`, `@<date>`, `<path>@<cl>` revspec checkouts. |
| `sd pull [-r <remote>] [-n] [-f]` | The inbound half of sync: reconcile and fast-forward the workspace without publishing. Reports local commits for `sd push` to land. |
| `sd push [-r <remote>] [-n]` | The publish half: a plain fast-forward push. Fails loudly when the upstream has advanced, telling you to run `sd pull` or `sd sync` first. |
| `sd change [<name>] [-d <cl>]` | Create a named pending CL (`sd change <name>`) or delete one (`-d`). The name is the CL's identity; its description is the commit message, set at submit. |
| `sd files <pattern>[@<rev>]` | Lists tracked files matching a glob (`...`, `*`, `?`). `@<rev>` lists the tree at any revision instead of HEAD. |
| `sd print <path>[@<rev>]` | Prints file contents; `@<rev>` reads any git revision, bare form reads HEAD. |
| `sd describe <cl>` | Shows the full description and file list of a CL. |
| `sd changes [-m <n>] [-u <user>]` | Lists submitted CLs, identified by full commit sha (linear history). Pending CLs are shown by `sd opened`. |
| `sd log` | Smartlog: your streams and their unpushed stacks (see [`docs/STREAMS.md`](./docs/STREAMS.md)). |
| `sd filelog <path>` | Per-file revision history. |
| `sd shelve [-c <cl>] [-d]` | Backs a pending CL up to a sidecar DPK archive under `~/.sd/` (non-destructive; never touches git stash). `-d` deletes the shelf. |
| `sd unshelve -s <cl>` | Restores a previously shelved CL into the workspace. |
| `sd undo <cl>` | Reverts a submitted CL via `git revert` and opens the result. |
| `sd label <name>` / `sd labels` / `sd label -o <name>` | Map labels to git tags. |
| `sd help [<command>]` | Help text. |

DPK pack / apply:

| Command | What it does |
| --- | --- |
| `sd pack <cl> -o <out.dpk>` | Builds a binary-compatible `.dpk` archive of a pending or submitted CL. |
| `sd apply [-f] [-c <cl>] <file.dpk>` | Applies a `.dpk` into a pending CL (new by default, named via `-c`). |

The DPK format is validated against 5598 real SDPack archives (100% parse rate,
edit/add/delete actions interop end-to-end). See `docs/PACK-FORMAT.md` for the
clean-room spec.

Run `sd schema` for a machine-readable catalog of every command, flag, and
output shape.

The `sd diff` / `sd chunks` JSON contract and the chunk reassignment model — the
blueprint for a visual diff layer — are documented in [`docs/DIFF.md`](./docs/DIFF.md).

Coming from git? [`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md) maps each git
workflow to its `sd` form, marks how complete the coverage is, and lists the few
commands you still run with raw `git`.

## Agentic workflow: a changelist per step

`soda` is built to remove git friction when a coding agent makes a long
series of small, revisable changes. The model: **snapshot every step as a
portable `.dpk` pack, and submit once at the end.** Each pack is a
rewindable, portable restore point that lives outside the branch, so
abandoning or replaying an approach never rewrites git history.

```bash
STEPS=~/.sd/steps/myproject                 # snapshots live under soda's home
mkdir -p "$STEPS"
sd pack default -o "$STEPS/01-step.dpk"      # snapshot a step
sd revert -a && sd apply -f "$STEPS/01-step.dpk"   # rewind to it later
sd sync                                      # reconcile a shared branch
sd submit -d "what the change does"          # land it as one commit
```

The full workflow — cumulative-snapshot semantics, cross-machine replay,
`sd sync` for shared append-only state, and an isolated-steps variant — is
documented in [`docs/AGENTIC.md`](./docs/AGENTIC.md).

## Sidecar storage

Everything `soda` needs that git cannot express lives in a `.sd/` directory at
the repo root, a sibling of `.git`:

```
<repo>/.sd/
  meta.json              # clonePrefix, originUrl, firstCommitSha, timestamps
  cl-counter             # monotonically incrementing pending CL number
  shelves/<cl>.dpk      # DPK archive per shelved CL (no git stash, no refs)
  worktrees/<wt>/
    pending.json         # named pending CLs (default + numbered)
    state.json           # lastKnownHEAD for D8 lazy reconciliation
    scratch.idx          # GIT_INDEX_FILE used during submit; never reused
```

`.sd/` lives next to the **common** `.git`, so every linked worktree shares one
`.sd` while keeping its own per-worktree state under `worktrees/<wt>/`. soda
adds `/.sd/` to `.git/info/exclude` on first run — per-clone and uncommitted, so
it never shows up as untracked and never touches the shared `.gitignore`.

The git history itself is untouched: soda adds exactly one ignored `.sd/`
directory and writes no commits, trailers, or hooks. Run `git` against the repo
and it behaves exactly the way it always has. (Caveat: `git clean -fdx` / `-X`
removes ignored files and would delete `.sd/`; plain `git clean -fd` is safe.)

## Drift handling (D8)

`soda` does not own the git ref. The user (or VS Code, or any other tool) can
move HEAD at any time without telling `soda`. Every `sd` invocation does a
**cheap** check: read `.git/HEAD` directly off disk, compare to
`state.lastKnownHEAD`. If equal, no work. If different, run lazy
reconciliation against the new HEAD and update `state.lastKnownHEAD` in place.
Cost in the common case (nothing moved) is one file read.

Reconciliation is silent on benign fast-forward advances. The sidecar is
auto-refreshed and opened files keep applying. A drift warning is written to
stderr only when HEAD did something risky: rewound to an earlier commit,
jumped sideways onto a divergent branch, or went unborn. Those are the
states where pending edits could land on the wrong line of history, so
they get a one-line `soda:` notice that tells the user what changed and
to review with `sd opened` before submitting.

## Conventions

- **Lean deps.** Runtime: `commander`, `chalk`, `zod`, `simple-git`,
  `proper-lockfile`. Adding a runtime dep needs a clear reason.
- **No env var reads in product code.** `process.env` reads are restricted
  to subprocess spawn options (e.g. `GIT_INDEX_FILE` for git plumbing).
- **Registry first.** `src/registry.ts` is the source of truth for `schema`,
  docs, help examples, and generated skill prompts.
- **`schema` ships in v0.1.0** so agents can discover the command surface
  without scraping help text.
- **JSON by default.** Non-interactive commands emit a JSON envelope; `--text`
  and `-ztag` opt into human / legacy output. Every command, flag, and output
  shape is described by `sd schema`.

## Development

```bash
npm run build               # eslint + tsc
npm run lint                # type-check (src + test)
npm test                    # all tests
npm run test:unit           # unit only
npm run test:integration    # integration only (spawns real git)
npm run clean               # remove dist/
```

CI runs on Ubuntu + Windows via GitHub Actions
(`.github/workflows/ci.yml`).

## Project structure

```
src/
  cli.ts                # Entry point: preprocessor + commander wiring
  registry.ts           # Command catalog for schema/docs/skill parity
  context.ts            # Per-invocation context: findRepo, reconcile
  runtime.ts            # runCommand wrapper, formatters, exit codes
  errors.ts             # SodaError + factory functions
  domain/               # depotPath, ResultSet, types
  grammar/preprocess.ts # SD argv normalization (globals, short flags)
  formatters/           # text / ztag / json (marshal deferred)
  git/                  # head, plumbing, refs (CAS update-ref)
  reconcile/            # D8 lazy reconciliation
  sidecar/              # paths, repoMeta, pending, shelves, locks
  commands/             # one file per `sd` command
test/
  run.mjs               # HOME-sandboxed cross-platform test runner
  unit/                 # pure-logic tests (no git)
  integration/          # spawns real git + real sd binary
```

## Roadmap

See [`ROADMAP.md`](./ROADMAP.md) for the full feature matrix (what is
implemented today, what is not yet, and why). For the inverse view — each git
workflow mapped to its `sd` form with a coverage status — see
[`docs/GIT-COVERAGE.md`](./docs/GIT-COVERAGE.md).

## License

MIT
