# soda

> A `sd`-style CLI emulator for git, **inspired by** the classic Source Depot
> command surface used at Microsoft in the 2000s.

`soda` ships a binary called **`sd`** whose command surface, flags, exit
codes, and stdout/stderr formats are intended to feel like the Source Depot
client that many of us spent a decade typing into. Under the hood it
translates every command into git plumbing against the repo in the current
working directory. State that has no git equivalent (named pending
changelists, shelves, the SD-style change number map, etc.) lives in a
sidecar under `~/.sd/`, so the git repo itself is never modified by sd in
ways git cannot account for.

`soda` is an independent project. It is **not** derived from, built on, or
distributing any Microsoft-owned source. It is a clean-room re-creation of
the documented public command shape ("`sd edit`, `sd opened`, `sd submit`,
`sd revert`, …") on top of git, written from scratch in TypeScript and
released under MIT.

The point: any tool, script, or muscle memory that drove an `sd`-style CLI
keeps working, even though the working tree is a normal git repo you can
also drive with `git` (or VS Code, or any other git client).

## Why

The Source Depot command surface — short verbs, numbered changelists,
opened-files model, shelve/unshelve — is a remarkably well-shaped CLI, and a
lot of useful wrapper tooling was written against it. `soda` lets those
habits and that tooling style live on top of git, without forking either
world. If you remember `sd opened` and miss it, this is for you.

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
sd info
sd edit src/foo.ts
sd opened
sd submit -d "fix foo"
sd changes -m 5
```

Requires Node 22+ and git on PATH.

## Command surface

Opened-files surface:

| Command | What it does |
| --- | --- |
| `sd info` | Identifies workspace, current change, depot root, HEAD. |
| `sd where <path>` | Maps a local path to its depot path (and vice versa). |
| `sd edit <path>` | Opens a file for edit (records intent; no chmod games). |
| `sd add <path>` | Opens a new file for add. |
| `sd delete <path>` | Opens a file for delete. |
| `sd opened` | Lists files open in the current workspace. |
| `sd reopen -c <cl> <files...>` | Move opened files between pending CLs. |
| `sd revert <path>` | Reverts an open file (drops it from any pending CL). |
| `sd diff [<path>]` | Diffs opened files against the depot version. |
| `sd submit [-d <desc>] [-c <cl>]` | Builds a git commit from a pending CL and advances HEAD via CAS. |

Changelist / workspace surface:

| Command | What it does |
| --- | --- |
| `sd sync [<rev>]` | `git pull` / `git checkout` equivalent. Supports `@<cl>`, `@<date>`, `<path>@<cl>` revspecs. |
| `sd change [-d <cl>] [-o] [-i]` | Create, dump (`-o`), edit-via-form (`-i`), or delete (`-d`) a pending CL. |
| `sd fstat [-Ro] <path>` | File metadata in SD's `fstat` shape (text/ztag/json). |
| `sd files <pattern>` | Lists depot files matching SD-style glob (`...`, `*`, `?`). |
| `sd have [<path>]` | Reports the synced revision for files. |
| `sd print [<rev>] <path>` | Prints file contents at a revision. |
| `sd describe <cl>` | Shows the full description and file list of a CL. |
| `sd changes [-m <n>] [-u <user>] [-s pending\|submitted]` | Lists historical or pending CLs. |
| `sd pending` | Lists pending CLs in this workspace. |
| `sd filelog <path>` | Per-file revision history. |
| `sd shelve [-c <cl>]` | Shelves the contents of a pending CL (plain file copies under `~/.sd/`). |
| `sd unshelve -s <cl>` | Restores a previously shelved CL into the workspace. |
| `sd undo <cl>` | Reverts a submitted CL via `git revert` and opens the result. |
| `sd label <name>` / `sd labels` / `sd label -o <name>` | Map SD labels to git tags. |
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

## Sidecar storage

Everything `soda` needs that git cannot express lives under `~/.sd/`:

```
~/.sd/
  config.json
  repos/
    <sha1-of-realpath>/
      meta.json            # repoId, originUrl, bootstrappedAt, firstCommitSha
      cl-counter           # monotonically incrementing CL number
      revmap.json          # CL number <-> git sha bidirectional map
      shelves/<cl>/        # plain file copies (no git stash, no refs/sd/*)
      worktrees/<wt>/
        pending.json       # named pending CLs (default + numbered)
        state.json         # lastKnownHEAD for D8 lazy reconciliation
        scratch.idx        # GIT_INDEX_FILE used during submit; never reused
```

The git repo itself is untouched. No new refs, no new files, no commit
trailers, no hooks. Run `git` against the repo and it behaves exactly the
way it always has.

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
- **`--json` and `-ztag` everywhere** for machine-readable output, matching
  Source Depot's global flag set.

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
  sidecar/              # paths, repoMeta, pending, shelves, locks, revmap
  commands/             # one file per `sd` command
test/
  run.mjs               # HOME-sandboxed cross-platform test runner
  unit/                 # pure-logic tests (no git)
  integration/          # spawns real git + real sd binary
```

## Roadmap

See [`ROADMAP.md`](./ROADMAP.md) for the full feature matrix (what is
implemented today, what is not yet, and why).

## License

MIT
