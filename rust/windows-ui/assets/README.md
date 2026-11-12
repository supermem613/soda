# Native shell image assets

`app.svg` is the blue `sd` badge from the approved layout sketch, by
Marcus Markiewicz. Its palette is the same in both themes.

`changes.svg`, `all-lines.svg`, `unified.svg` and `split.svg` are original Soda
view-control artwork: a changed block, complete lines, one pane and two panes.

`refresh.svg` is the exact path from Soda `src/vdiff/html.ts` (Refresh diff).
`lock.svg` uses its exact locked-file paths and `.file-edit-lock-icon` stroke
settings. That reference source is MIT, copyright 2026 Marcus Markiewicz.

The reference uses text arrows for navigation and has no native theme image.
The other SVGs use the designed 16-pixel MIT Octicons artwork from
<https://github.com/primer/octicons/tree/main/icons>, retrieved 2026-10-20:
`arrow-{up,down,left,right}-16.svg`, `chevron-{left,right}-16.svg`,
`sun-16.svg`, `moon-16.svg`, `kebab-horizontal-16.svg` (local `more.svg`),
and `check-16.svg`. The local SVGs add only `fill="currentColor"`.
Keep the adjacent license with these assets. The converted ICOs also retain
the license as trailing resource data.

Normal Cargo builds use the checked-in alpha ICOs through `include_bytes!`.
The executable requires no external asset directory, browser, image library,
Python, or converter. Win32 `CreateIconFromResourceEx` decodes the nearest
embedded image and `DrawIconEx` paints it at the current window DPI.
Palette variants match the existing dark/light foreground and muted colors.
The existing active Refresh button retains its red background and light image.

To regenerate after an intentional SVG or palette change, run
`python rust\windows-ui\assets\generate-icons.py` from the repository root.
This optional development conversion uses PyMuPDF (verified with the existing
1.27.2.3 installation). It is not part of the product build or runtime.
The image sizes follow the reference 14-DIP lock and 15-DIP toolbar dimensions
at Windows 96, 120, 144, 192, 288 and 384 DPI, plus standard Windows icon sizes.
Other DPI values use the native nearest-image scaling route.
