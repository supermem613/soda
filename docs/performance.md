# Performance breakdown

soda has a universal, opt-in performance breakdown that works for **every** `sd`
command, not just `sd vdiff`. It is off by default and adds zero overhead when
disabled: the off path costs one repo-root filesystem walk plus one `existsSync`
of the toggle marker, and never spawns a git subprocess.

Large-repo sidequests can be started sparsely to avoid materializing the full worktree; that lowers checkout cost. Full sidequest checkouts still use capped parallel checkout config so checkout work stays bounded.

## Coverage classification

### Manifest-executed contracts

The basic Git contract cards execute through `runGitManifestContract` using the
reviewed manifest ids `basic-minimal`, `basic-blame`, `basic-conflict`,
`basic-exec-bit`, `basic-merge-revert`, `basic-phantom`, `basic-side-effect`,
`basic-staged-diff`, and `basic-status-tracked-file`. Each migration is checked
against its frozen recording with `verify-contract-pilot-parity`, and the full
contract lane remains gated by `contract-lane-gate` at 903 parent Git calls.

Filter-coupled contracts are split rather than deleted. A minimal contract card
keeps the real-git boundary assertion, and the sd lifecycle moves to a
MemoryPal component test constructed with
`new TestRepo({ gitConfig: { "core.autocrlf": "true" } })`. The moved scenario
asserts the same observable bytes, so coverage is relocated and never traded.

The current split cases are:

- `test/contracts/materialize/materialize-eol.test.ts` keeps the real-git
  autocrlf checkout boundary through sd revert; the sd merge --abort worktree-form
  scenario now lives in `test/component/materialize-eol-worktree-form.test.ts`.
- `test/contracts/materialize/pack-facet-form.test.ts` keeps the packed-facet
  recipient CRLF checkout-form boundary through a real pack and apply; the
  chunk-scoped pack round trip now lives in
  `test/component/pack-facet-worktree-form.test.ts`.
- `test/contracts/reconcile/carry-worktree-form.test.ts` keeps the real-git
  clean/smudge inversion card for carry bytes; the sd carry lifecycle now lives
  in `test/component/carry-worktree-form-eol.test.ts`.
- `test/contracts/materialize/head-worktree-form.test.ts` keeps the real-git
  clean/smudge inversion card for head materialization bytes; the sd head
  lifecycle now lives in `test/component/head-worktree-form-eol.test.ts`.

## Coverage status

The current coverage model relocates sd lifecycle scenarios to component tests
and leaves only the real-git filter card in the contract. The sd merge --abort
worktree-form scenario is held by
`test/component/materialize-eol-worktree-form.test.ts`; the chunk-scoped pack
round trip is held by `test/component/pack-facet-worktree-form.test.ts`; the
carry worktree-form lifecycle is held by
`test/component/carry-worktree-form-eol.test.ts`; and the head worktree-form
lifecycle is held by `test/component/head-worktree-form-eol.test.ts`.

The residual cards remain on real git because they still prove git behaviours that
MemoryPal does not model as a separate implementation:

- `test/contracts/materialize/materialize-eol.test.ts` keeps the autocrlf
  checkout boundary through sd revert.
- `test/contracts/materialize/pack-facet-form.test.ts` keeps the packed-facet
  recipient CRLF checkout-form boundary through a real pack and apply.
- `test/contracts/reconcile/carry-worktree-form.test.ts` keeps git's
  clean/smudge inversion for a CRLF carry worktree form.
- `test/contracts/materialize/head-worktree-form.test.ts` keeps git's
  clean/smudge inversion for a CRLF head worktree form.

The same single-file serial command measured the split contracts by
`gitSpawns`: `test/contracts/reconcile/carry-worktree-form.test.ts` moved from
68 to 7, and `test/contracts/materialize/head-worktree-form.test.ts` moved from
81 to 7. `gitSpawns` is the metric, not wall time, because identical full runs
on this machine varied by 53 percent.

Those two figures were originally recorded as 68 to 0 and 81 to 0. That was a
measurement artifact, not the result. Until 2026-07-31 `runnerGitSpawnCount`
counted only git routed through the installed backend, so the direct
`execFileSync("git", ...)` calls a card makes through `RealSdRepo.git` were
invisible and a residual card could report 0 while still starting real git. The
counter now records every git process a test file starts, fixture-owned calls
included, so a residual card's number is its true process cost. The split is
still the win it was claimed to be: the same single-file serial command went
from 21.4s to 0.8s for the carry card, because what the split removed was the sd
lifecycle behind those spawns.

`test/contracts/materialize/finish-blob-guarantee.test.ts` stays classified as an
`INTENTIONAL_BOUNDARY` card. The ledger reason records that under
`core.autocrlf=true` it pins soda's finish cleanliness gate (`pathEqualsHead`)
against real git's own clean/smudge/eol filter implementation and real blob
identity.

The budget is tracked in `gitSpawns` from the runner JSON report rather than
wall time, because identical full runs on this machine varied by 53 percent. A
spawn is every git process a test file starts, whether soda asked for it or the
fixture spawned it directly. The enforced lane ceiling is
`contracts.laneSpawnBaseline` in `test/perf-budgets.json` plus the sum of every
`contracts.ceilingRaises` entry. The baseline is currently `874`. It only ever
ratchets down, and must be re-measured over the whole lane rather than copied,
because migration slices can land in any order.

That baseline was `683` under the old unit. It moved to 946 on 2026-07-31
because the counter started seeing fixture-owned git, not because any contract
grew: 263 real processes per full run had simply been invisible, so the lane was
under-reported by 38 percent. It then ratcheted down to `914`, `884`, and `874`,
as real spawns were removed. Every per-file `spawnWaivers` number was
re-measured in the same change for the same reason. One class of process is
still uncounted, and deliberately so: a test that launches the sd CLI as a child
process pays for the git that child spawns, but that happens in another process
and cannot be observed from the runner.

The lane grows only by appending a `ceilingRaises` entry carrying `spawns`,
`date`, `reason`, and `approver`. That exists because a baseline that is pinned
to the freshly measured total and may never rise leaves exactly zero headroom,
which blocks not just careless additions but every justified one too. Requiring
a written, attributable line item keeps a deliberate addition possible while
still making silent accretion impossible, since the cost and its justification
land in the same diff.

Per-group caps are declared in `test/contracts/builder-groups.json` as
`spawnCap` and `unattributedCap`, and are enforced by
`node scripts/contract-lane-gate.mjs --max <n> --group <name> --report <path>`.
Both caps only ever ratchet down to a freshly measured total.

A fixture builder owns the canonical ROOT: init, isolated environment, identity,
and the autocrlf variant. Per-test CONTENT files stay caller-owned. For example,
`test/contracts/materialize/materialize-eol.test.ts` commits `f.txt` with
literal CRLF bytes because git's EOL filter behaviour is the contract under
test; forcing builder-owned naming or content there would change what is
asserted.

Canonical roots are built once per test-file worker and copied thereafter.
`run.mjs` runs each test file in its own Worker, so a module-scoped cache is
scoped to one test file, and per-file spawn attribution stays deterministic. A
wider cache would make per-file counts depend on scheduling order.

`EXPECTED_DEFERRED` is 9, and its target is 0. The remaining `KNOWN_DEFERRED`
contracts are `test/contracts/revert/apply-revert-haverev.test.ts`,
`test/contracts/diff/batched-attribution.test.ts`,
`test/contracts/revert/haverev-recorded-forms.test.ts`,
`test/contracts/revert/large-blob-restore-contract.test.ts`,
`test/contracts/vdiff/vdiff-nonblocking-subprocess.test.ts`,
`test/contracts/revert/case-collision.test.ts`,
`test/contracts/git/lifecycle-hook-checkout-boundary.test.ts`,
`test/contracts/reconcile/lifecycle-hook-boundary.test.ts`, and
`test/contracts/reconcile/lifecycle-hook-config-journal.test.ts`.

## Explicit subprocess rationale

The active coverage model keeps the default path in contract cards and MemoryPal
scenarios, while only the platform-specific subprocess cases get dedicated
subprocess contracts.

## Obligation manifests

The reviewed obligation model has four call categories: `setup`, `product`,
`asserted`, and `observation`. Parameters have four roles: `incidental`,
`generated`, `semantic`, and `facet`. A manifest step records its source file,
line, and evidence; the body-proof rule is that every obligation must be
grounded in that source evidence rather than inferred from a name or a
placeholder.

Manifest shards live under `test/contracts/dsl/manifests`. Every shard name ends
in `.manifest.json`, and every `test/contracts/**/*.test.ts` source file must
appear exactly once across all shards. Validate one manifest with:

```
node --import tsx scripts/verify-contract-obligations.ts --manifest <path>
```

Validate the complete shard set and require exactly one manifest coverage entry
for every contract test file with:

```
node --import tsx scripts/verify-contract-obligations.ts --all --require-contract-files
```

Both `--all` forms discover reduction certificates from the canonical directory
`test/contracts/dsl/reductions`. The directory can be absent. An absent
directory means there are no reductions to check. The
`--require-contract-files` form additionally validates contract-file coverage.

Validate one reduction certificate directly with a project-relative path:

```
node --import tsx scripts/verify-contract-obligations.ts --reduction test/contracts/dsl/reductions/<name>.capture.json
```

Capture a certificate before the reduction with:

```
node --import tsx scripts/capture-contract-reduction.ts \
  --manifest test/contracts/dsl/manifests/<shard>.manifest.json \
  --removed-baseline test/contracts/dsl/baselines/<removed>.json \
  --survivor-baseline test/contracts/dsl/baselines/<survivor>.json \
  --runner-report test-results/contracts-runner.json \
  --output test/contracts/dsl/reductions/<name>.capture.json \
  --mapping-file test/contracts/dsl/reductions/<name>.mapping.json
```

The capture is a preflight proof, not a license to edit unrelated budget files.
It records the pre-reduction manifest, the removed and survivor normalized
reports, the full-lane runner evidence, and a hash of the certificate. The
schema derives ledger test and file transitions from the live ledger entry for
the removed contract. The removed ledger spawns must equal the exact-prefix
length. The performance transition remains a spawn ceiling transition and must
also equal the negative exact-prefix length.

Reduction verification has two states:

- **Pre state**: the live manifest equals the captured manifest. The verifier
  checks the retained input files, the pre ledger and performance expectations,
  source anchors for removed and survivor steps, and runner bindings against the
  live pre ledger.
- **Post state**: the live manifest ids equal `proof.afterIds`, the removed
  contract id is absent, and the survivor id remains. The verifier applies the
  field-specific reduction algebra below, checks only live retained source
  anchors, and rechecks both retained baseline files. It no longer treats the
  certificate's absolute post ledger, runner-file, test, or performance totals
  as live global truth. Those numbers are immutable provenance for the time when
  the exact-prefix proof was captured.

Mapped step fields have separate proof rules:

- `category` and `parameters` must be identical on the sealed removed step and
  the live survivor step.
- `source` is not compared across contracts. The live survivor source must
  retain its captured survivor file, line, and evidence, and every live anchor
  is checked against that source line. In post or historical verification, the
  removed anchor is sealed in the certificate.
- `fixtureId` is not compared across contracts, but the live survivor must
  retain its captured survivor fixture identity.
- In post and historical states, `dependsOn` must equal the stable union of the
  captured survivor dependencies and the removed dependencies transformed
  through the total injective `proof.stepMappings` id map. Comparison uses
  canonical set equality.
- In post and historical states, `facets` and `obligations` must equal the stable
  code-unit-sorted union of the captured survivor values and the sealed removed
  values. The verifier rejects both lost values and fabricated values.
- `exactMappings` additionally require equal category and parameters plus
  canonical facet and obligation equality between the sealed removed step and
  the captured survivor step. Source and fixture identity remain bound to the
  captured survivor by their field-specific rules.

`proof.aliasMappings` remains only for genuine human-reviewed semantic
exceptions. The schema only permits aliases for `facets` and `obligations`.
Mechanical reductions that fit the rules above must use `aliasMappings: []`.

Lifecycle fields (`lifecycleId`, `predecessors`, and `supersedes`) are checked
across every discovered certificate. Ids must be unique, relations must point to
discovered certificates, relation cycles are rejected, and only one active
certificate can own a removed contract unless a later certificate supersedes an
older one. The standing gate verifies only terminal certificates that no later
certificate names as a predecessor or superseded proof. Historical certificates
remain in the lifecycle graph without being compared to the newest absolute
lane totals. A predecessor still verifies retained survivor semantics and
baseline evidence. Only an explicitly superseded proof retires those checks.

Trust model: authored mapping choices are limited to the removed and survivor
ids, step mappings, exact mappings, reviewed aliases, lifecycle relations, and
artifact paths. Hashes, raw inputs, runner counts, ledger test and file counts,
and certificate identity are derived or verified. Post-reduction descendant
state is measured by the mandatory full contract lane, not by an authored
certificate field.

### Lane-transition sidecars

Exact-prefix certificates stay byte-identical. They are immutable semantic
evidence, not the owner of the current lane total. Temporal accounting lives in
append-only sidecars under `test/contracts/dsl/lane-transitions`.

`genesis.json` is the fixed anchor. It is mandatory when both
`test/contracts/ledger.json` and `test/perf-budgets.json` exist. Scratch roots
with neither file can skip it. It records the first reconciled totals and the
evidence hashes it is anchored to:

- `attributedSpawns`
- `measuredSpawns`
- `descendantSpawns`
- `tests`
- `files`
- `raiseSum`
- `evidence[] { role, path, sha256 }`

The genesis evidence roles must be exactly `exact-prefix-capture` and
`perf-budget-snapshot`. Standing verification derives attributed spawns, tests,
and files from the immutable reduction certificate:
`proof.ledger.expected`, `proof.ledger.tests.expected`, and
`proof.ledger.files.expected`. It derives descendant spawns from the immutable
capture runner summary. It derives measured spawns and the genesis raise sum
from the tracked perf snapshot. Any authored genesis total that disagrees with
those inputs fails.

Each `*.transition.json` has `schemaVersion: 1`, `generatedAt`, and
`transition` with these exact keys:

- `type: "lane-transition/v1"`
- `kind: "exact-prefix" | "pal-relocation"`
- `lifecycleId`
- `capture { path, sha256 }`
- `support { removedContractId, removedFile }`
- `removedContract` for `pal-relocation` only
- `semanticEvidence[] { role, path, sha256 }`
- `removedLedger { path, sha256, bytes, file, spawns, tests }`
- `preRunner` and `postRunner` compact `LaneRunnerEvidence`
- `delta { attributedSpawns, measuredSpawns, descendantSpawns, tests, files }`

All deltas are derived. The capture command never accepts authored counts or
hashes. It reads the pre/post runner reports and the explicitly supplied
`--pre-ledger` for both `exact-prefix` and `pal-relocation`. Capture never falls
back to the live post-exit ledger. The removed ledger evidence records the
source ledger path, hash, byte count, removed file, spawn count, and test count.
The pre ledger must have `laneSpawns` equal to the sum of file rows, and the
removed row must exist once.

The runner reports are stored only as a compact projection: original
path/hash/byte count, totals, unrecorded count, and sorted per-file rows with
git spawns, descendant spawns, tests, and git-call count. The post file set must
equal the pre file set minus `support.removedFile` exactly. Every retained row
must keep the same git spawns, descendant spawns, test count, and git-call
count. Deltas are derived from two measured sources:
`attributedSpawns = -removedLedger.spawns`,
`measuredSpawns = -removedRunner.gitSpawns`,
`descendantSpawns = -removedRunner.descendantGitSpawns`,
`tests = -removedLedger.tests`, and `files = -1`. `gitCallCount` is retained as
evidence, but it is not required to equal `gitSpawns`; unrecorded process
coverage remains enforced by the runner's explicit unrecorded field. Raw runner
blobs are not hash inputs.

`exact-prefix` sidecars must have semantic evidence roles exactly
`exact-prefix-capture`. The verifier checks that reduction capture hash and
requires its lifecycle id, removed contract id, source file, and ledger, perf,
test, and file deltas to bind to the sidecar. `descendantSpawns` is not a
certificate field. It is derived only from the removed pre-runner row, then
closed by the transition chain and final live descendant equality.

`pal-relocation` sidecars must have semantic evidence roles exactly
`replacement-component`, `residual-real-git-boundary`, and `relocation-oracle`.
Their paths are constrained by role: replacement component evidence lives under
`test/component/*.test.ts`, residual real-Git boundary evidence lives under
`test/contracts/**/*.test.ts`, and relocation oracle evidence lives under
`test/unit/*.test.ts`. They also embed the removed `ContractManifestContract`
snapshot extracted from the pre-manifest by id. The snapshot is part of the
sidecar hash and must bind to `support`.

Sidecar discovery is unordered and the fold is order-independent, but standing
validation still anchors every sidecar to a reachable pre-state. The verifier
linearizes sidecars by descending `preRunner.totals.files` and rejects duplicate
pre-file counts. This is an exit-only v1 invariant. A future proof kind with a
zero file delta needs a new ordering key. Starting from genesis, each sidecar's
pre-runner totals and exact sorted rows must match the current expected runner
state. Its
`removedLedger` file must hash-match the original ledger and its full ledger
rows, lane total, test total, and sorted file set must match the current
expected ledger state. The verifier then applies the one-file exit and checks
the next sidecar against that state.

The fold is order-independent:

```text
genesis attributed/tests/files + sum(all transition deltas) = live ledger totals
genesis measured + sum(measured deltas) = live effective perf ceiling
genesis descendant + sum(descendant deltas) = live laneDescendantSpawns
```

`ceilingRaises` remains the reviewed authorization mechanism for the performance
budget, but `lane-transition/v1` also requires the live effective ceiling to
match the measured transition fold exactly.

Lifecycle ids must be unique. Removed contract ids and removed files must not
overlap. Repeating or omitting a sidecar changes the fold and fails the standing
gate. Transition deltas must be non-positive, and full lane exits must reduce
attributed spawns and tests. `delta.files` is exactly `-1` because one transition
removes one support file. `delta.measuredSpawns` is derived from the removed
row's parent git spawns, so an accepted full exit reduces measured spawns too.
`delta.descendantSpawns` may be zero or negative, but it may not be positive. Standing
verification also requires every transitioned
`support.removedFile` to be absent from the live ledger and every
`support.removedContractId` to be absent from all live manifest shards. A
different removed file or id cannot preserve the totals silently. The verifier
also derives the genesis file set from the immutable exact capture runner file
list. Every absent genesis file must have exactly one transition support owner,
and every support file must be from that genesis set. This proof version is
exit-only. Added live contract files fail closed until a future lane-addition
proof exists.

Capture a sidecar:

```text
node --import tsx scripts/capture-contract-lane-transition.ts \
  --kind exact-prefix \
  --pre-runner-report test-results/s02b-true-pre.json \
  --post-runner-report test-results/s02b-sealed-final.json \
  --pre-ledger test/contracts/dsl/lane-transitions/interlock-pre-ledger.json \
  --removed-contract-id interlock-raw-commit \
  --removed-file test/contracts/git/interlock-raw-commit-contract.test.ts \
  --semantic-evidence exact-prefix-capture=test/contracts/dsl/reductions/interlock-raw-commit-into-uninit.capture.json \
  --output test/contracts/dsl/lane-transitions/interlock-raw-commit-into-uninit.transition.json \
  --lifecycle-id interlock-raw-commit-into-uninit
```

Capture a PAL relocation sidecar:

```text
node --import tsx scripts/capture-contract-lane-transition.ts \
  --kind pal-relocation \
  --pre-runner-report test-results/pal-pre.json \
  --post-runner-report test-results/pal-post.json \
  --pre-ledger test/contracts/dsl/lane-transitions/pal-pre-ledger.json \
  --removed-contract-id pal-consumer \
  --removed-file test/contracts/memorypal/pal-consumer.test.ts \
  --removed-manifest test/contracts/dsl/manifests/<pre-shard>.manifest.json \
  --semantic-evidence replacement-component=<component-proof> \
  --semantic-evidence residual-real-git-boundary=<residual-proof> \
  --semantic-evidence relocation-oracle=<oracle-proof> \
  --output test/contracts/dsl/lane-transitions/pal-consumer.transition.json \
  --lifecycle-id pal-consumer-exit
```

Verify one sidecar:

```text
node --import tsx scripts/verify-contract-obligations.ts \
  --lane-transition test/contracts/dsl/lane-transitions/interlock-raw-commit-into-uninit.transition.json
```

Verify the standing fold and all obligation artifacts:

```text
node --import tsx scripts/verify-contract-obligations.ts --all --require-contract-files
```

Migration is non-reducing: moving a scenario into the DSL does not authorize
call removal or spawn reduction. The obligation manifest preserves the reviewed
contract, while descendant Git activity is accounted for as a separate Git
metric and must not be folded into, or used to reduce, the contract metric.

## Turning it on

There are two ways to enable capture. Both are opt-in and neither reads
environment variables.

- Per invocation:

  ```
  sd status --perf
  ```

  Writes the report under `<repo>/.sd/perf/` (or `~/.sd/perf/` when the command
  runs outside a repo) and prints `perf report: <path>` to stderr. The report
  filename is `<timestamp>-<command>-<eventId>.json`.

- Per repo, sticky toggle. Every subsequent `sd` command in the repo captures a
  breakdown until you turn it off:

  ```
  sd dev perf on
  sd dev perf status
  sd dev perf off
  ```

  The toggle is a marker at `<repo>/.sd/dev/perf.json`. `sd dev perf` prints
  `perf: on` / `perf: off` as plain text.

## How it works

- `runCli` resolves whether capture is enabled (flag first, then the repo
  toggle), installs a perf recorder onto the command globals, and runs the whole
  command dispatch inside an `AsyncLocalStorage` scope.
- The shared runtime records the lifecycle spans `runtime:build-context` and
  `runtime:command` for every command routed through the runtime.
- The git funnel (`runGitRaw`) reads the active recorder from the scope and
  records a `git:<verb>` span for each git invocation (leading `-c key=val`
  config pairs are skipped when deriving the verb).
- `runCli` writes the JSON report after dispatch and echoes its path to stderr.
  stdout stays JSON-only, so the report never pollutes the command envelope. A
  failed report write is forensic only and never changes the command result.

## Contract-card rule for git usage

Any git usage that is part of soda's git call graph and can affect stdout or
status while also leaving durable side effects needs a contract card. Consider
refs, index, objects, worktree, remote state, conflict state, and config as the
side effects that must be accounted for.

Filter-coupled contracts take one of two outcomes:

- **SPLIT**: when the boundary is behaviour MemoryPal can model, split the
  contract instead of deleting it. A minimal real-git card keeps the boundary
  assertion, and the sd lifecycle moves to a MemoryPal component test built with
  `new TestRepo({ gitConfig: { "core.autocrlf": "true" } })` that asserts the
  same observable bytes.
- **BOUNDARY**: when the behaviour cannot be modeled by MemoryPal, keep the
  contract whole on real git and record it in `INTENTIONAL_BOUNDARY` in
  `test/unit/no-scenario-in-contracts.test.ts`, with a reason naming the git
  behaviour that justifies the extra sd calls. Do not leave it in
  `KNOWN_DEFERRED`; that bucket is a burndown ledger whose terminal state is
  zero, so a permanent boundary would sit in it forever.

The current split record includes the shelf restore relocation:
`test/component/shelf-restore-eol-scenario.test.ts` holds the shelf
save/list/revert/restore lifecycle, alongside the residual card
`test/contracts/materialize/shelf-restore-eol.test.ts`. That residual card keeps
the autocrlf checkout-form boundary at a single `runSd` call and dropped from 30
to 14 `gitSpawns`. The record also includes the carry and head worktree-form
relocations named above.

The current boundary record has one reclassification:
`test/contracts/reconcile/phantom-dirty-fast-forward.test.ts` stays on real git
as an `INTENTIONAL_BOUNDARY` entry. The contract observes an autocrlf
status-phantom: real `git status` reports a path modified while
`git diff --quiet HEAD` is empty, and native `git merge --ff-only` then refuses a
fast-forward soda considers safe. That requires status and diff to disagree.
MemoryPal's memgit status hashes the CLEANED worktree bytes before comparing
them to the index blob, the same normalization git diff applies, so under
MemoryPal they cannot disagree. No component test was created for this case; it
is a decision rather than deferred debt.

The two ledger buckets differ in kind and must not be confused.
`KNOWN_DEFERRED` is debt with a terminal state of zero and is counted by
`EXPECTED_DEFERRED`. `INTENTIONAL_BOUNDARY` is a permanent decision that must
name the real-git behaviour it protects.

The contract lane is budgeted in `gitSpawns` rather than wall time. The enforced
ceiling is `contracts.laneSpawnBaseline` in `test/perf-budgets.json`, currently
`874`, plus the sum of every `contracts.ceilingRaises` entry. The baseline only
ever ratchets down and must be re-measured over the whole lane rather than
copied, because migration slices can land in any order. New cost is added only
through a reviewed `ceilingRaises` entry, never by editing the baseline upward.

## The report

The report is JSON. The top-level object contains:

- `schemaVersion`: currently `1`.
- `phases`: timed spans, each with `name`, `startMs`, `endMs`, `durationMs`, and
  an optional `payload`.
- `events`: instant events, each with `name` and an optional `payload`.

Span vocabulary:

- `runtime:build-context`, `runtime:command` — the command lifecycle spans,
  present for every runtime-routed command. Use these to compare end-to-end cost.
- `git:<verb>` — one span per git invocation (for example `git:fetch`,
  `git:merge-base`, `git:update-ref`). The `payload` carries `seq`, `argv`, and
  `pathCount`.
- `vdiff:*` and `server:*` — `sd vdiff` milestone and live-server route spans
  (for example `boot`, `stream`, `vdiff:get-bundle`, `vdiff:diff-result-set`,
  `vdiff:stream-preview`, `vdiff:merge-records`, `vdiff:enrich-meta`,
  `vdiff:resolve-content-references`, `vdiff:html-write`). These record into the
  same universal recorder, so `sd vdiff --perf` produces a breakdown exactly like
  any other command.
- Live `sd vdiff` records foreground startup separately from worker-owned server
  and browser activity. The foreground process returns after worker readiness;
  the worker continues to own `/data`, `/file`, `/action`, `/blame`, `/keepalive`,
  `/shutdown`, and `/perf` until heartbeat idle close or authenticated shutdown.

Speedify should compare the `runtime:*` spans to find end-to-end command cost,
then drill into the largest nested `git:<verb>` or `vdiff:*` span to find the
dominant work item.

## Contract pilot parity

The pilot parity tool captures and checks the stable behavior of one contract
file at a time:

```text
capture --file <test.ts> --out <baseline.json>
check --file <test.ts> --baseline <baseline.json>
```

Both commands run the selected file through `npm test` and normalize its report.
The stable fields are `testCounts` (`total`, `passed`, `failed`, `skipped`),
`spawnCounts` (`parent`, `descendant`), and the ordered parent `gitCalls`.
Each call keeps `argv`, `stateId`, `outputId`, `key`, `status`, `stdoutBytes`,
`stderrBytes`, `origin`, and `builder`. Durations, per-call `ms`, repository
identity, and provenance are intentionally ignored.

Pilot migration may not change test counts or spawn schedules. A changed count,
parent/descendant spawn count, call order, or preserved Git call field fails the
check.

## `sd vdiff` no-harm measurements

Use the universal perf capture path when validating `sd vdiff` stream work:

- `sd vdiff --perf`
- `sd vdiff --no-window --perf`
- or `sd dev perf on` / `sd dev perf off` for sticky repo-local capture

The no-harm expectation is that stream rendering does not regress boot. The
initial view should remain available without waiting for every file body to load,
and the `/data` + `/file` stream path should stay incremental at startup.

## `sd status` streaming enumeration

`sd status` never materializes the whole response as a single JSON string. Git
status output is read as a stream of chunks, file entries are projected lazily,
and the response is written to stdout incrementally with backpressure. The
summary view (`sd status -s`) goes further: it never retains the per-path set,
incrementing counters as git status streams so peak memory stays flat as the
untracked file count grows. The summary therefore no longer emits the old
git-porcelain-derived state-token field. `sodaStateToken` is now computed from
head plus those counts plus cheap semantic state (conflicts, case collisions,
shelves, stream, remote branch, PR refs, blocked submit), and `snapshotToken` is
derived from head plus that counts-derived `sodaStateToken`. A counts-derived
token is a weaker change detector, because two states with identical counts but
changed content collapse to the same token; that is acceptable only because
nothing consumes the token for cache invalidation. The full `sd status` keeps
its per-file records. `test/component/status-streaming-equivalence.test.ts` is
the executable statement of this contract.

One invariant keeps the full-status file records working:

- A projection handed to `LazyJsonArray` outlives the builder scope, so it must
  live at module scope and must not close over the builder. An inline arrow
  captures the whole enclosing context in V8, which pins the entire git state
  (the `changedPaths` set and the `discovered` array) until emit finishes.

Measured on a pathological worktree with 975,430 status entries (187 MB of git
output, ~180-character paths, produced because `sd` passes
`--untracked-files=all`): heap ceiling 704 MB → 608 MB, and wall time 8,822 ms →
7,306 ms median across six interleaved paired runs. Normal-size repositories are
a wash, within run-to-run noise.

Streaming trades one large external string for on-heap chunk strings. The
buffered path held git stdout as a single external one-byte string, which is not
charged against `--max-old-space-size`; the streaming path holds decoded chunks
on-heap. On workloads whose output is small relative to their git input, that
trade can raise the heap ceiling even though it lowers peak total memory.

## Large sidequest checkouts

`sd sidequest start --sparse <paths...>` is the large-repo path when an agent only
needs a slice of the tree. It creates the sidequest worktree without checking out
every tracked file, initializes cone-mode sparse-checkout, then materializes only
the requested tracked paths. That keeps object storage shared with the origin
while avoiding the working-tree cost of files outside the sparse cone.

Full sidequest starts still use `git worktree add`, but soda passes capped
parallel checkout config for large tracked-file counts so normal checkouts can
use worker threads without oversubscribing the machine.

## Large blob reads

The synchronous git path captures child stdout in a spawnSync buffer capped at
256MiB, so it is not suitable for bulk blob reads. A single `git cat-file --batch`
request emits every requested blob concatenated on stdout, which can exceed the
synchronous buffer even when the individual blobs are small. Bulk blob reads
therefore run on the async streaming git path in size-budget batches so no
single batch exceeds the cap. The submit-side reader `readBlobsAtBatch` in
`src/git/plumbing.ts` and the tree-level merge reader `catBlobsBatch` in
`src/git/plumbing.ts` follow that contract; a blob larger than the budget still
reads in its own batch rather than being skipped.

## Cleanup

Every capture writes a new JSON file under `.sd/perf/`, so the directory grows
one report per `--perf` run. soda caps it:

- `sd doctor` reports how many perf reports exist and whether any are beyond the
  retention window (the newest 20 are kept).
- `sd doctor --fix` prunes the older reports, keeping the newest 20. Newest is
  decided by the leading timestamp in each report filename.

`.sd/perf/` and the `sd dev perf` toggle directory `.sd/dev/` are canonical soda
workspace state. `sd doctor` never treats them as stray directories, so a
`--fix` run cleans up old reports without deleting the directory itself. The
whole `.sd/` tree is gitignored, so perf reports never enter commits.

## Notes

- `sd vdiff` no longer has its own `--perf <file>` flag. Use the universal
  `--perf` global or the `sd dev perf` toggle instead.
- In live `sd vdiff`, the `/perf` route is token gated and only active when perf
  capture is enabled; client-side perf events are emitted only when capture is on.
