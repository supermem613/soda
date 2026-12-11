# Private Windows boundary

This crate is a private, statically linked adapter. The existing `soda-rs`
package and `soda-ui-contract` keep `unsafe_code = "forbid"`. Platform handles
and apartment-bound COM interfaces must not appear in their public interfaces.

## Captured native shell

`src/window.rs` is the only production module admitted for explained FFI by
the semantic checker. Every unsafe block needs a preceding `SAFETY` line.
All other adapter modules and safe crates retain the unsafe-block prohibition.
This source policy enforces explanation coverage, not correctness by itself.

The shell drawing/control helper remains an inline private `shell` module in
`window.rs`, within that same admission. Its menu item data points into stable
`Rc<MenuLabel>` allocations retained by `Chrome` until frame/menu teardown.
Each label owns its NUL-terminated text and bar/popup measurement identity.
Synchronous control messages copy or borrow local structures only for the call.
Owner drawing restores selected GDI objects before deleting owned pens/fonts.
Menu measurement selects a per-DPI native menu font only for its synchronous
measurement or drawing call, then restores the prior font before deletion.
Bundled ICO directory entries are bounds-checked before native resource loading.
Each loaded icon is drawn synchronously and destroyed before the helper returns.
Root-file headers do not pass an empty directory slice to path-ellipsis drawing.
Tree leaves retain full-inventory indices; group nodes use a distinct sentinel.
Unchanged rendered tree rows reuse their existing items during body adoption.
Caret selection is sent only when it changes, so ordinary selection does not
recreate handles or reset folder expansion and the sidebar viewport.
Theme changes repaint and remeasure owned controls without source adoption or
provider retirement. No new unsafe-module exemption or safe-core dependency is
introduced.

`soda_ui_contract::diff_layout` contains only safe source-row, fold, lexical-token and overview
geometry calculations. It owns no Windows handle or COM interface. The STA
creates each DirectWrite source layout from the source body. Document labels
retain their existing prefixes for UIA, while body-relative UTF-8/UTF-16
conversion supplies native hit ranges. Gutter and fold text cannot enter source
copy. Drawing effects retain target-owned COM brushes through their layouts.
The renderer releases these layouts with the render target on target loss.
Overview and fold input use the same DIP measurements as painting, after
physical input coordinates are converted with the pane's current DPI.

All-file scope retains one pane, DirectWrite document and text provider.
Measured runs, folds, change bands and source byte endpoints retain their file
owner. Headers and source notices have display positions but are not source
copy spans. Cross-file copy validates every exact source chunk before opening
the clipboard. File focus remains distinct from scroll position and selection.

File-body requests use the existing source actor and wake path. The typed reply
contains owned safe values, not HWNDs or borrowed source pointers. The STA
checks source identity, binding and inventory revisions, actual content epoch,
exact path/changelist and local request identity before adopting a body.
Retirement preserves an outstanding request until its reply drains, so a
retired read cannot cause a second concurrent background read. Body replies do
not mutate the selected-file actor contract or action/review drafts.
Loading source hits wait for selectable measured runs. Button-down checks the
clicked section's file owner. Epoch rejection invalidates an active byte anchor
even before it has a nonempty selection. Loading or epoch invalidation releases
capture only after checking this pane's HWND.

Sidebar viewport capture uses the control's pointer-sized TVM_GETITEMRECT
input convention in a stack-owned RECT. Synchronous messages borrow that
structure only during the call. Retained tree items are used only while the
tree inventory is unchanged. First-visible item, item offset and horizontal
position are restored after programmatic file focus. Tree hit testing checks
the clicked leaf before same-file header navigation.

1. `run_inner` initializes the STA before COM objects. The frame owns tree,
   toolbar, optional History source ComboBox, and pane HWNDs. Boxed `State`
   stays at a stable address while their window procedures can use userdata.
   Its destructor clears userdata before fields drop on normal exit, error and
   unwinding. `CBN_SELCHANGE` compares `lparam` to the owned ComboBox HWND.
   Programmatic `CB_SETCURSEL` during adopt runs with `applying_adopt` set so
   it does not submit a source request. Supervised live entry borrows the
   existing worker `JoinHandle` on the STA. The adapter converts that borrow
   to a wait `HANDLE` inside `window.rs` only. `MsgWaitForMultipleObjects`
   watches that handle with `QS_ALLINPUT`. A private observer thread also
   waits on a duplicated worker handle plus a stop event. Worker completion
   posts `EndMenu`, `WM_CANCELMODE`, dialog `WM_CLOSE`, and frame `WM_CLOSE`.
   The observer never destroys HWNDs. STA drop still destroys them. The
   observer joins before frame drop. `TrackPopupMenu` and `MessageBoxW` skip
   if the worker already exited. Failed `PostThreadMessage` is not the closer.
2. Callback dispatch is contained by `catch_unwind`. Failure reports to the
   viewer log and exits the message loop. It cannot unwind into Windows.
3. `WM_NOTIFY` reads only `NMHDR` until the tree-selection notification code
   establishes the larger `NMTREEVIEWW` layout. Tree text buffers are alive
   during synchronous insertion, which copies their text.
4. No mutable Rust borrow of the state spans window sizing, dispatch or
   destruction. Drawing owns a target-slot borrow only during Direct2D calls.
   The target-slot borrow ends before SetScrollInfo, which can synchronously
   resize the pane when scrollbar visibility changes.
5. Painting pairs BeginPaint/EndPaint and BeginDraw/EndDraw even on a drawing
   error. Source labels use explicit-length UTF-16 layouts, including NUL.
   Only D2DERR_RECREATE_TARGET from Resize/EndDraw discards the target and
   measured layouts for recreation. The slot borrow and local brush drop
   before EndPaint completes; InvalidateRect then queues the next real paint.
   Source/provider generation, selection and scroll are not retired. One
   pending recreation must reach successful EndDraw before another loss can
   schedule recovery; a failed recreated frame retains its HRESULT and stage
   as an explicit error. No retry loop or sleep is introduced. Earlier draw
   errors take precedence over EndDraw loss, and unrelated HRESULTs remain
   fatal. An owned diagnostic callback runs without a target-slot borrow and
   writes through the parent's durable stderr pipeline. Success is reported
   only after recreated EndDraw and scrollbar publication succeed.
   The target is released before WM_CLOSE or owner cleanup destroys its pane.

   ## Lazy RichEdit TOM Word engine

   The Word boundary helper is a passive native measurement path. It runs only
   when a UIA Word or Format operation first requests Word boundaries for a
   presentation. Its `OnceCell` is shared by all range clones for that
   presentation. Character, line, paragraph, page and document operations do not
   depend on this optional engine succeeding.

   1. The publishing STA loads `Msftedit.dll` with
      `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)`. It creates a hidden
      `RICHEDIT50W` popup with no `WS_VISIBLE` style. The control is never shown,
      focused, activated, foregrounded or sent input.
   2. `EM_GETOLEINTERFACE` returns an owned `IRichEditOle` pointer. The helper
      queries `ITextDocument` from that interface and uses only TOM ranges. No
      product UIA client is created for segmentation.
   3. The source is partitioned at U+0000, LF and CR. Each non-separator span is
      written with a counted `BSTR` through `ITextRange::SetText`; the helper then
      reads `Range(0, span_length).GetText()` and compares the returned counted
      UTF-16 units with the original span. The TOM story length must equal the
      checked original length plus its documented terminal story marker. Any
      mismatch is an explicit provider error. There is no user-entry limit or
      `EM_EXLIMITTEXT` call on this path.
   4. TOM Word movement starts at the span start and must make positive,
      contiguous, in-bounds progress to the span end. Every raw endpoint is
      converted through `TextSnapshot::to_utf8`; a surrogate or scalar-boundary
      failure is returned. Classification uses the original Rust scalar slice,
      not a copied Windows classification table.
   5. TOM interfaces are released before the hidden window is destroyed. The
      window is destroyed before the system module is unloaded. If `DestroyWindow`
      fails, the module is not unloaded because the HWND may still execute its
      module code. Primary operation errors and cleanup errors remain explicit;
      no cleanup failure is silently converted into a successful boundary result.
      HWNDs, COM interfaces and mutable visible-state borrows never cross the
      publishing STA boundary.
   Test-only completion-result substitution runs after actual Direct2D calls;
   it proves HRESULT handling, not physical GPU loss. Real HWND/STA fixtures
   use the existing active-desktop reservation only around their owned visible
   frame lifecycle; no input or activation is injected.
6. Only the owned frame is destroyed. COM objects drop before the apartment.
   The pane returns a server-side TextPattern from `WM_GETOBJECT`. Its document
   range is a snapshot of the drawn row labels. Ranges and their clones retain a COM
   reference to the publishing provider, not a borrowed State pointer. Their
   enclosing-element result returns that same provider. Captured text reports
   the UIA read-only attribute.
   The provider is disconnected on replacement, pane `WM_NCDESTROY` and in
   `State` drop. Context, word/line movement, complete DPI transition and
   action-service lifecycle acceptance are not implemented.
   Unchanged file/view presentations reuse the published provider. Provider-slot
   borrows end before disconnect calls, so external COM calls cannot reenter
   with a live mutable slot borrow.
   ServerSideProvider and UseComThreading advertise the provider's STA
   apartment. UIA callbacks must respect that COM threading model.
   Visible ranges use an owned label snapshot and byte boundaries from the
   measured drawing pass. The synchronized snapshot does not expose State.
   The lock ends before COM range construction. VT_UNKNOWN array insertion
   retains the range interface. UIA owns the returned array. Failed insertion
   destroys the array and reports insertion or cleanup failure.
   Range endpoint cells stay in the publishing STA. Target-range operations
   use windows-rs implementation identity and require the same publishing
   provider. Clones have separate cells. Endpoint crossing collapses the
   interval at the destination, preserving valid immutable-text boundaries.
   Character units use Uniscribe script analysis and native control
   classifications. Input and output buffers have explicit UTF-16 lengths.
   Signed API lengths are checked before binding calls. Script runs include
   the sentinel item and are checked against the allocated buffers.
   The provider caches immutable UTF-8 caret boundaries or the explicit
   extraction error. Clones share those boundaries, not native pointers.
   Expansion and movement use the same boundaries and preserve exact source
   spelling. No State borrow or synchronized viewport lock spans Uniscribe.
   Text-range scrolling reads owned measured row bounds, releases the
   snapshot lock and sends a payload-free position message to the pane in
   its publishing STA. The message uses the existing scroll clamp. No State
   pointer crosses COM and no mutable borrow spans native dispatch.
   Snapshot retirement precedes HWND destruction and provider disconnect.
   Presentation identity is a checked local generation, not label equality.
   Captured files are immutable; file/view replacement increments generation,
   clears selection/capture and retires the previous provider. Equal labels in
   different files cannot revive its ranges. Scroll and resize do not replace
   that generation. Saved-range reads/select reject retired generations.
   Each present side retains its own `IDWriteTextLayout`, checked text mapping,
   body/document offsets and column origin in STA-owned State. No layout COM
   interface enters the synchronized viewport. Native HitTestPoint supplies
   cluster endpoints, and HitTestTextRange supplies highlight/rectangle buffers.
   The first range call measures the exact buffer size; only its documented
   insufficient-buffer result is accepted, and the fill call must succeed.
   Body/column/viewport clipping excludes synthetic prefixes from highlights.
   Layouts are replaced/dropped on the STA and cleared before frame/render
   lifecycle destruction. The provider's synchronous native geometry/select
   request carries a checked index into an STA-local owned request registry,
   never an externally supplied pointer. Registry/viewport/layout borrows end
   before window dispatch; reentrant calls retain independent owned slots.
   Selection endpoints belong to the immutable publishing snapshot. UIA
   Single selection replaces the same native highlight; Add/Remove return
   explicit invalid-operation rather than success-shaped stubs. Empty reset
   selections do not withdraw Single support. Mouse capture is verified on the
   owner thread and released on button-up or presentation replacement.
   Clipboard copy extracts only intersecting source bodies on the selected
   side. UTF-16 spelling is terminated for CF_UNICODETEXT without normalization.
   GlobalAlloc uses moveable storage with checked byte size. Filling is bounded
   by that allocation; GlobalUnlock's zero lock-count/NO_ERROR result is
   distinguished from failure. Open/Empty/Set/CloseClipboard are paired and
   failures reported. Private `global_free` links `kernel32!GlobalFree` with
   the native ABI: NULL is success, a leftover handle is failure, and a true
   failure uses GetLastError. The windows 0.62.2 metadata wrapper inverts that
   NULL-success contract into Err(stale LastError). Clipboard refusal keeps
   the primary HRESULT and logs GetOpenClipboardWindow opener HWND/PID before
   cleanup. A NULL opener is unknown, not proof that no caller holds the
   clipboard. Cleanup success or failure comes from the corrected wrapper.
   Primary clipboard refusal stays fatal. Windows owns the allocation only
   after Set succeeds; otherwise our path frees it, including error cleanup.
   No source mutation, environment configuration, clipboard retry or
   subprocess is introduced.
   Whole-source selection reads the existing immutable old/new TextSnapshot,
   not synthesized row labels; blank lines/final CRLF are retained. Binary,
   patch-only and unavailable notices have no selectable source layouts.
   Sidebar capture belongs to the frame, not the pane, and is released on
   button-up/capture loss. DIPs are converted using the current native scale.
   Toolbar string lists have a double-NUL terminator and are copied during
   synchronous TB_ADDSTRINGW. Buttons dispatch to the existing tree-selection,
   view, source-selection and clipboard paths, with no second action engine.
   Control fonts belong to the STA. SystemParametersInfoForDpi writes into a
   size-checked NONCLIENTMETRICSW and CreateFontIndirectW copies its LOGFONT.
   Both controls receive a replacement before the old HFONT is deleted.
   Owner cleanup restores default fonts on any still-live children first.
   Font cleanup failure is written to the shared native cleanup receipt.
   Source-details text is owned and NUL-terminated for MessageBoxW; no state
   borrow, layout borrow or viewport lock spans its modal message loop.
   Context popups own their unattached HMENU through the existing Menu guard.
   Native modal dispatch holds no layout/provider/selection borrow. The popup
   is destroyed before its returned command reuses copy/select-all/details.
   Signed WM_CONTEXTMENU coordinates and the keyboard sentinel are decoded
   without storing borrowed message memory. Cancellation and API failure are
   distinguished using a cleared/read last-error value.
   Bounded proof covers the specified one-body span, native capture/focus,
   pointer/UIA highlight, scroll/resize retention and equal-label file/view
   retirement. The test-only pixel observer pairs UpdateWindow with successful
   DwmFlush before GetDC/GetPixel/ReleaseDC: native presentation completion,
   not a guessed delay, fences both baseline and highlight observations.
   No window/layout borrow or DC is held across that presentation fence.
   Full multiline copy, every shaped cluster, complete device/DPI
   transitions and parity remain unproved. Raw-NUL cross-process UIA remains
   the unchanged required failing case.
   ScrollPattern copies clamped position and measured extents into the owned
   snapshot before native scrollbar calls. The lock ends before reentry.
   The scalar scroll-position message returns an HRESULT. Provider callbacks
   report a failed native scroll instead of returning success.
7. Detached menu ownership transfers only after SetMenu succeeds. Class guards
   unregister only this adapter's registered classes after window destruction.
   Cleanup failures return to the caller. Launcher readiness failures stop
   and reap only the owned child, including file-removal and process-query errors.
8. Vertical scrolling runs only on the UI thread. Scroll extent uses measured
   DirectWrite row heights and the physical client height. SetScrollInfo copies
   its local SCROLLINFO. Thumb tracking reads the full 32-bit nTrackPos, not the
   truncated WM_VSCROLL high word. Wheel input uses the user's system preference
   and retains sub-notch deltas. Native key messages share the same clamp.
9. Frame `WM_DPICHANGED` reads the supplied RECT only during the synchronous
   callback and copies its values to SetWindowPos. Child sizing continues
   through the existing resize path. The rectangle test uses thread-local
   PMv2 awareness so its window coordinates are physical pixels, and restores
   the test thread's previous awareness on all exits.
   Owned nonzero x/y DPI values are updated before sizing. Drawing sets the
   render target DPI and uses the matching horizontal/vertical conversions.
   A failed initial DPI query or zero message scale returns an explicit
   error. The raster test proves the supplied message scale, not a real
   monitor transition.

    The STA text provider retains the same owned diagnostic callback by `Rc`,
    without retaining or borrowing `State`. For NUL-containing `GetText` returns,
    only the counted UTF-16 length, requested maximum and presentation generation
    reach the existing native process log. Source spelling is not logged.
    A callback failure becomes an explicit `E_FAIL` from the text operation.
    Local counted-BSTR and isolated client/owned-log tests distinguish the
    provider return from subsequent UIA transport and string decoding.

10. `tests/support/test_resource` is a private integration-test helper, not a
    production module or product API. The unpublished `soda-native-test-support`
    crate compiles this same helper for the core's Windows-only dev dependency.
    Core integration tests use its safe guard without importing Win32 bindings
    or weakening the core's unsafe-code prohibition. The support crate is empty
    on non-Windows targets.
    CreateMutexW's returned handle is owned; WAIT_OBJECT_0 establishes the
    calling thread's recursive kernel ownership. PhantomData<Rc<()>> prevents
    transfer to another thread. WAIT_TIMEOUT uses INFINITE under the existing
    runner watchdog, never a guessed retry count. WAIT_ABANDONED is a failing
    receipt, not successful recovery: its transferred ownership is released
    before CloseHandle. WAIT_FAILED preserves the thread error. Drop executes
    both release and close and checks each result. Product viewer/message
    threads never wait on this test resource. Launch/close/termination clients
    participate; passive UIA remains concurrent. Isolated-client parents never
    acquire it before waiting for a child. Synchronous owned WM_CLOSE dispatch
    keeps destruction inside the reservation and retains final-exit checks.

11. Pane-test viewer handles include query-limited access solely for the
    receipt-owned PID's final exit diagnostic. Invalid HWND/thread zero is
    reported with that viewer's log, never passed to GetGUIThreadInfo as a
    substitute current-thread observation. Native menu UIA Invoke completion
    does not imply popup/modal-loop completion: both are observed before the
    next operation. A disabled command is cancelled through its owned frame's
    WM_CANCELMODE; the test retains the exact error and positively proves
    subsequent menu selection/copy and viewer liveness.
12. Test-only caption activation uses PMv2 physical rectangles and
    WindowFromPhysicalPoint, with receipt ownership and HTCAPTION checked
    before any input. Owned-only topmost placement is restored by an RAII
    guard, including assertion failure. SendInput receives one serial vector
    whose down/up events carry immutable absolute virtual-desktop coordinates;
    a distinct owned-caption move is the input-stream terminal observation.
    Cursor restoration and desktop release follow positive owned foreground,
    terminal cursor and released capture/move-size. No global permission
    grant, foreign HWND gesture, input-queue attachment or production flag is
    involved. This is a normal authorized desktop gesture, not a claim that
    kernel reservation conveys Windows foreground permission.

`tests/native_vdiff_shell.rs` uses public file/stdin captures and a receipt-bound
process handle. Its guard stops that process on a failed test and closes the
handle. A separate startup-error check repeats the adapter on one thread to
exercise class, userdata and window cleanup. These tests do not prove rendered
text, accessibility or UI/action races.

## Native prerequisite test

`tests/native_prerequisites.rs` is an independent runner self-test, not the
product viewer or proof of viewer parity.

1. `Apartment` is created only after successful `CoInitializeEx`. It is dropped
   on the same thread, after that thread's COM interfaces.
2. `OwnedWindow` owns the parent HWND and its child tree and toolbar. The parent
   remains alive until the MTA automation client joins. Only the test's window
   is destroyed.
3. The MTA client receives integer representations of these HWNDs, not COM
   interfaces. It creates its own UIA client. The STA owner pumps messages
   while UIA queries the actual child controls.
4. `CompletionWake` posts a payload-free completion message on both success and
   unwinding. The channel owns the result. The owner joins the thread before
   it consumes the result and destroys the window.
5. DirectWrite receives the explicit UTF-16 slice length. Embedded NUL is not
   treated as a terminator. The vector owns the input for the entire call.
6. The Direct2D render target is released before the HWND. Its properties and
   output metrics remain valid for each synchronous FFI call.

Windows binding features, native control discovery, COM/UIA admission and a
DirectWrite/Direct2D smoke check are prerequisites only. They do not establish
exact Unicode selection, hit testing, accessibility text ranges, DPI
transitions, renderer recovery, or application close/action races.

## Windows `.dpk` shell association

`src/dpk_association.rs` owns the per-user Win32 registry and shell-notification
FFI for `sd vdiff -r` and `sd vdiff -u`. Every `HKEY` opened or created is
wrapped in an RAII `OwnedRegKey` that closes the handle on drop, all UTF-16
string inputs are NUL-terminated for the duration of each call, `RegQueryValueExW`
uses two-step buffer sizing, `ExtractIconExW` uses index `-1` with null icon
pointers to count resources without allocating `HICON` handles, and
`SHChangeNotify` passes null pointers for `SHCNE_ASSOCCHANGED`. No `HKEY` or
Win32 pointer crosses the `soda-windows` boundary.
