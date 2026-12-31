# Update from the remote and keep local work ("merge", "get latest")

Goal: the remote history is integrated, and all uncommitted work is back,
uncommitted, in its original changelists. Nothing is published.

First select the meaning of "merge":

| Situation | Do |
| --- | --- |
| `sd status` shows conflicts | Finish them: [Conflict workflow](conflict-workflow.md) |
| The user names a stream | `sd merge <stream>`: [Merging streams](merge.md) |
| The worktree is a local sidequest | `sd sidequest refresh <name>`: [Sidequests](sidequest/README.md) |
| Otherwise | The steps below |

1. **Record the start.** Make sure that no build, editor, or other agent writes
   files. Run `sd status` and `sd opened -a`. Note `head` and the changelists
   with their files and descriptions. If nothing is open, only do step 3.
2. **Shelve each changelist that has files:** `sd shelf save <cl>`, one at a time.
   Note each shelf ID. `sd status` must then show no files. If a save fails, run
   `sd shelf list` before you try again.
   - *Two changelists share a file:* a second restore of that file is refused.
     First run `sd chunks <file>` and note the ranges. Move them to one changelist
     with `sd chunk -c <cl> <file>:<start>-<end>`.
3. **Pull:** `sd pull -n`, then `sd pull`. A refusal changes nothing: read
   `detail.code` and `hint`. For `conflict`, run `sd pull -M merge`, resolve, and
   run `sd continue`. If the user wants linear history, ask first.
4. **Restore each shelf:** `sd shelf restore <id> -c <original-cl> -p`. `-p` keeps
   the shelf as a backup. For each record with `conflict: true`, combine both
   intents in the file and run `sd resolve <path>`. Do not run `sd continue`,
   because a restore opens no transaction.
   - For a shared file, split the ranges again with `sd chunk`. Set a lost
     description with `sd reword -c <cl> -d <text>`.
5. **Check.** Compare `sd opened -a` with step 1. Then review the incoming change
   (`sd diff -r <old-head> -t <new-head>`) against the local work. Files that
   merge without a conflict can still break each other: check changed functions,
   settings, and deleted files. Run the smallest tests that cover both.
6. **Clean up.** When the checks pass, run `sd shelf delete <id>` for only the
   shelves from step 2. Keep them if anything is uncertain, and report the IDs.

Do not use `sd pull -f`, `sd shelf restore -f`, or `sd sync` here, and do not
submit the restored work. If the two intents cannot both survive, ask the user.
Report the old and new `head`, the conflicts and how you combined them, the tests,
and any shelf that remains.
