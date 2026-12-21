# <img src="assets/jshot.svg" width="40" height="40" align="top" alt=""> JShot 极限截图

[简体中文](README.md) | **English**

### Talk is cheap, show them the pic.

JShot is a blazing fast screenshot widget based on Rust, human- and agent-friendly, no hassle, no clutters. Screenshot, scribble, and paste into your agent, all done within 0.5s.

Explaining a misplaced button can take longer than fixing it. Press **Ctrl+Alt+A**, select the area, draw what you mean, and **double-click** or press **Ctrl** to copy, or press **S** to save to your Downloads folder. Paste the image into any chat, document, or issue that accepts images.

## Get started

The native MVP supports **Windows 11 x64**. Download the [latest release](https://github.com/NanJishen/jshot/releases), extract the ZIP, and run `JShot/jshot.exe`. It is a portable app using Windows graphics and image facilities; no additional application runtime is required. The executable is currently unsigned. macOS and Linux are planned.

### Build from source

Install [Rust](https://rustup.rs/) with the MSVC toolchain and the Visual Studio Build Tools **Desktop development with C++** workload, including a Windows SDK. From the repository:

```powershell
cargo build --locked --release
.\target\release\jshot.exe --capture
```

JShot stays in the notification area after you copy or cancel. Use **Ctrl+Alt+A** to capture again. Click its tray icon to open **Input schema**, or right-click it for **Dark theme**, **Start at login**, **Save to local**, **Input schema**, and **Quit** (the menu itself is in Chinese: 深色主题 / 开机自启 / 保存本地 / 圆角截图 / 快捷键设置 / 退出). If Windows hides the icon, look under the notification area's overflow arrow.

Launching the executable again opens the resident app. The default capture shortcut is **Ctrl+Alt+A**. You can change it through **Input schema** in the tray menu; JShot reports shortcuts that Windows cannot register.

### Input schema

Click the notification-area icon to view or change shortcuts in **Input schema** (the tray menu and the overlay are in Chinese). You can also right-click the icon and choose it. Click a keycap and press its replacement. The reset button next to the close button restores the defaults; if the default capture shortcut is taken by another app, the other keys are still reset and you are told. You can also use Tab to focus a keycap and Enter or Space to start editing; Tab or clicking empty space cancels the edit. The window closes only when you click its **X** button (or press Alt+F4): switching to another window, pressing Escape, or starting a capture does not dismiss it. If it was open when a capture began, it is hidden for the screenshot and reopens afterwards. The floating window stays out of the taskbar and Alt+Tab. Drag anywhere outside the keycaps, Reset, and Close controls to move it.

Capture accepts a key combined with Ctrl, Alt, or Win. The capture overlay uses single keys. Space drawing, Shift canvas lock, Enter completion, and mouse gestures remain fixed; Esc (always cancels), Space, Shift, Enter, and Tab cannot be reassigned. The window shows each action's primary shortcut. The restore icon beside Close resets all shortcuts, including Capture, without changing theme or startup preferences. It is disabled when the defaults are active.

Shortcuts save immediately to `%LOCALAPPDATA%\JShot\settings.toml`. Conflicts, unsupported keys, and failed saves silently leave the previous shortcuts active. If a saved global shortcut is unavailable at startup, JShot tries Ctrl+Alt+A, then Ctrl+Alt+S, and reports the fallback. If neither can be registered, it reports the conflict and exits. The controls below show defaults.

### Appearance and settings

Right-click the notification-area icon and toggle **Dark theme** (the tray menu is in Chinese: 深色主题 / 开机自启 / 保存本地 / 快捷键设置 / 退出). A check mark means Dark; unchecked means Light. Dark is the default; changes apply immediately, including during a capture. The theme changes the toolbar and guidance panels. Screenshots and copied annotations keep their original colors.

JShot saves theme, shortcut, and **Save to local** preferences in `%LOCALAPPDATA%\JShot\settings.toml` when you change them. If saving fails, the theme still applies for the current session and JShot reports the problem. Missing or invalid settings use Dark at startup.

To reset preferences, quit JShot and delete `%LOCALAPPDATA%\JShot`. This folder remains if you remove the portable executable; you can delete it yourself. Theme preferences do not use the registry.

### Start at login

Automatic startup is **off by default**. Right-click the notification-area icon and select **Start at login** to enable it. A check mark means the startup entry exists. Select it again to remove the entry. The menu reads the registration each time it opens, including after restarting JShot.

If the entry exists but Windows marks it disabled, the menu shows **Start at login (Disabled in Windows)** and keeps the check mark. You can still select it to remove the registration. To allow automatic launch without removing registration, re-enable JShot in **Task Manager → Startup apps**. JShot does not override that Windows choice. The annotation is never shown without registration; if Windows' disabled state cannot be detected, the usual label remains.

This creates only a per-user `JShot` value under `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`; no administrator rights are required. Login starts JShot quietly in the notification area. If Windows blocks reading or changing the entry, JShot reports the error; an unreadable state is shown as unavailable rather than unchecked.

The entry points to the executable's current location. Turn **Start at login** off before moving or deleting a portable copy. After moving it, run the new copy and enable the option again. Resetting theme preferences does not remove startup registration. Windows startup controls or organizational policy can still prevent the registered app from launching.

### Save to local

Right-click the notification-area icon and check **Save to local**, directly below **Start at login**. It is off by default and remembers your choice. While checked, each image you finish copying is also saved as a PNG in your Windows **Pictures\Screenshots** folder, for example `Screenshot 2026-11-15 215736.png`. JShot follows the Windows Pictures folder location, including redirection, and creates Screenshots if needed. If a filename already exists, it adds ` (2)`, ` (3)`, and so on instead of overwriting it.

The file contains the same selected area, annotations, and screenshot as the clipboard image, without the toolbar or selection handles. Canceled captures and unsuccessful copy attempts create no image file. Encoding and saving run in the background after completion; normal Quit waits for pending saves. If saving fails, JShot reports the problem; the image was still copied to the clipboard. Unchecking the option stops saving future captures; files already saved remain.

### Text recognition

After selecting an area, press **O** or click the toolbar's **Text recognition** button (right of Long screenshot). The text in the area is recognized and laid **right on top of the image** (live text): every line gets a faint periwinkle tint, and you can select words where they are:

- **Drag** to select text, across lines if you like; **double-click** to select a word (an English word, a run of Chinese characters, or one symbol); **Ctrl+A** selects everything; click empty space to clear the selection.
- **Ctrl+C** or **Enter** copies the selection, or all of the text when nothing is selected; the banner says how many characters were copied.
- **Esc**, right-click, or pressing **O** (the button) again leaves live text, as does choosing another tool. The area stays fixed meanwhile and other shortcuts are ignored, but the toolbar buttons still work (for example, copying the image).

The screenshot itself is recognized, without your annotations. Recognition runs on a worker thread, so the interface stays responsive; when nothing is found you are told so and the clipboard is left unchanged.

### Screenshot translation

After selecting an area, click the toolbar's **Screenshot translation** button (right of Text recognition; its icon is an A over a Chinese character) or press **F**. JShot recognizes the text in the area first, then **translates each paragraph and draws it back where it was**, in the colors of the original and sized to fit the space it came from (wrapped lines are joined first, so a sentence is translated as a whole).

- When live text is already shown, the button and **F** switch between the translation and the original; **Enter** copies all of the translation.
- The translation can be selected like recognized text: drag, double-click a word, Ctrl+A, then Ctrl+C (or Enter, which copies all of it when nothing is selected).
- The translation is part of the screenshot: the toolbar's copy, save and pin include it. Leaving live text removes it.
- It uses the free translation service built into Microsoft Edge (the same engine as Bing Translator), with no key or sign-up. It needs a network connection and only the recognized text is sent, never the image. The endpoint is unofficial and may stop working if Microsoft changes it; the banner then says why.
- Choose the language in the tray menu's **截图翻译** submenu: **自动中英互译** (Auto, the default; foreign text into Chinese, Chinese into English) or a fixed Simplified Chinese, English, Japanese or Korean. Text already in the target language is left alone.
- **F** is a fixed key, not part of Input schema; if you give F to another action, that action wins and the button still works.

Two engines are available, chosen in the tray menu's **文字识别** submenu:

- **System recognition (shown as 系统默认, the default)** uses the OCR built into Windows: offline, nothing to download, no extra size. It needs the "optical character recognition" capability of a matching language (usually present on Chinese and English Windows; you are told how to add it otherwise). Windows puts stray spaces between Chinese characters; JShot removes them.
- **High precision (PP-OCRv6)** runs the newest PaddleOCR generation, PP-OCRv6's multilingual detection and recognition models (the "small" tier), locally through ONNX Runtime, and is usually more accurate, especially on mixed Chinese and English text. The first time, choose **下载高精度模型** (about 44 MB). It downloads in the background while you keep working and switches to it automatically when done. The files live in `%LOCALAPPDATA%\JShot\ocr` (about 54 MB) and can be removed from the same submenu at any time. The download follows the system proxy settings, tries several mirrors (PyPI and its mirrors first, then ModelScope) and checks every file against its SHA-256, so a corrupted or tampered file is never used. The runtime is Microsoft's official ONNX Runtime and the models are the PP-OCRv6 ONNX files curated by RapidOCR. If this engine cannot run (for example the Visual C++ runtime is missing), JShot falls back to the system engine and says so.

### Screen recording

After selecting an area, click the toolbar's **Screen recording** button (right of Screenshot translation; its icon is a video camera). The capture closes and JShot records the area, mouse pointer included; a red ring marks the area and a small control strip sits next to it.

- **停止** (Stop) on the strip saves the video, **放弃** (Discard) throws it away. You can also press the capture shortcut again, or use **停止录屏并保存** in the tray menu.
- The video is an H.264 MP4 (30 fps, no audio) saved in your Windows **Downloads** folder as `JShot 录屏 <date> <time>.mp4`, and Explorer then selects it.
- The area must be at least 64 × 64 pixels (width and height are rounded down to even numbers). The ring and the strip are not recorded.
- Encoding uses the software H.264 encoder of the Media Foundation built into Windows, on a thread of its own so the interface never slows down; nothing is bundled.

## Capture and sketch

The screen freezes when you invoke JShot.

- **Left-drag:** hold the left mouse button and move to select a screenshot region. **Left-click:** select the window under the pointer (or the whole monitor when none). While you move the pointer, the window it is over is outlined automatically.
- **Right-click:** exit the capture, the same as **Esc** (ignored while the canvas is locked).
- After selecting, dragging inside the area moves it. Choose a drawing tool from the floating toolbar (or press its key) to draw with the mouse or ordinary pen input; choose the same tool again to go back to moving the area. Hover over a toolbar button to see its name and shortcut.
- Hover over an edge or corner for a moment, then drag to resize. Marks stay where you drew them; anything outside the selected area is left out of the copied image.
- **Double-click**, press **Ctrl** on its own, press **Enter**, or click the **Copy** button to copy and close. Then paste into your chat or document with **Ctrl+V**.
- Press **Esc** (fixed, not configurable), **right-click**, or click the toolbar's **Cancel** button to cancel and keep your previous clipboard.
- Press **T**, click the toolbar's **Pin** button (left of Copy), or click the **middle mouse button** to pin the finished image on the screen where you selected it and close the capture. Drag a pinned image to move it (it can be dragged past any screen edge), scroll the wheel over it to zoom (the point under the pointer stays put), and **right-click** it or press **Space** to edit it: the capture toolbar opens on the pinned image, with no dimming mask or selection frame. With no tool chosen, dragging moves the pin itself (the editor reopens when you let go); choose a tool to annotate it, with every tool available. Leaving the editor in any way (Esc, right-click, the pin key, middle-click, Copy or Save) writes the annotations back into the same pin; use Undo or Clear before leaving to discard them. Press **Esc** or double-click a pin to close it (click it first so it has focus for Esc and Space). The pin key can be changed in **Input schema**.
- Press **L** or click the toolbar's **Long screenshot** button (right of Pin) to stitch the scrollable content of the selected area (a web page, a document, a chat history) into one tall image. The area must be at least 80 × 150 pixels. The capture overlay then hides, a thin periwinkle frame outlines the area, and a small strip next to it (below by default) shows the stitched height and four icon buttons: **auto scroll** (a play icon), **copy**, **save** and **discard** (hover one and the strip says what it does). You can scroll with the mouse wheel yourself, down or back up; JShot takes a frame every 50 ms and aligns it automatically. Or click **auto scroll**: JShot moves the mouse to the middle of the area and turns the wheel one notch about every 0.1 s, the button turns into a pause icon and the strip says it is scrolling. It stops by itself when the picture stops changing (the end of the page, "reached the bottom"), when you click the button again, move the mouse away, or when frames keep failing to match. You can carry on by hand afterwards. **Copy** copies to the clipboard (and saves a PNG too when **Save to local** is on; **Enter** does the same), **save** saves a PNG to the Downloads folder and leaves the clipboard alone (if saving fails it is copied instead), **discard** throws it away (**Esc** does the same). If the strip says it cannot match the picture, you scrolled too fast or the page changed too much: slow down or scroll back to where it last worked. Sidebars that scroll on their own and sticky headers and footers do not stop the stitching (the part that scrolls most decides), but headers and footers may repeat in the result. Your annotations are not part of a long screenshot.
- Press **S** or click the toolbar's **Save** button to save a PNG to your Windows **Downloads** folder and close, leaving the clipboard unchanged.
- For longer drawing sessions, press **Shift** once to lock the canvas and again to unlock. While locked, double-clicks, pen double-taps, and repeated Space taps draw normally without finishing; Copy/Cancel keyboard shortcuts (including Enter and Escape) are disabled. Use the toolbar **Copy**, **Save** or **Cancel** button to finish. A black padlock fades in at the captured area's top-right corner, stays visible while locked, and fades out when unlocked. It is excluded from the copied image. New captures start unlocked.

The toolbar and selection handles stay out of the copied image. If copying fails because another app holds the clipboard, your drawing stays open so you can double-click, press Ctrl, or click Copy to retry.

## Controls

The toolbar buttons run from left to right:

| Button | What it does | Keyboard shortcut |
| --- | --- | --- |
| Pen (pencil) | Draw a freehand line: hold the left mouse button and move | `1` |
| Arrow | Drag from the arrow's tail to where you want it to point | `2` |
| Rectangle | Drag between two opposite corners to outline an area | `3` |
| Text (T) | Click inside the area, then type (Chinese input works). Enter or Esc finishes the text; click elsewhere to start another | `4` |
| Numbered mark (circled 1) | Click to place the next number | `5` |
| Mosaic (checkerboard) | Drag over an area to pixelate that part of the screenshot (marks you draw stay on top) | `6` |
| Pin (thumbtack) | Pin the finished image on the screen and close the capture | `T` or middle-click |
| Long screenshot (two stacked frames with a down arrow) | Scrolling capture of the selected area: its content scrolls automatically and is stitched into one tall image, which is copied | `L` |
| Text recognition (a T in scan corners) | Recognize the text in the selected area and show it over the image, where you can select and copy words in place (the engine is chosen in the tray menu's 文字识别 submenu) | `O` |
| Screenshot translation (A over a Chinese character) | Recognize the text in the area and translate it, drawn back where it was; selectable, and included when the image is copied or saved (target language: tray menu 截图翻译) | `F` |
| Screen recording (video camera) | Record the area to an MP4 in Downloads; Stop or Discard on the control strip | none |
| Copy (overlapping pages) | Copy the finished image and close the capture | `Ctrl` on its own or `Enter` |
| Save (download arrow) | Save the finished image as a PNG in your Windows **Downloads** folder and close the capture. The clipboard is left unchanged. If saving fails, the capture stays open so you can retry | `S` |
| Cancel (cross) | Close the capture without copying | `Esc` (fixed) or right-click |

You can click a tool or press its number key. The selected tool has a gray background; the toolbar's right end shows the live size of the selected area in pixels; with no tool selected, dragging inside the area moves it.

The other controls depend on whether you have selected an area:

| When | Input | Action |
| --- | --- | --- |
| Any time outside a capture | `Ctrl+Alt+A` | Open JShot and freeze the screen |
| Before selecting | Left-drag / left-click | Select an area / select the window under the pointer (whole monitor if none) |
| Any time during a capture | Right-click | Exit the capture, like `Esc` |
| Before selecting | Double-click | Copy the window under the pointer immediately |
| After selecting | Double-click | Copy the image and close |
| After selecting | Left-drag inside the area (no tool selected) | Move the selected area |
| After selecting | Hover on an edge or corner, then drag | Resize the selected area |
| After selecting | Pin key or middle-click | Pin the image on screen (drag to move, wheel to zoom, right-click/`Space` to edit and annotate it in place, `Esc`/double-click to close) |
| After selecting | `L` or the toolbar's long-screenshot button | Long screenshot of the area (auto-scroll and stitch) |
| After selecting | `O` or the toolbar's text-recognition button | Recognize the text in the area and select words on the image |
| After selecting | `Z` / `Y` | Undo / redo |
| After selecting | `R` | Clear all marks, keeping the area, background, and tool; undo with `Z` |
| During a capture | `Space` | Act like the left mouse button at the pointer: tap to click, or hold and move to drag |
| During a capture | Double-tap `Space` | Act like a double-click |
| During a capture | `Esc` | Cancel without copying (while typing text, the first Esc only finishes the text) |

Double-click quickly and keep the pointer nearly still. JShot uses its own short double-click timing, which may differ from your Windows setting. If the first click starts a mark, JShot removes that mark before copying. Double-click completion works inside or outside the selected area, except on toolbar buttons, while resizing, or while the canvas is locked. Mouse clicks, stylus taps, and Space taps are counted separately.

## Privacy and limitations

Your images stay yours. JShot works entirely on your device and never uploads an image. It only goes online when you choose to download the high-precision recognition model, to fetch the runtime and model files; text recognition itself always runs locally.

HDR captures may not reproduce on-screen colors accurately.

## License

JShot is available under the [MIT License](LICENSE).

### Acknowledgements

The long screenshot's "align by how the frames look" fallback follows the stitching ideas of [Koma](https://github.com/Kutius/koma) (MIT): sticky header, footer and idle sidebar detection, a coarse search refined on real pixels, the previous shift as a prior, and a runner-up check against repetitive lists.
