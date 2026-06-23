# `sd prompt`

`sd prompt` is the stable prompt-integration contract for shells and
oh-my-posh. It is intentionally separate from `sd status`: prompt rendering must
be quick, cacheable, and safe to run often.

## Command

```bash
sd prompt [--refresh] [--no-cache]
```

- `sd prompt` returns the cached prompt view when one exists.
- `sd prompt --refresh` recomputes the prompt view and writes the cache.
- `sd prompt --no-cache` recomputes the prompt view without reading or writing
  the cache.

## Output

The command emits the standard soda JSON envelope with one `PromptView` record:

| Field | Meaning |
| --- | --- |
| `schemaVersion` | Prompt contract version. Currently `1`. |
| `branch` | Current Git branch, or `(detached)`. |
| `stream` | Current soda stream. `default` means normal branch-backed work. |
| `ahead` / `behind` | Divergence from upstream when one exists. |
| `clean` | True when there are no opened files and no carried conflicts. |
| `changelists` | Number of active changelists with opened files. |
| `defaultOpened` | Files in the automatic `default` changelist. |
| `opened` | Total opened files across all changelists. |
| `added` | Opened files with add action. |
| `changed` | Opened files with edit or integrate action. |
| `deleted` | Opened files with delete action. |
| `conflicts` | Carried conflicts in the current worktree. |
| `shelves` | Shelf archives in the workspace. |
| `cache` | Cache source for this response: `hit`, `miss`, `refresh`, or `bypass`. |

Do not expose Git index words such as staged, unstaged, or stash in prompt UI.
The prompt vocabulary is soda-native: streams, changelists, opened files,
conflicts, and shelves.

## Compact display guidance

Common clean case:

```text
sd <stream-or-branch>
```

Dirty case:

```text
sd <stream-or-branch> +<added> ~<changed> -<deleted> cl:<active> ?<default> !<conflicts> shelf:<shelves> ↑<ahead> ↓<behind>
```

Show each suffix only when its count is non-zero. Show `cl:<active>` only when
there is more than one active changelist. Show `?<default>` only when the default
changelist has files and there is at least one named changelist.

## oh-my-posh extension

The reusable oh-my-posh integration lives in
[`extensions/oh-my-posh`](../extensions/oh-my-posh/). Keep it generic. Personal
theme choices, colors, branch aliases, and config file paths belong in the
consumer's oh-my-posh theme or shell profile.
