# Native vdiff implementation boundary

## Local Windows package

This is a local development artifact, not a release, full-parity result or
full-CI result. Build from the repository root with `build.cmd`, which runs
`cargo build --release --locked`. The executable is
`target\release\sd.exe`. A local package contains `sd.exe`, `LICENSE`
and this document as `NATIVE-VDIFF.md`. Keep the package receipt with the
artifact. It identifies the exact executable, archive contents and checks.

The product runs from that executable without Node, Cargo, a WebView,
a browser viewer or a private companion DLL. The Windows-native UI library
is linked into `sd.exe`. This does not mean that every runtime is statically
linked. The normal x64 MSVC build imports `VCRUNTIME140.dll` and the Windows
Universal CRT. The x64 Microsoft Visual C++ runtime must be available on the
machine. Windows also supplies the native controls, UI Automation,
DirectWrite, Direct2D, COM and `Msftedit.dll` rich-edit engine. The package
does not include these runtime DLLs. Local checks on a machine with these
prerequisites do not prove execution on a clean Windows installation.

Extract the archive into a writable directory. From that directory:

```powershell
.\sd.exe -V
.\sd.exe schema
.\sd.exe vdiff -p 'C:\reviews\captured-diff.json'
.\sd.exe vdiff 'C:\reviews\change.dpk'
.\sd.exe vdiff -r
.\sd.exe vdiff -u
```

On Windows, `sd vdiff -r` registers per-user `.dpk` double-click association
under `HKCU\Software\Classes` (`Soda.Dpk` with `"<sd.exe>" vdiff -- "%1"` and
the embedded executable icon resource) and notifies Explorer with
`SHChangeNotify`. When Windows `UserChoice` already binds `.dpk` to another
program, the command reports `userChoiceConflict: true` and returns the
`Open with > Choose another app > Soda vdiff > Always` step. `sd vdiff -u`
removes the `Soda.Dpk` registration while preserving any unrelated `.dpk`
default.

For a live review, run the executable by its full path from an adopted Soda
workspace, for example `& 'C:\reviews\native\sd.exe' vdiff`. Use `review list`
and `review show <session> -f <file>` through the same executable to discover
the bound source, canonical hunks and generation before navigation or notes.
Captured and DPK views remain read-only. Native `-o` export is refused.
Non-Windows CLI checks are not proof of a native UI port.

Cross-process UIA text fidelity for embedded NUL is deferred, not a local
package completion gate. The in-process provider test verifies the complete
counted BSTR. Two spawned UIA assertions were removed because the UIA client
returns text only up to the first NUL; the endpoint-navigation test remains.
Historical modal shutdown, null-owner admission, invalid modal proof and
Source-details findings remain unaccepted. The current frame is a development
baseline. The 119 pre-existing semantic findings are also non-green. A package
check does not fix or accept any of these findings.

## Native behavior

### Layout and themes

The native viewer uses a compact layout: a toolbar at the top beside the
sidebar source row, a left overview lane, line-number and change-marker
gutters, amber/red change fills, and a bottom status bar that shows the
selected file name with colored addition/deletion totals (`+X -Y`).

The folder tree keeps its hierarchy, filter and native navigation, with file,
folder and changelist icons. The source row shows the native dropdown when
more than one real source is available. A single source uses a plain label.
The viewer starts in dark mode. The icon-only theme toggle button changes the
palette and icons without changing the current source, selection or viewport.

### File display

The pane displays the selected file. The sidebar, file navigation and change
navigation select the file. Scrolling keeps that selection. The status bar and
file actions use the selected path and changelist. Changes / All lines and
Split / Unified control the selected file's presentation.

Refresh is available on the toolbar and through F5 for a live review. While
refreshing, the Refresh button pulses inside its own fill, border and icon. It
reloads all files in the bound changelist, including files that are not
selected, and updates changelist membership. The pane keeps the selected file.
Captured offline reviews show Refresh disabled.

Refresh is the first toolbar button. Changes / All lines and Split / Unified use
icons with named tooltips. Their menu labels and keyboard controls stay the same.

Ignore whitespace compares changed lines without ASCII whitespace. It keeps
real changes and the exact old and new source text. Turning it off restores the
original diff rows. Show whitespace draws space, tab and line-ending markers
without changing source text, selection offsets or copied text. Both controls
are available on the toolbar and View menu, start off and apply only to the
current viewer. Live updates retain these choices.

Scroll-only paints reuse the selected file's measured source layouts, gutters
and complete accessibility document. Only intersecting rows are drawn. The
overview reuses a viewport-sized native bitmap. Content, source, selected file,
folds, display mode, width, DPI, theme and render-target changes rebuild the
measured presentation. Selection highlights remain current without measuring
source again. Change arrows use the selected file's measured change index and
continue to the adjacent file at its first or last change, without wrapping.

The existing live source actor loads the selected file. Adoption checks the
request generation, exact file identity and source binding. Old replies cannot
retarget file actions or complete a newer navigation request. Provider failures
remain explicit notices. File actions and review commands require fresh
selected-file context. Drafts and pending actions keep their original owner.

Every toolbar button (including the checkbox-only Reviewed button), source
selector, action/review button, selector, and inline comment gutter/card button
has an action tooltip. Tooltips include shortcuts where available. Status uses one
stable row measured from the native control font and DPI, not from notice
length. Hover over it to read the complete current notices and errors. The full
text also remains accessible. Notice changes do not resize the diff or sidebar.

Selection stays on one source side of the selected file. Ctrl+A selects that
file's complete active source side, including hidden context. Ordinary copy
uses the selected displayed source rows. Original Unicode text and line endings
are preserved. UIA exposes the selected file's document and source geometry.

The Windows-native viewer is under implementation. On Windows, captured
full-text input through `sd vdiff -p <file>`, `sd vdiff -i`, or a positional
`sd vdiff <archive.dpk>` opens a native
frame in a consoleless child of the same `sd.exe`. Captured input stays a
one-shot offline viewer (`--__native-capture`) with `sessionId` null. A windowed
`sd vdiff` of a live working set, changelist, stream, commit, or history source
opens the same native frame through a bound review session (`--__native-live`).
The STA watches the live worker thread handle while it pumps messages, so a
failed wake still destroys the owned frame. Native structure publication writes
owner identity and revisions in one atomic replace before in-memory adoption.
An empty native inventory stays native-bound. Unresolved navigate destinations
are rejected. Generic unbound review navigate remains originless.
Bare `sd vdiff` creates a WorkingSet session with history selection enabled but
an empty initial catalogue. Native readiness is published from the first
working-set presentation before the worker enumerates commit metadata. The
worker then appends the catalogue through a source-only adopt that does not
change generation, source binding, inventory revision, selected file, or
working-set document. Picker append preserves the focused or open Win32
ComboBox. A discovery error is diagnostic-only and does not invalidate the
working diff.

The `...` compatibility deep link retains its existing preloaded
HistoryWorkingSet behavior. Catalogue length is not the routing predicate. A
click submits a pending request; the live worker authorizes the advertised full
OID, then the STA adopts the committed source. Catalogue reorder does not
retarget the bound file. Explicit stream, commit, changelist, and offline input
forms remain distinct source contracts.
Refresh stays on that bound source. An empty selected commit is a successful
empty inventory, not a hydrate-none error. Working-set restore reloads the
exact initial HistoryWorkingSet options.
Idle live windows adopt working-tree, Soda CL/workspace, stream, and Git
identity refreshes through the existing review watch debounce. The watcher
reads resolved git-dir and common-dir metadata, including HEAD, index, refs,
packed-refs, and config, and ignores review journals, lock files, Git objects,
and hooks. Session Navigate matches only this bound session's
`runtime/command.json` path. A worktree file named `command.json` is a source
refresh. Applied navigation acknowledgement is written only after the
publishing STA shows the target file and source line. Selecting the
already active canonical file is idempotent for viewport and live
hydration: a later tree selection of the same path and changelist
keeps the current destination and does not bump generation. A
different path or changelist still selects, hydrates, and resets.
The publishing STA compares the incoming adopt identity to the
pre-event actor path and changelist, not the tree index after
bookkeeping. Destination
geometry uses the published dest label, not the file-row index, so
split view still scrolls the old-side dest into the UIA visible range. A missing or stale
destination is Failed, not Applied. A generation change or source-error notice
during pending navigation is Failed, not Applied. A navigation acknowledgement
for a different command id does not fail or apply the current command. The publishing STA keeps the current generation and drops older
hydrate results that arrive later on the live adoption bridge. Production does
not enqueue outdated adopts. Same-file refresh Loading keeps the last confirmed
source body, layout, and viewport only when that body was successfully
presented for the same actor path and changelist, and shows the active
loading notice in the native frame caption. Initial loading, unhydrated
stubs, and source-error notices are not confirmation. A different path or
changelist still presents Loading as the pane body and resets.
Source-error notices stay explicit pane notices. Owned live-observe records replace-presentation,
pending-nav, UIA GetVisibleRanges, tree selection, adopt, and live-source
worker Select, navigation, and refresh on the existing stderr sink.
`documentChars` is the last published visible text length, not incoming
adopt body length. Viewerless `-w` returns source metadata without starting a
worker or window. Source errors return as failures; they do not open an empty capture.
This initial shell does not establish workflow parity.

The workspace contains a safe `soda-ui-contract` crate and a private
`soda-windows` binding crate. The core package retains its unsafe-code
prohibition. The adapter is not a separate executable or runtime DLL.

The safe contract owns exact source text and its explicit-length UTF-16
representation in `TextSnapshot`. Typed UTF-8 byte and UTF-16 code-unit offsets
map only at Unicode scalar boundaries. Invalid positions return an error, not
a rounded position. Embedded NUL, CRLF, tabs, combining characters and bidi
source order are retained. Scalar boundaries are not grapheme or DirectWrite
cluster boundaries. The pane retains native DirectWrite layouts for each
present side, with document/body bounds and column origins. Pointer hit testing
uses native clusters and the snapshot's checked UTF-16/UTF-8 mapping; it does
not estimate character widths. The pane exposes the drawn
labels through a UIA TextPattern document range. Range comparison, endpoint
copying between ranges from the same provider, document-unit expansion and
document-unit endpoint movement are implemented. Character units use native
Uniscribe caret stops and preserve supplementary, combining and script
clusters. Native control classifications attach controls to neighboring units.
Character expansion, endpoint movement and whole-range movement use the same
cached immutable boundaries. A zero movement count leaves the range unchanged.
Endpoint movement reports
the actual units moved, clamps at document edges and collapses endpoints that
cross. Character, Line, Paragraph and Document units have their own boundaries.
Word uses the Windows system RichEdit TOM linguistic Word engine on the
publishing STA. Format promotes to those same Word boundaries. The source is
partitioned at NUL, LF and CR before counted TOM `SetText` calls, so separators
retain their source offsets and attach backward to the preceding word; leading
breaks remain with the first word. Raw TOM ranges are checked for contiguous
forward movement and mapped back through `TextSnapshot` before the original
Rust scalar substring is classified with `char::is_alphanumeric`. Page still
promotes to Document. Word boundaries are lazy and cached per presentation;
Character, Line, Paragraph, Page and Document operations do not depend on Word
engine success. The original cross-process embedded-NUL transport limitation
remains separate from the positive local Word boundary proof.
The document range and its clones identify the publishing pane through
`GetEnclosingElement` and report the captured text as read-only.
Repeated accessibility lookups reuse the provider within one file/view
presentation. Scroll and resize retain that identity and selection. File or
split/unified replacement retires it, even when two files have identical
labels. A saved range's text/selection operation then reports UIA
element-not-available, rather than attaching to equal text in another file.

The renderer handles only documented Direct2D `D2DERR_RECREATE_TARGET`
(`0x8899000C`) from `Resize` or `EndDraw` as target loss. It drops the owned
target and measured layouts, finishes `EndPaint`, then invalidates the pane
for a fresh target/full frame on the next `WM_PAINT`. Captured source,
file/view/provider identity, selection and viewport survive. A successful
recreated `EndDraw` re-arms recovery; target loss again before that success is
an explicit failed-recreation error, not an unbounded repaint loop. Other
HRESULTs and earlier drawing errors remain explicit failures with their
original code and operation context.

Loss scheduling and successful recreated-frame completion go through the
constructor's diagnostic callback to the launcher's existing `native-*.log`
stderr destination. Publishing UIA measurements is not logged as successful
presentation before `EndDraw`. Focused renderer tests substitute HRESULTs only
at completed real Direct2D calls and verify disposal, deferred repaint,
preserved source/provider/selection/scroll, and exact error diagnostics.
They do **not** reproduce physical GPU loss. Ordinary native raster/UIA and
copied-release workflow tests supply separate actual presentation evidence.

Mouse down/move/up selects source-body endpoints in either direction and
captures the owned pane until release. Dragging through a gutter clamps to the
body edge, not the synthetic line-number/marker prefix. Split dragging stays
on its originating side. DirectWrite `HitTestTextRange` supplies clipped native
highlight rectangles; wrapping is remeasured on resize without changing owned
selection endpoints. UIA reports Single selection, exposes one selected range,
and supports body-range `Select`, native `RangeFromPoint` and clipped bounding
rectangles. `AddToSelection` and `RemoveFromSelection` explicitly report
invalid-operation: this is not a multiple-selection provider. Reset is an
empty selection on a still-supported Single provider.

Ctrl+C (including its translated control-character message) and `WM_COPY`
read the selected captured source spelling into Win32 `CF_UNICODETEXT`.
Line numbers and diff markers are not copied. This is a pure read, not a
mutation action or subprocess. Moveable global memory transfers to Windows
only after successful clipboard publication; open, allocation, publication
and close errors follow the native error path without retries. The focused
public proof selects exactly combining `e` + acute, an emoji, a tab and
`βeta`, with forward/reverse unified and separate split-side drags. An
independent pre-edit DirectWrite fixture measurement supplies pointer
coordinates; the test does not derive them from candidate hit-test results.
Pixel observations complete `UpdateWindow` and the native `DwmFlush`
presentation fence before sampling both the cleared baseline and highlight.
`WM_PAINT` completion alone can leave the previous highlight in the sampled
surface; the fence changes neither coordinates nor the required assertions.
The single clipboard case removes only its last owned clipboard value when
its owner and sequence still match, never another application's later change.
It does not promise restoration of arbitrary prior clipboard formats.

Ctrl+A selects the complete active source (new source in unified mode, the
last activated old/new column in split mode). Copy then reads the existing
exact source snapshot, preserving blank lines and the final CRLF without
reconstructing it from drawn labels. Its public proof extends the same single
clipboard-owning case; the original eighteen drag/highlight/copy checks remain.

The six-DIP sidebar separator supports native pointer capture and drag.
Before manual dragging (and after **View -> Reset position**), the sidebar
auto-fits its width to the visible file tree labels up to 45% of the frame width.
User width is retained in DIPs across resizing and DPI changes; source/view
identity and selection do not change during the drag. Native chrome heights
scale from the reference-matched 38-DIP toolbar, including its native border
and drawn control padding. The toolbar opts out of automatic parent
alignment/resizing so that the frame owns its layout. Tree and toolbar use
the system DPI-specific message font; replacement installs the new owned font
before deleting the old one. The selected-file header and footer retain source
and read-only status. This does not implement merge editing.

For a live working-set file, **Assign file** opens a floating themed popup
dialog centered over the current frame without resizing the file tree or diff
pane. The target changelist control is an editable dropdown (`Down` or chevron
button) populated with all existing pending changelists in the workspace
(including empty ones) while still accepting a newly typed changelist name.
Below the target changelist, a scrollable checkable file list shows all open
working-set files with their current changelist badges, pre-checking the
selected file and offering **Select all** and **Clear** controls so one or
multiple files can be assigned in a single action. Confirm with **Assign**
(`Enter`) or dismiss with **Cancel** (`Esc`).
The existing source actor checks the source, file, displayed content and
current revisions before it calls the Rust assignment backend. A changed target
requires confirmation again. Captured, DPK and history-commit sources cannot
assign files. The status control reports refusal, backend failure, successful
assignment, or successful assignment followed by a refresh failure as separate
results. Apply, Cancel and the input are disabled while a mutation is pending. A
stale-revision refusal keeps the popup open. If inspection confirms the same
target and content, the user can select Apply again. The viewer does not
retry mutations automatically. If the target changed, cancel and reopen it.

**Revert file** uses the same floating popup confirmation with a danger-tinted
callout for the selected live working-set file. Apply restores its base through
the existing protected Rust revert operation and refreshes the inventory. Cancel
leaves it unchanged. Captured, DPK and history-commit sources keep this command
disabled.

**Assign line** opens the same floating popup with both the editable target
changelist dropdown and the worktree line input, calling the existing
chunk-assignment operation for a positive worktree line number and target
changelist. It assigns the changed
chunk or chunks that intersect that line, not a display-row range. If the
selected change has a worktree line, the line input starts there. Otherwise it
stays blank until the user enters a line. Split and unified views use the same
worktree line numbers. Invalid lines show the backend error in native status
and leave the inputs open for correction.

**Revert changelist** and **Submit changelist** open the floating popup scoped
to the selected file's current changelist. The confirmation displays its name,
file count badge, and complete membership in a scrollable file list (while
keeping the read-only membership control available to automation). Apply calls
the existing Rust operation. Revert discards those working changes. Submit
creates a local commit with the changelist's existing description and does not
push. Existing backend requirements, including a real description for default,
still apply. The actor rechecks current membership and file content before
mutation. A changed membership requires a new confirmation. Other changelists
retain their files and working content.

For a live pending file with a carried conflict, **Resolve file** and
**Resolve chunk** replace the ordinary file actions. Choose a stored current,
incoming or base reference in the native selector. Chunk resolution also
requires an explicit canonical chunk choice. No reference or chunk is chosen
by default. The read-only, scrollable preview shows that exact side and names
the reference and canonical chunk. The normal diff pane retains the current
file/result source. Apply uses the existing Rust resolution operation, then
refreshes the actual result and conflict state. The actor checks full source
content, membership, canonical chunks and stored conflict-reference revisions
again before it acts. Captured, DPK and history-commit sources keep mutations
disabled. This is side selection, not a merge text editor.

The safe core's `review_display::project_text_file` projects a full-text file
record into owned old/new snapshots and aligned rows. Each row retains its
source line number and exact UTF-8 range, including its line ending. It uses
the existing Rust diff algorithm without normalizing source text. Direct
`oldContent`/`newContent` and inline UTF-8 content references are supported.
The strict full-text API still rejects unavailable source. The captured
launcher uses its explicit presentation wrapper: binary and missing-source
records remain selectable and disclose why source text is unavailable instead
of aborting the whole capture. Added and deleted text records use the available
full source and the known absent opposite side. Explicit source content takes
precedence. Missing populated sides remain errors in the strict API.
Patch-only records show a concise full-source-unavailable reason, not raw patch
syntax. No source is reconstructed. Stored and exported patches stay unchanged.
Captured merge records retain their identity and explicitly report read-only preview
and unavailable resolution. This is not complete merge-side rendering.
Notices are not fabricated empty source files and cannot be copied as source.

On Windows, DPK viewing uses the stored original and changed text facets
without patch reconstruction or source normalization. Add and delete actions
have an empty absent side. Missing required facets and invalid UTF-8 text
return explicit errors. DPK viewing remains offline and read-only.

### Native review context

Bound live sessions provide **Review notes**, **Blame old** and **Blame new**.
These commands use the selected file and its exact source owner through the
existing source queue. **Blame old** and **Blame new** open in a resizable,
themed floating popup (`Blame`) with color-coded commit groups, live
author/commit/code filtering, a selected-row detail footer, and one-click copy
without shrinking the diff pane. Both action and blame popups follow the
viewer's dark and light theme and close on `Esc`. The native notes panel shows
the real journal transcript, thread status, agent claim and terminal resolution
text. Select a thread to reply, or post a new file-anchored note. **Review notes** reloads the transcript. Source
replacement invalidates the panel owner and disables its composer until a current
notes read succeeds. An applied note is cleared even if its transcript reload
fails. Reload and inspect the journal before submitting again; there is no
automatic mutation retry.

Agent claim, reply, release and resolve use the existing `sd review` journal
commands. Native notes and agent messages are not separate stores. Old/new blame
uses the displayed side and the selected commit, not a later HEAD for a pinned
history source. Offline DPK attribution is unavailable. If an opened saved base
does not match HEAD and its committed provenance cannot be established, old-side
attribution reports that limitation instead of labelling committed text as new
uncommitted work.

Focused agent discovery is `sd review show <session> -f <exact-file-id-or-path>
-i <source-id>`. The primary session source is `workingSet`; that name does not
grant write access to a read-only commit or stream. History source IDs are full
advertised commit IDs. Discovery returns the exact file ID, opaque generation,
diff digest and canonical `sdh1:` hunk IDs. Exact file IDs preserve overlapping
changelist membership. An ambiguous path is an error. Binary or unavailable text
has an explicit unavailable hunk status, not a fabricated empty diff.

Use the returned values with `sd review navigate <session> -f <file-id>
-i <source-id> -g <generation> -k <hunk-id>` or `sd review note <session>
-f <file-id> -i <source-id> -g <generation> -k <hunk-id> -m <body>`.
Navigation can bind a different advertised source through the same prepare,
drain and commit path. Its own binding may advance the owner revision, but the
validated source, exact file and diff must remain equal. A superseding source
request fails the navigation. Applied means that the exact destination reached
the native visible range. A changed source or generation requires new discovery;
the viewer does not remap old hunk IDs or retry mutations.

The authenticated literal-loopback control service is only an ingress producer
for that queue. `/file?projection=hunks`, `/navigate` and `/note` do not own a
second source actor. `/healthz` reports control-ingress readiness, not native
presentation readiness. Source preparation has no extra guessed response-size
or body-read deadline. If a note response is lost or invalid, its outcome is
unknown; inspect the journal before retrying.

The frame uses one compact native toolbar over the file pane. Its left groups
are Changes/All, Unified/Split, refresh, Live/Offline status and a sun/moon theme
button. Previous/next change, file and advertised history-source icons align at
the right. Actual native button measurements determine which navigation pairs
move into a More navigation popup at narrow widths. That popup is the same
Navigate menu, not a second command implementation. All navigation commands
also retain their menu entries and shortcuts. At narrow widths, the sidebar
yields space to the measured primary controls and overflow button. Its requested
width is retained and restored when the frame widens. Captured input shows Offline and
disables refresh. Live is a status badge, not an unsupported pause command.
Previous file is enabled after the first file.
Next file is enabled before the last file. Copy is enabled only when
source text has a non-empty selection. Select all is enabled only when
source text is available. Split/unified stays enabled.
Previous/next change moves to the start of a changed row group. Adjacent deleted
and inserted rows form one change. After the last change, Next opens the next
changed file at its first change. Before the first change, Previous opens the
previous changed file at its last change. Both follow the filtered folder-tree
order, skip files without navigable changes, and stop at the ends of the review.
Boundary tooltips name the destination file. The heading and tree selection
follow the destination. Alt+Up/Down selects adjacent files in the same tree
order without stepping through their changes.
The commands use the pane's measured row positions in split and unified view,
including wrapped text. Cross-file landing waits for the destination's source
and yields to an explicit source-navigation command.
Manual scrolling resumes navigation from the viewport. File, source and view
replacement discard the prior change position. Loading and unavailable-source
presentations disable change navigation. These are local view positions, not
durable review hunk identifiers.
File, Edit, View, Navigate, Review and Actions are native dropdown menus.
The menu bar measures mnemonic-aware text with the current DPI's native menu
font. Popup items separately reserve check and shortcut columns. Toolbar,
header and checked-menu icons use bundled alpha images, not text glyphs.
The refresh and lock artwork is bundled with the native viewer. Other symbols
use MIT-licensed Octicons. `windows/assets/README.md` records provenance
and the optional SVG-to-ICO conversion. Normal builds need no image converter.
Copy, Select all, blame, review and supported mutation commands
remain in those groups and use the existing source/selection ownership guards.
Ctrl+F opens the docked in-file find bar (F3 / Enter steps to the next match,
Shift+F3 / Shift+Enter steps to the previous match with wrap-around, Alt+C
toggles exact case matching, and Esc closes the find bar; matches inside
collapsed context folds automatically expand when navigated to).
Ctrl+P focuses file search, Ctrl+Shift+L changes theme, Ctrl+backslash switches
split/unified, Ctrl+Shift+R resets window position, F5 refreshes the bound source, F7/Shift+F7 moves between changes,
Alt+Up/Down moves between files and Alt+Left/Right selects adjacent advertised
history sources. History arrows do not implement a separate browser-style
visited-source stack. Refresh and source navigation use the same availability
check for menu, toolbar and shortcut dispatch. They remain disabled while a
source is loading and become available again after an accepted ready snapshot.

The viewer remembers its screen position, size, and maximized state across runs
in `~/.sd/vdiff-window.json` (respecting `-g profile.home=<dir>`). On startup it validates the
saved frame against the nearest monitor work area so windows from disconnected
or rearranged displays stay visible on screen. `View -> Reset position` and
`Ctrl+Shift+R` restore the window to its default centered bounds on the primary
monitor work area and persist that reset immediately.

The sidebar shows repository/source identity, the existing live source selector
when available, search, visible/total file count and a hierarchy grouped by
changelist and directory. Search matches paths or changelist names. Leaves retain
their full-inventory identity through filtering, refresh and source adoption.
Selecting another visible file reuses unchanged tree items during body adoption.
It preserves the sidebar's top item, pixel offset and expanded folders.
Search and inventory changes still rebuild the rendered hierarchy.
Captured records with the same path in different changelists present their
distinct content. The compact selected-file header retains its accessible
path/read-only state and draws a lock, basename and muted directory.

The bottom status uses the control font's measured text height and native edge
spacing. It reports Ready, Read-only or Loading for the current source.
The one-row summary exposes complete source errors, file notices and action
results through its tooltip and accessible text. Existing action prompts retain
their controls and guards.

Changes shows the actual changed rows with ten source rows of surrounding
context. Counted bars replace omitted ranges.
Click a bar, or use Tab to select a bar and Enter or Space to expand it.
Expansion reveals the original source rows. It survives theme and layout
changes, but resets when the file, source identity or source content changes.
All shows every row. An unchanged file
remains readable in either mode. The pane's UIA document describes the complete
current presentation, independent of viewport scrolling.

Dark is the initial native theme. The accessible sun/moon button and
Ctrl+Shift+L switch the frame, native controls, menus and diff text to a readable
light or dark palette using one shared layout. A theme change keeps the source,
file, filter, split mode, viewport, provider ranges and review state. This is
per-viewer state; no new settings store or runtime dependency is introduced.
The existing `State.theme` palette also supplies diff text and selection colors.
The renderer uses full red/green row fills, bright edge strips, quiet aligned
old/new gutters and lexical keyword, string, number and comment colors for
recognized source extensions. Other text retains the normal foreground.
Split view pairs old/new replacement rows and measures the taller half.
The right-edge overview uses the measured displayed rows, including wrapping
and context bars. Clicking its markers or track selects the nearest actual
change and scrolls to its clamped document position. Both themes use the same
row and navigation geometry. These local renderer features do not accept the
shell, clear the retained independent UIA timeout, or establish full parity.

The frame menu uses the same availability as the toolbar. A DirectWrite/Direct2D pane draws aligned source rows
and line numbers. The menu switches split and unified layouts. Captured
native mode is offline and read-only, and rejects viewerless `-w`.
The pane's real native context menu also provides Copy, Select all and source
details. Keyboard context-menu requests use the pane's screen rectangle;
pointer requests use their signed screen coordinates. Source-only commands
are disabled for unavailable-text notices. The toolbar and frame menu use
those same source and selection guards. Actions reuse the existing
selection/copy/dialog handlers after the owned popup has closed.
The captured pane has a native vertical scrollbar. Wheel, arrow keys,
Page Up/Down and Home/End use the same clamped viewport. Scroll extent comes
from DirectWrite row measurements and the pane client height, not a fixed
document-size limit. Selecting another file starts at its first row.
The UIA document remains the complete current presentation, independent of scrolling.
UIA visible ranges contain the labels of rows that intersect the measured
viewport. They change when the pane scrolls. They include complete labels
for partially visible rows, not character-level clipping of wrapped text.
Text ranges can scroll their first or last measured row into view. The
document range supports top and bottom alignment without changing endpoints.
UIA Paragraph movement and expansion use the document's LF-separated drawn
labels. Each paragraph retains its trailing separator. The last paragraph
ends at the document boundary. Empty documents keep a degenerate range.
UIA Line movement and expansion use the same DirectWrite layouts that paint
each label. Wrap ends come from GetLineMetrics and map to document UTF-8
offsets. A label's last visual line owns the following document LF.
Unsupported Format and Word units promote to Line, the next supported larger
unit; Page still promotes to Document. This does not add linguistic Word
segmentation.
The pane also publishes a UIA ScrollPattern with measured vertical extent,
percentage and view size. Percent, small-step and page requests use the same
native clamp. Invalid percentages and unsupported horizontal requests return
explicit UIA errors.

All cluster/bidi/ligature edge cases,
word movement and complete DPI
transitions remain incomplete. The pane document range exposes the drawn labels.
Live/history routes use the same bound native frame. Vdiff `-o` export is refused
without writing an artifact; use the existing DPK workflows. Captured/DPK
viewing on non-Windows returns an explicit native-requires-Windows error.
The PMv2 frame applies the suggested physical rectangle from `WM_DPICHANGED`.
The custom pane redraws at the message's x/y DPI and uses that scale for
physical-pixel to DIP conversion. A zero DPI reports an error. The supplied
message and raster-scale tests are not proof of an actual monitor transition,
complete native-control/font scaling or renderer recovery.

The captured UIA text tests cover tabs, supplementary Unicode characters,
combining spelling and bidi source order. On the tested Windows UIA path,
cross-process `GetText` truncates at the first embedded NUL, although the
provider retains the full text and returns a length-counted BSTR in-process.
The provider does not escape or remove NUL. For a returned BSTR that contains
NUL, it records the counted UTF-16 length, requested maximum and presentation
generation through the existing owned diagnostic callback. It records no
source spelling.
These entries use `event: "text-boundary"`; renderer recovery keeps its existing
event name.
Historical boundary probes recorded 17 code units at the production return
and five at the remote client. Historical endpoint navigation reached the
final source character after both NULs. These observations are not current
raw-NUL acceptance proof. The exact loss stage remains unknown. Earlier
Access-denied streams also remain unlocalized to a first failing Windows API.
The raw-NUL assertion is unchanged and deferred, not passed.
Diagnostic callback failures return an explicit
UIA error rather than a successful text result.

The non-NUL pane accessibility tests use one client test process per case.
The test runner still schedules cases concurrently. Each parent checks the
child's PID receipt, the exact test's completion and its final process exit.
A child crash remains a test failure, even if its assertions already passed.
This isolates a double free observed in Windows UIAutomationCore when remote
clients share a process. Application Verifier reproduced that fault with
standard Microsoft EDIT controls and no Soda code. Process isolation is a
test-harness mitigation, not a repair of Windows or proof of universal UIA
stability. The raw-NUL test and its assertions are unchanged.

Test clients explicitly reserve the one shared active desktop with a
session-local named Win32 mutex. Launch/admission, close/destruction and owned
termination participate; pointer/divider, modal-dialog and raster observation
intervals retain ownership. Ordinary remote UIA queries do not reserve it, and
libtest still schedules clients concurrently. The resource is thread-bound,
recursive for same-thread startup/cleanup, and never acquired by a production
viewer or held by an isolation parent waiting for its child. Waiting uses the
platform's infinite wait under the existing runner contract. An abandoned
owner is an explicit failure, with transferred ownership released and the
owned handle closed. This is resource scheduling, not general suite
serialization or a clipboard-contention repair.

Pane/raster launch admission also checks that the receipt-owned frame is
the foreground window. If needed it requests foreground activation once,
fences the native input queue, and checks the result. The reservation does
not grant Windows foreground permission. If that request is refused, the
test uses an authorized physical caption gesture, only after checking the
receipt PID, live frame, physical hit-test and native caption geometry.
The test places only its owned frame at the measured monitor work-area
origin. It reads current physical compositor bounds for each hit-test,
because a topmost request alone does not prove that the caption is exposed.
Temporary owned-only topmost state does not activate the frame and is
restored on exit. A single serial input stream carries fixed physical
coordinates for down/up and a distinct terminal move. Positive owned
foreground, the terminal physical cursor position and released native
capture/move-size are required before restoring the cursor and releasing
the reservation. No input-queue attachment, foreground permission grant,
session change or retry-until-green is used. Failure remains a failing test.

Native menu invocation waits for the actual owned popup to be destroyed and
its modal menu loop to end before another pointer or clipboard operation.
For Copy, the test also observes a changed clipboard sequence and released
clipboard ownership before reading the result. Popup destruction can precede
command dispatch, and a sequence change can precede CloseClipboard.
The test also checks disabled Copy's actual native enabled state and exact
Windows menu-provider error, cancels the owned menu, then positively proves
fresh Select all/Copy operations preserve both complete CRLF sources.
An exited receipt-owned viewer is diagnosed by PID, final exit and its own
native error log; thread zero is never queried as if it were that viewer.
Scroll-highlight restoration requires the independently measured physical
source rectangles to return to their original viewport before the unchanged
positive pixel oracle is sampled. Queue and compositor fences serve different
purposes; neither a sleep nor changed sampling coordinates is the oracle.

The positive two-client guard queries real UIA during a positively owned drag,
observes the contender waiting, finishes the retained source/highlight checks,
then releases the reservation and proves the contender acquires and launches
its owned viewer. PID/exact-test/final-exit and crash propagation remain checked.
The physical source-rectangle probe sets the MTA client's DPI context, checks
clipping to the real pane, absence offscreen and exact restoration through
ScrollIntoView without changing selection or source.

On Windows MSVC, `sd.exe` embeds an application-owned Common Controls v6 and
PerMonitorV2 manifest. Other targets do not receive MSVC linker arguments.

Run the independent native runner self-test on an interactive Windows desktop:

```text
cargo test -p soda-windows --test native_prerequisites --locked
```

It creates owned native tree/toolbar controls, queries them from a separate
MTA UIA client while the owner pumps messages, exercises system DirectWrite
and Direct2D, and destroys its owned window. It is not an ignored test.
The test requires a usable interactive Windows session.

After `cargo build --bin sd --locked`, run the public native launch test:

```text
cargo test -p soda-windows --test native_vdiff_shell --locked
```

It launches the committed capture outside a repository, inspects only the
receipt's process, invokes the menu, closes its frame and checks process exit.
This proves shell admission and owned close, not exact rendered text.

`cargo xtask ci` includes both new crates in workspace formatting, Clippy and
tests, and includes their source roots in the native semantic check. The
adapter's FFI obligations are recorded in `windows/FFI-SAFETY.md`.

The approved layout preserves the real Windows tree, menus, dialogs and toolbar.
The toolbar shows three connected mode selectors, change navigation and the
theme button. File and history navigation remain in Navigate. Refresh remains
in File and on F5.
