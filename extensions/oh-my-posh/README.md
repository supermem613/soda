# oh-my-posh soda status extension

This extension projects the fast local `sd status` snapshot into oh-my-posh
environment variables without copying status logic into a user profile. It is
generic: user-specific theme files, colors, glyph choices, and branch-name
mappings stay in the user's oh-my-posh config.

## Display model

Common clean case:

```text
<stream>
```

Dirty case:

```text
<stream> +<added> ~<changed> -<deleted> cl:<active> ?<default> !<conflicts> shelf:<shelves> ↑<ahead> ↓<behind>
```

Rules:

- The extension reads the `sd status` summary from `data.summary`.
- Use the stream identity for the prompt text. Show the stream name for both
  `default` and named streams; the branch field is not used for the prompt text.
- Show `+`, `~`, and `-` only when their file counts are non-zero.
- Show `cl:<n>` when more than one active changelist exists.
- Show `?<n>` when the default changelist has files and there is at least one
  named changelist. This flags uncategorized work.
- Show `shelf:<n>` only when shelves exist.
- Show `!<n>` only for conflicts.
- Show `↑<n>` and `↓<n>` for pending push and pull counts.
- Use `SD_PROMPT_COLOR_STATUS` for color. Conflicts and local changes take
  precedence over sync state, so pending push or pull counts do not hide the
  local-change color.
- `SD_PROMPT_SYNC_STATUS` reports `diverged`, `ahead`, or `behind` only when
  the repo is otherwise clean. Dirty or conflicted repos keep the local state
  color authoritative while the text still shows pending push and pull counts.

Orphaned sidequest husk:

A finished or abandoned sidequest leaves a hollow checkout under
`~/.sd/sidequests/<name>` with no `.git` link. The extension still runs there so
the prompt does not go blank:

```text
<sidequest-stream>
```

Rules:

- When the repo-root walk finds no `.git`, the extension detects the husk by its
  `~/.sd/sidequests/` path and reads the terminal `sd status` snapshot.
- Show only the sidequest stream name, falling back to the sidequest name.
- `SD_PROMPT_COLOR_STATUS` reports `orphaned`. This owns the color ahead of the
  live conflict, change, and sync signals, which are all absent on a husk.

## PowerShell usage

Source the extension before initializing oh-my-posh:

```powershell
. <path-to-soda>\extensions\oh-my-posh\sd-status.ps1
oh-my-posh init pwsh --config <path-to-your-oh-my-posh-config> | Invoke-Expression
```

Then add a text segment to the oh-my-posh config:

```json
{
  "type": "text",
  "style": "plain",
  "template": "{{ if .Env.SD_PROMPT_TEXT }}{{ .Env.SD_PROMPT_TEXT }}{{ end }}"
}
```

Use oh-my-posh color templates in the theme for user-specific colors or glyphs.
Do not fork this extension for personal branch names.
