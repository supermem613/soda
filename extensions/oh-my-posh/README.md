# oh-my-posh soda status extension

This extension projects the fast local `sd status` snapshot into oh-my-posh
environment variables without copying status logic into a user profile. It is
generic: user-specific theme files, colors, glyph choices, and branch-name
mappings stay in the user's oh-my-posh config.

## Display model

Common clean case:

```text
<stream-or-branch>
```

Dirty case:

```text
<stream-or-branch> +<added> ~<changed> -<deleted> cl:<active> ?<default> !<conflicts> shelf:<shelves> ↑<ahead> ↓<behind>
```

Rules:

- The extension reads the `sd status` summary from `data.summary`.
- Use stream as the primary identity when it is not `default`; otherwise use the
  branch with a branch icon. For named streams, the summary's `branch` field is
  `null`, so the stream name is shown instead.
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
- `SD_PROMPT_SYNC_STATUS` still reports `diverged`, `ahead`, or `behind` for
  themes that need sync-specific templates.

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
