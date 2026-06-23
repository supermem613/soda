# oh-my-posh soda prompt extension

This extension wires the soda prompt contract into oh-my-posh without copying
prompt logic into a user profile. It is generic: user-specific theme files,
colors, glyph choices, and branch-name mappings stay in the user's oh-my-posh
config.

## Display model

Common clean case:

```text
sd <stream-or-branch>
```

Dirty case:

```text
sd <stream-or-branch> +<added> ~<changed> -<deleted> cl:<active> ?<default> !<conflicts> shelf:<shelves> ↑<ahead> ↓<behind>
```

Rules:

- Use stream as the primary identity when it is not `default`; otherwise use the
  branch.
- Show `+`, `~`, and `-` only when their file counts are non-zero.
- Show `cl:<n>` when more than one active changelist exists.
- Show `?<n>` when the default changelist has files and there is at least one
  named changelist. This flags uncategorized work.
- Show `shelf:<n>` only when shelves exist.
- Show `!<n>` only for conflicts.
- Show `↑<n>` and `↓<n>` only when non-zero.

## PowerShell usage

Source the extension before initializing oh-my-posh:

```powershell
. <path-to-soda>\extensions\oh-my-posh\sd-prompt.ps1
oh-my-posh init pwsh --config <path-to-your-oh-my-posh-config> | Invoke-Expression
```

Then add a text segment to the oh-my-posh config:

```json
{
  "type": "text",
  "style": "plain",
  "template": "{{ if .Env.SD_PROMPT_TEXT }}sd {{ .Env.SD_PROMPT_TEXT }}{{ end }}"
}
```

Use oh-my-posh color templates in the theme for user-specific colors or glyphs.
Do not fork this extension for personal branch names.

