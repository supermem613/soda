# Inspecting history — never fall back to git

Read-only archaeology on **any** commit (yours or another author's, by short or
full SHA) runs entirely through `sd`. Reach for raw `git log`/`git show`/`git
diff <sha>` never. Output is JSON by default; parse `data`. Add `--text` where a
command supports it for the human form.

## The log

```text
sd history          # streams with { sha, subject } per commit + submitted tail
sd history -m 20    # cap the submitted tail
```

Replaces `git log` / `git log --oneline`. `sd history` groups by stream and adds
a bounded submitted tail rather than a single flat list, but it carries the same
`sha` + subject you need to pick a commit to inspect.

## One commit: message, files, stat, and diff

There is no single `git show <sha>` equivalent; compose two read commands.

```text
sd describe <sha>   # commit message / body. Accepts a short (7-char) or full SHA
                    # from ANY author, not just your own changelists.
sd diff -c <sha>    # per-file entries for that committed change:
                    #   { path, action, additions, deletions, diff }
                    # additions/deletions ARE the --stat; diff is the full patch.
```

- `sd describe <sha>` → the `git show <sha>` message header/body.
- `sd diff -c <sha>` → the `git show <sha> --stat` file list + counts, plus the
  full unified diff in the same call.

Known gap: `sd describe` does not itself emit a file list or diffstat, so the
`--stat` view requires the second `sd diff -c` call. That is the intended path,
not a workaround.

## A file's contents at a past commit

```text
sd print "<path>@<sha>"        # e.g. sd print "src/foo.ts@550e17c"
sd print "<path>@HEAD~1"       # relative revs work too
```

Replaces `git show <rev>:<path>`. The `@<rev>` suffix accepts a SHA (short or
full), `HEAD~N`, or any rev soda resolves. Quote the argument so the shell does
not treat `@` specially.

## A single file's revision history

```text
sd filelog "<path>"            # { path, revisions: [ { cl, date, description } ] }
sd filelog "<path>" -m 10
```

Replaces `git log -- <path>` / `git log --follow <path>` for the per-file view.

## git → sd inspection map

| git (do not use) | sd |
| --- | --- |
| `git log` / `git log --oneline` | `sd history` |
| `git show <sha>` (message) | `sd describe <sha>` |
| `git show <sha> --stat` | `sd diff -c <sha>` (per-file additions/deletions) |
| `git show <sha>` (full patch) | `sd diff -c <sha>` (includes unified diff) |
| `git show <sha>:<path>` | `sd print "<path>@<sha>"` |
| `git log -- <path>` | `sd filelog "<path>"` |

When unsure of a flag, `sd help <command>` and `sd schema` are authoritative —
trust them over any cheat sheet.
