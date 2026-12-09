# JShot

> **Current behavior (supersedes older notes below):** tools are Pen 1, Arrow 2, Rectangle 3, Text 4, Number 5 and Mosaic 6; Pin (T), Copy (Ctrl), Save (S), Undo, Redo and Clear are configurable in Input schema, while Esc (cancel) and Shift (lock) are fixed. After selecting, dragging inside the area moves it until a tool is chosen. Left-click selects the window under the pointer; right-click exits; middle-click pins. A pinned image can be dragged, zoomed and edited in place (right-click or Space opens the capture toolbar on it; dragging with no tool moves the pin, and the annotations are written back into the same pin). The toolbar's right end shows the live selection size. All user-facing text is Chinese.

## Purpose

“Talk is cheap, show me the pic.”

Make visual feedback for coding agents faster to communicate: invoke from anywhere, capture, scribble, copy or pin, and paste into the agent.

## Product requirements

- **Blazing fast is the first principle.** Responsiveness takes precedence over visual effects, feature additions, and portability. No aesthetic improvement justifies slower drawing, invocation, or completion.
- Available through a global hotkey.
- Minimal, clean interface that does not interrupt the current workflow.
- Windows first; macOS and Linux support planned.
- Clipboard output; no direct agent integration required.

## Interaction design

### Before selection

- Left drag: select a screenshot region.
- Left click: select the monitor under the pointer.
- Right click: exit the capture, the same as Esc (the white blank canvas was removed).
- Freeze the screen immediately when the global hotkey is pressed.

### After selection

- Mouse or stylus: use the selected drawing tool.
- Number keys (`1`, `2`, `3`, etc.): select the corresponding tool.
- Hover over a selection border briefly: enable selection resizing.
- Space: use the selected tool at the pointer position.
  - Numbered-mark tool: place a new numbered mark.
  - Pen tool: hold Space while moving the mouse to draw.
- `Z`: undo.
- `Y`: redo.
- Enter: copy the resulting image to the clipboard and close the overlay (while unlocked).

### Canvas lock

Press Shift once to lock or unlock the canvas. Shift is fixed and reserved, ignores auto-repeat, and does not require holding. Each capture starts unlocked; lock state is not saved. Lock prevents mouse double-click, pen double-tap, and repeated Space completion; taps remain ordinary drawing input without waiting for gesture recognition. While locked, Enter and configured Copy/Cancel keys (Ctrl/Escape by default) are disabled. The quick toolbar's Copy and Cancel buttons remain available, using the existing completion path and retaining the capture if clipboard publication fails. Drawing, tool selection, history, clearing, and selection resizing remain available; toggling preserves active strokes and commits pending first-click ink without discarding it.

A black vector padlock matching toolbar stroke style appears inside the selected field's top-right corner. It is an indicator, does not intercept input, and is excluded from export. It fades in over 160 ms, stays visible while locked, and fades out over 100 ms; reversal continues from the current opacity. Windows' client-area animation preference disables these fades. Only the indicator animates; drawing and completion remain immediate. The existing capture timer repaints during fades and stops extra repaint requests when settled.

### At any point

- Escape: cancel and close while unlocked; use the toolbar Cancel button while locked.
- Global hotkey: initiate the workflow.
- Overlay shortcuts work with CJK input enabled. The overlay detaches its IME context so shortcut keys stay plain keys, without changing the user's input layout or IME mode; the context is attached only while a text annotation is being typed, so Chinese input works there.

## Prototype defaults — subject to user testing

- Export uses the current selection bounds, including resized blank canvases.
- `1` pen (default), `2` arrow, `3` rectangle, `4` numbered mark.
- Click-versus-drag threshold: 6 logical pixels of Manhattan movement.
- Border hover delay: 350 ms; a resize cursor appears, then left drag resizes.
- Annotations keep their screen positions when resizing; export clips them to selection bounds.
- Discrete Space actions ignore auto-repeat; pen strokes end on Space release.
- Attempt to restore the previous foreground window after completion or cancellation.

## Open interaction decisions

- Simultaneous mouse, keyboard, and stylus input behavior beyond ordinary single-input use.
- Stylus eraser support and qualification of real pressure-sensitive hardware.
- Accessibility and final toolbar placement.

## Implementation architecture

Use a shared Rust core with native implementations for each platform. Share the interface design and interaction behavior, not a bundled cross-platform UI renderer. Implement Windows first.

### Shared core

- Tool state, strokes, arrows, rectangles, and numbered marks.
- Selection geometry, undo/redo, and the input-action state machine.
- Drawing commands, style values, and export bounds.
- Use explicit coordinate conversions; keep OS handles and platform-specific coordinates out of the document model.

### Native platform responsibilities

- Windows, overlays, focus restoration, and tray integration.
- Capture, permissions, global shortcuts, clipboard formats, and mouse/stylus input.
- Rendering, text, and image encoding using operating-system facilities.
- Windows: Rust with Win32 and Direct2D / DirectWrite through the `windows` crate. The MVP captures SDR desktop pixels through GDI and encodes PNG through Windows Imaging Component. Clipboard output includes CF_DIB and PNG.
- macOS: native AppKit / Core Graphics integration; exact language bindings to be validated.
- Linux: native window-system integration and desktop portals; packaging and desktop support baseline to be validated.

### Reasons

- Keep the application small, responsive, clean, genuinely usable, and non-intrusive.
- Avoid shipping Python, Qt, Chromium, or another large application runtime.
- Rust keeps ordinary application logic memory-safe; isolate and review necessary unsafe platform API boundaries.
- Share behavior and visual specifications while respecting platform conventions and permissions.
- Accept more platform-specific implementation work in exchange for a smaller distribution and direct OS integration.
- The earlier Python prototype was already responsive in use. Migration is motivated by distribution size and native integration, not a demonstrated Python latency failure.

### Release-size rule

- Target each architecture-specific platform release at **less than 10 MB downloaded and less than 20 MB installed** (decimal MB).
- Measure the complete application, including bundled libraries and resources, not only the executable.
- Do not download an additional application runtime during installation. System-provided facilities are allowed; required Linux system packages must be documented.
- Publish debug symbols separately; avoid bundled fonts and large assets unless essential.
- Use release optimization, link-time optimization, and symbol stripping where supported; check artifact size automatically when release builds exist.
- Prove the Windows capture → annotate → clipboard flow within the budget before a full implementation.
- Prefer separate macOS architecture releases; universal binaries duplicate machine code and may exceed the budget.
- Define the Linux distribution/dependency baseline before promising portable bundles. A broadly self-contained AppImage may exceed the budget.
- These are acceptance targets, not measured claims. No native release artifact has established feasibility yet.

### Performance acceptance rule

Performance is a release-blocking requirement, not a tradeoff to balance against appearance. Drawing must stay immediate during rapid input, long continuous strokes, and many accumulated annotations. A perceptible regression from the pre-change version blocks acceptance of a change, even if the result looks better. Do not accept effects that cause the canvas to become progressively slower as a drawing grows.

Compare candidate changes with the pre-change executable on the same hardware, canvas size, display scaling, and input device. Check responsiveness both on an empty canvas and after sustained fast drawing and many strokes. Functional tests and static example images do not establish interactive performance. Record the comparison and resolve regressions before selecting or shipping a direction.

Stroke refinements must preserve the captured path. Do not use artificial position smoothing, prediction, or curve fitting to hide missing motion caused by slow input or rendering. Natural is the approved default: tapered endpoints and mild speed-based width variation for mouse drawing, with valid stylus pressure taking precedence over simulated pressure. Its behavior stays consistent across workloads. Clean remains a diagnostic comparison; Brush is retired. Performance fixes must also preserve handwriting detail, intentional corners, valid pressure data, undo/redo, selection geometry, and matching preview/export.

The user selected Natural and approved its speed/stress testing. See the measured results and approval for the evidence and remaining validation limits. This approval does not establish that every proposed numeric budget or hardware qualification has passed.

Keep stroke styling consistent across workloads. Do not automatically disable effects, change stroke styles, or switch to baseline styling under load. Reject an effect that cannot pass the performance evaluation; retain the accepted baseline until a candidate qualifies. Internal rendering caches may change how ink is drawn, but must not change its appearance or captured trajectory. See the reproduced failures and the proposed eval; the latter's numeric budgets remain proposals.

### Runtime behavior

- Resident process; keep disk I/O and image encoding out of the drawing path.
- Capture pixels and editable annotations remain separate until clipboard export.
- Measure invocation latency, stroke latency, memory use, and clipboard completion on real hardware.

### Platform risks to validate early

- Mixed-DPI and multiple-monitor coordinate mapping.
- HDR and protected-content capture restrictions.
- macOS screen-recording permission and application activation behavior.
- Linux Wayland capture/global-shortcut portals and compositor-dependent behavior.
- Image clipboard compatibility, contention, and ownership lifetime.
- Dependency licensing, native API safety, signing, and distribution obligations.

## Selected interface direction

The finalized Windows interface defaults to a compact dark rectangular toolbar with rounded corners, no perimeter outline, and no shadow. Ten 40-DIP cells contain vector icons for pen, arrow, rectangle, text, numbered mark, mosaic, pin, Copy, Save (to the system Downloads folder) and Cancel, followed by a live selection-size readout. Neutral fills identify the selected tool and hovered controls; periwinkle (`#5865D8`) colors selection borders and resize handles. The existing guidance surface uses the same dark treatment, a shorter persistent hint, and contextual tool descriptions on hover. Keyboard shortcuts, completion gestures, and toolbar placement remain unchanged.

Annotation defaults use refined coral ink (`#C74656`), rounded pen and arrow caps, finer arrows and rectangle outlines, and compact numbered markers. Number labels use system Segoe UI Semibold at 14 DIP, centered on their visible glyph bounds inside 24-DIP-high badges. Single digits 1–9 add small DPI-scaled optical corrections where their ink weight is asymmetric; balanced digits retain their measured placement. Labels of two or more digits retain visible-bounds centering without optical corrections. Badges widen for multiple digits with at least 8 DIP of horizontal space on each side of the visible numeral group. Cache number layouts for the renderer lifetime so ordinary pen updates do not repeat text measurement. Overlay rendering and clipboard export share these defaults. Existing toolbar icons and application icon assets remain unchanged. No animations or background sampling are added to the screenshot and annotation interface.

### Application icon

Preserve the approved JShot mark's geometry, palette, and proportions on every surface (the amber viewfinder-and-portrait mark in `assets/jshot.svg` replaced the original flower when the project was renamed). The embedded ICO includes native frames at common Windows scaled sizes to reduce desktop/Explorer resampling. The tray uses a separately owned icon loaded at Windows' small-icon dimensions, refreshed after display/settings changes or Explorer restart. The user accepts the subtle improvement from correct tray sizing; no alternate small-size artwork is used. Input schema remains excluded from the taskbar and Alt+Tab as decided in #14. See the icon specification.

### Appearance preference

The native tray menu provides a theme preference. The Theme submenu is replaced by a direct **Dark theme** toggle: checked means Dark, unchecked means Light. The flat menu contains **Input schema**, a separator, **Dark theme**, **Start at login**, **Save to local**, a separator, and **Quit**. Capture starts through the global shortcut; its redundant tray action is removed, keeping the ordinary menu compact. Startup state and error annotations remain visible. The notification-area tooltip shows only the product name **极限截图**, without a version, shortcut or menu instructions; the tray menu entries are Chinese (深色主题, 开机自启, 保存本地, 快捷键设置, 退出). Dark is the first-launch default. Changing the choice immediately repaints toolbar and guidance surfaces, text, icons, and control states without resetting a capture or its history. Copy has no special fill. Captured pixels, annotation styles, and clipboard export are independent of the interface theme. The native popup menu follows Windows styling and retains the standard left-side check marks; custom alignment was declined to avoid additional rendering complexity.

The preference lives in `%LOCALAPPDATA%\JShot\settings.toml`, using the TOML library already present in the build dependency graph. Read once at startup; create the folder and settings file only when the user changes the theme. Missing, invalid, or unreadable settings fall back to Dark. Save through a temporary file and replace the previous file after writing succeeds. A failed save leaves the new theme active for the session and displays an understandable error. Existing unrelated TOML values survive a theme update; comments and formatting may be rewritten. Malformed TOML is preserved rather than overwritten.

There is no registry setting for the theme or automatic system-theme mode. Settings remain when a portable executable is deleted; users can reset preferences by closing JShot and deleting the settings folder. Storage outside the executable folder is an intentional choice so read-only app folders and executable moves work.

This direction was selected after comparing Material, light macOS-inspired, and dark rectangular candidates with and without an outline. See the design comparison for references, verification, and remaining accessibility and display checks. This is a native Windows design; it does not add macOS support.

### Input schema

Left-clicking the notification-area icon opens Input schema (or raises it); it no longer toggles it closed. Right-click opens the tray menu; the global shortcut starts capture. The redundant Capture menu entry is removed.

The tray menu's **Input schema** entry opens a single native, draggable window with the selected compact A1 layout. It is not always on top. The active Dark or Light palette applies. Capture has an icon at the left and a right-aligned keycap. The tool icons sit on the first row and the finishing and history actions on the second, with editable keycaps underneath. The window shows primary keyboard shortcuts only, without a gesture guide or persistent action labels.

Input schema behaves as a floating tool window without a taskbar button or Alt+Tab entry. Escape no longer closes it, and Escape is reserved (it always cancels a capture), so it cannot be recorded. Focus loss only cancels recording; the window closes only through its X button (or Alt+F4), is hidden during a capture and reopens afterwards. Tab or clicking outside a keycap can cancel recording while keeping the window open. It remains draggable from all non-control areas, reusable, and not always on top. Keycaps, Reset, and Close retain their click targets; beginning a background drag cancels recording.

Clicking a keycap or activating it with the keyboard listens for a replacement. Icon-name and rebinding tooltips are omitted. Auto-repeat is ignored, and held keys must be released before being recorded. Tab traverses the keycaps, Restore defaults, and Close. Closing hides the window without quitting the tray app. Starting a capture cancels editing and hides the schema first. The custom window supports keyboard navigation with neutral focus fills and no colored focus outlines; a full UI Automation provider is not implemented.

Capture requires Ctrl, Alt, or Win plus a supported key. Overlay bindings are single keys; Space drawing, Enter completion, and mouse gestures remain fixed. Space, Enter, Tab, Shift, Alt, and Win are reserved as overlay bindings. Duplicate keys are rejected. An icon-only **Reset all shortcuts** control beside Close restores the input defaults, including Capture, while preserving theme and startup; it is disabled at defaults. These choices implement the selected preview and the user's subsequent Reset request.

The existing settings file gains an `[input]` table of virtual-key integers and Capture modifier flags. Read once at startup; a missing table uses defaults. Invalid input settings fall back together to defaults, preserving the source file. Edits and Reset save immediately through the same temporary-file replacement as theme updates, preserving unrelated TOML values. A replacement global shortcut is registered under an alternate ID before saving or releasing the current registration. Failed registration or save silently leaves the prior shortcuts active. Capture guidance updates after a successful edit. If a saved Capture shortcut is unavailable at startup, try the default for the session and report the fallback; if both registrations fail, report the conflict and stop. No file I/O is added to drawing.

The approved window measures 344 × 294 DIP. Keycap bounds use measured Segoe UI text widths, shared with hit testing. The title uses 12-DIP Semibold. The selected A header enlarges the logo from a 14-DIP to an 18-DIP nominal viewport, centered at (22, 25) DIP; the current JShot mark is drawn in a 20-DIP box at the same center so its visible extent matches. The title starts at x=40 DIP and moves down 4 DIP to share the Reset and Close controls' vertical center at y=25 DIP. Close always uses the normal foreground color. Reset uses that same color when available and remains muted grey when all shortcuts are at defaults, in both themes. Window dimensions, body layout, and control hit targets are unchanged. Input schema has no tooltips, focus descriptions, recording instructions, error text, or error-specific outlines. Invalid key presses are ignored while recording continues; the window keeps its fixed size. See the live visual verification and corrections.

Native rendering is checked in memory at 100%, 125%, 150%, and 200% scaling in both themes. Live tray entry, recording, rebinding persistence, Reset, dark/light rendering, and keyboard focus descriptions were checked at 200% scale using isolated preferences. Global hotkey contention, capture foreground restoration, and multi-monitor DPI transitions still need separate qualification.

### Clipboard completion

Completion publishes the rendered image as CF_DIB and advertises delayed PNG before closing the overlay. The clipboard remains locked until the overlay is hidden, preventing clipboard listeners from forcing PNG encoding while the overlay is still visible. PNG encoding then runs on a worker with an owned pixel snapshot and its own COM/WIC objects. The resident window publishes the result only while it owns that clipboard item.

Applications consuming bitmap data can paste immediately. An application requesting PNG before encoding finishes waits for that result through Windows delayed clipboard rendering. Copying something else discards the pending result; an old encoding job cannot overwrite newer clipboard contents. Quitting renders pending PNG while the clipboard owner window still exists, so completed output survives exit. PNG encoding failure leaves CF_DIB available. Failure to open or initially publish to the clipboard keeps the capture available for retry.

This moves compression out of visible completion; it does not reduce PNG encoding time or promise immediate paste into PNG-only consumers.

### Save to local

The native tray menu includes checkable **Save to local** immediately below **Start at login**. It is off by default. The `save_to_local` boolean persists in the existing settings TOML; unrelated preferences survive changes, and a failed preference write keeps the prior choice. Missing, invalid, or unreadable settings leave saving disabled. The theme label is **Dark theme**.

When enabled, each successful clipboard completion also saves that same owned, flattened image to the Windows Pictures known folder's `Screenshots` subfolder. The file includes current selected bounds, clipped annotations, and the screenshot, excluding controls. Canceled captures and failed initial clipboard publication create no image file. No Save As dialog or extra completion action is introduced. Create Screenshots only when saving. Use local time and names such as `Screenshot 2026-11-15 215736.png`; exclusive creation adds ` (2)`, ` (3)`, etc. when necessary and never overwrites an existing file.

PNG encoding and all image-file I/O occur on workers after the overlay closes. The clipboard and file workers share one owned pixel snapshot and a cached PNG result, so clipboard replacement cannot cancel a requested save and compression is not repeated. Clipboard ownership and delayed rendering stay independent. Normal Quit waits for outstanding saves. Save errors are reported without undoing successful clipboard output; encoding failures create no file, and failed writes attempt to remove their incomplete file. Turning the preference off affects future completions and never deletes existing files. Saved files remain until the user deletes them; redirected or synchronized Pictures folders follow Windows and the user's synchronization settings.

### Input schema transitions
Input schema fades in over 160 ms and out over 100 ms. Hover, keyboard focus, recording, and enabled-control colors blend over 60 ms using the selected ease-out curve, without moving or scaling the window. Shortcut actions and text update immediately. Close begins dismissal immediately and reject schema input during the remaining visual fade. Recording rules stay unchanged. Reopening interrupts dismissal from the current opacity; opening an already-visible schema does not replay its entrance. Starting capture cancels transitions and hides the schema synchronously before pixels are captured. Windows' client-area animation preference disables all schema transitions, and animation timers stop when idle or hidden. These timings were selected through the browser study and approved design; native changes were accepted by the user for finalization. An opening flash was reported separately; it could not be reliably reproduced on a fresh build, so no flash-specific correction was made. Screenshot and annotation controls remain animation-free except for the explicitly requested canvas lock indicator.

### Start at login

The native tray menu includes a checkable **Start at login** item. Startup is opt-in: launching JShot does not create or modify registration. Enabling writes a quoted, absolute path to the current executable as a `REG_SZ` value named `JShot` under `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`. No capture argument is included, so login starts only the resident tray app. Disabling deletes only that value, leaving other startup entries untouched. No administrator rights are required.

The menu rereads the registry whenever it opens, rather than persisting a second preference. Its check mark indicates registration exists, including an entry pointing to a previous executable location. If registration exists and its `StartupApproved\Run` record is recognized as disabled, the label becomes **Start at login (Disabled in Windows)** while remaining checked and selectable. Selecting it still removes registration. Without registration, the annotation is never shown, even if an old approval record remains. Approval is read-only and best-effort: absent, unreadable, malformed, or unknown records retain the ordinary label. This Windows registry format is undocumented; detection recognizes the known 12-byte binary record with a four-byte disabled state of `3`. JShot never changes Windows' approval state; users re-enable it in Task Manager if needed. Unreadable registration disables the item with a state-unavailable label and reports the error after the menu closes. Failed changes report an understandable error; reopening the menu always reads the actual state. Windows startup controls and policy may independently block execution. Portable users must disable startup before moving or deleting the executable, then enable it from the new location if needed. Theme reset does not affect startup.

## Experience refinement goals

JShot should make the capture → annotate → copy workflow immediately understandable, with minimal reading and configuration. These goals guide future work; they do not describe features already implemented.

- Users should be able to finish a capture while keeping the left hand in its keyboard working area and the right hand on the mouse, without reaching for Enter. Double-click completion is a candidate; single-click recognition and unintended drawing actions need discussion. Keyboard shortcuts remain available.
- Controls should communicate their purpose with minimal on-screen text. Use recognizable icons where they improve clarity; retain labels where they prevent ambiguity. Preserve discoverability and accessible names.
- Annotations should look clean, attractive, and coherent with the tool's visual design. Explore line-weight variation and color treatment for aesthetic quality while keeping the default workflow free of configuration.
- Interface quality should come from legibility, consistent spacing, alignment, and clear control states. Decorative shadows and animations are not a current priority.
- Blazing-fast invocation, drawing, and completion are non-negotiable. Refinements must preserve responsiveness and the existing release-size budget.


## Scope

This document records the product design and native architecture decision. The Windows MVP now implements the capture → annotate → clipboard workflow, resident tray integration, and the interaction defaults above. The document model is platform-independent Rust; Windows API calls are isolated in `src/windows/`. Release builds statically link the C runtime and embed an application icon, version information, and a per-monitor DPI awareness manifest. `tools/Package.ps1` builds the complete portable package and enforces the download and installed size budgets.

The earlier Python implementation remains locally as an interaction reference. Native macOS and Linux implementations, stylus eraser support, real stylus qualification, full toolbar accessibility, HDR handling, and broad multi-monitor validation remain future work. Windows integration and performance evidence are recorded in the removed validation notes.
