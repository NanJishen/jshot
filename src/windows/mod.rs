mod capture;
mod clipboard;
#[cfg(test)]
mod completion_tests;
mod download;
mod http;
#[cfg(test)]
mod icon_tests;
#[cfg(test)]
mod input_tests;
mod local_save;
mod longshot;
mod ocr_setup;
mod pin;
mod record;
mod render;
mod schema;
mod startup;
mod sysocr;

use crate::{
    document::{hit_edge, resize, Document, Point, Rect, Tool},
    input::{Action, Bindings},
    livetext::{Caret, Layer, TextLine},
    qr,
    settings::{self, OcrEngine, RoundedCorners, SaveToLocal, Theme, TranslateTarget},
};
use ::windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
            Gdi::*,
        },
        System::{Com::*, LibraryLoader::*},
        UI::{
            HiDpi::*,
            Input::{Ime::*, KeyboardAndMouse::*, Pointer::*},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
};
use std::{
    cell::RefCell,
    mem::size_of,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Mouse,
    Space,
    Pen,
}
#[derive(Clone, Copy)]
struct Click {
    point: Point,
    since: Instant,
    input: Input,
}
impl Click {
    fn matches(self, point: Point, input: Input, scale: f32) -> bool {
        self.input == input
            && self.since.elapsed() <= DOUBLE_CLICK_TIME
            && (point.x - self.point.x).abs() + (point.y - self.point.y).abs() < 6. * scale
    }
}

const TRAY: u32 = WM_APP + 1;
const HOTKEY: i32 = 0x4D59;
const DARK_THEME: usize = 3;
const QUIT: usize = 2;
const START_AT_LOGIN: usize = 5;
const INPUT_SCHEMA: usize = 6;
const SAVE_TO_LOCAL: usize = 7;
const OCR_SYSTEM: usize = 8;
const OCR_PRECISE: usize = 9;
const OCR_DOWNLOAD: usize = 10;
const OCR_REMOVE: usize = 11;
const RECORD_STOP: usize = 12;
const ROUNDED_CORNERS: usize = 13;
const PASTE_PIN: usize = 14;
/// Menu items 20..25 choose the screenshot translation language, in `TranslateTarget::ALL` order.
const TRANSLATE_TARGET: usize = 20;
/// Posted by the recognition worker thread when it has a result.
const OCR_DONE: u32 = WM_APP + 44;
/// Recognition result handed from the worker thread: text, plus a note when a fallback was used.
/// What to do with a finished long screenshot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LongShotEnd {
    Copy,
    Save,
    Discard,
}
/// Posted by the translation worker thread when it has a result.
const TRANSLATE_DONE: u32 = WM_APP + 45;
/// Translation result handed from the worker thread, with the epoch it was asked in.
type TranslateSlot = Arc<
    Mutex<
        Option<(
            u64,
            std::result::Result<Vec<crate::translate::Block>, String>,
        )>,
    >,
>;
type OcrSlot = Arc<Mutex<Option<std::result::Result<(Vec<TextLine>, Option<String>), String>>>>;
const SAVE_TIMER: usize = 2;
const RETRY_KEY: &str = "按 Enter 重试";
const RETRY_CLICK: &str = "点击复制按钮重试";
const HOTKEY_ALTERNATE: i32 = HOTKEY + 1;

#[derive(Default)]
struct TrayIcon(HICON);
impl TrayIcon {
    unsafe fn load(width: i32, height: i32) -> Result<Self> {
        let handle = LoadImageW(
            GetModuleHandleW(None)?,
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            width,
            height,
            LR_DEFAULTCOLOR,
        )?;
        Ok(Self(HICON(handle.0)))
    }

    unsafe fn small() -> Result<Self> {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
        let dpi = GetDpiForWindow(taskbar);
        let dpi = if dpi == 0 { GetDpiForSystem() } else { dpi };
        Self::load(
            GetSystemMetricsForDpi(SM_CXSMICON, dpi),
            GetSystemMetricsForDpi(SM_CYSMICON, dpi),
        )
    }
}
impl Drop for TrayIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

struct InputHints {
    toolbar: [String; 15],
    workflow: String,
    locked_workflow: String,
    // Shown while annotating a pinned image, whose frame is fixed.
    editing_workflow: String,
    // Shown while recognized text can be selected on the image.
    text_layer: String,
    selection: String,
}
impl InputHints {
    fn new(bindings: &Bindings) -> Self {
        Self {
            toolbar: [
                format!("画笔 · {} · 按住空格绘制", bindings.label(Action::Pen)),
                format!("箭头 · {} · 拖动指向", bindings.label(Action::Arrow)),
                format!("矩形 · {} · 拖动框选", bindings.label(Action::Rectangle)),
                format!("文字 · {} · 单击输入，Enter 完成", bindings.label(Action::Text)),
                format!("序号标记 · {} · 单击放置", bindings.label(Action::Number)),
                format!("打码 · {} · 拖动框选要遮挡的区域", bindings.label(Action::Mosaic)),
                format!("钉图到屏幕 · {} 或鼠标中键", bindings.label(Action::Pin)),
                format!(
                    "长截图 · {} · 手动滚动鼠标，自动拼接选区内容，Enter 完成",
                    bindings.label(Action::LongShot)
                ),
                format!(
                    "文字识别 · {} · 识别选区里的文字并复制",
                    bindings.label(Action::Ocr)
                ),
                "截图翻译 · F · 识别选区文字并翻译，直接盖回原位".to_string(),
                "扫描二维码 · 识别选区里的二维码，复制内容，是链接时可以打开".to_string(),
                "录屏 · 录制选区内的画面，保存为 MP4 到下载文件夹".to_string(),
                format!("复制图片并关闭 · {} 或 Enter", bindings.label(Action::Copy)),
                format!("保存图片到下载文件夹并关闭 · {}", bindings.label(Action::Save)),
                "取消截图 · 右键或 Esc".to_string(),
            ],
            workflow: format!(
                "拖动移动选区 · 选工具后绘制 · 双击或 {} 复制 · {} 保存 · {} 钉图 · {} 撤销 · Esc 取消 · Shift 锁定",
                bindings.label(Action::Copy),
                bindings.label(Action::Save),
                bindings.label(Action::Pin),
                bindings.label(Action::Undo)
            ),
            locked_workflow: format!(
                "画布已锁定 · Shift 解锁 · {} 撤销 · 使用工具栏复制、保存、钉图或取消",
                bindings.label(Action::Undo)
            ),
            editing_workflow: format!(
                "编辑贴图 · 拖动移动 · 选工具后标注 · {} 复制 · {} 保存 · {} 撤销 · {}、Esc 或右键完成",
                bindings.label(Action::Copy),
                bindings.label(Action::Save),
                bindings.label(Action::Undo),
                bindings.label(Action::Pin)
            ),
            text_layer: "拖动选择文字 · 双击选词 · Ctrl+A 全选 · Ctrl+C 或 Enter 复制（没选就复制全部）· F 截图翻译 · Esc 退出"
                .to_string(),
            // Nothing is shown before an area is chosen.
            selection: String::new(),
        }
    }
}
thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

#[derive(Clone, Copy)]
enum Gesture {
    Select { start: Point },
    Draw,
    Resize { original: Rect, edge: u8 },
    Move { original: Rect, start: Point },
}

// Collect visible, uncloaked top-level window frames in z-order (topmost first).
unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<RECT>);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }
    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        (&mut cloaked as *mut u32).cast(),
        size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }
    if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0 {
        return BOOL(1);
    }
    let mut class = [0u16; 32];
    let length = GetClassNameW(hwnd, &mut class).max(0) as usize;
    if matches!(
        String::from_utf16_lossy(&class[..length]).as_str(),
        "Progman" | "WorkerW"
    ) {
        return BOOL(1);
    }
    let mut rect = RECT::default();
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        (&mut rect as *mut RECT).cast(),
        size_of::<RECT>() as u32,
    )
    .is_err()
        && GetWindowRect(hwnd, &mut rect).is_err()
    {
        return BOOL(1);
    }
    if rect.right > rect.left && rect.bottom > rect.top {
        list.push(rect);
    }
    BOOL(1)
}

/// Recognized text laid over the screenshot, in overlay coordinates, with the current selection.
struct TextLayer {
    layer: Layer,
    anchor: Option<Caret>,
    caret: Option<Caret>,
    dragging: bool,
    last_click: Option<(Instant, Point)>,
    // The translation drawn over the text, as plain text for copying, while it is shown; the
    // layer then holds the translated lines (so they can be selected) and `original` the
    // recognized ones.
    translated: Option<String>,
    original: Option<Layer>,
}

// Shift the selection by the pointer delta without changing its size or leaving the screen.
fn translate(original: Rect, from: Point, to: Point, bounds: Rect) -> Rect {
    let dx = (to.x - from.x)
        .max(bounds.left - original.left)
        .min(bounds.right - original.right);
    let dy = (to.y - from.y)
        .max(bounds.top - original.top)
        .min(bounds.bottom - original.bottom);
    Rect {
        left: original.left + dx,
        top: original.top + dy,
        right: original.right + dx,
        bottom: original.bottom + dy,
    }
}
struct App {
    hwnd: HWND,
    previous: HWND,
    doc: Document,
    renderer: Option<render::Renderer>,
    theme: Theme,
    save_to_local: SaveToLocal,
    rounded: RoundedCorners,
    saves: local_save::Saves,
    bindings: Bindings,
    input_hints: InputHints,
    hotkey_id: i32,
    pixels: Vec<u8>,
    origin: POINT,
    full: Rect,
    scale: f32,
    visible: bool,
    pointer: Point,
    gesture: Option<Gesture>,
    click_start: Option<Click>,
    pending_click: Option<Click>,
    locked: bool,
    lock_fade: schema::motion::Tween<1>,
    lock_fading: bool,
    space: bool,
    pen_id: Option<u32>,
    pen_clock: u64,
    hover: Option<(u8, Instant)>,
    hint: String,
    tray: NOTIFYICONDATAW,
    tray_icon: TrayIcon,
    taskbar_created: u32,
    // The Input schema was open when the capture began, so it is reopened afterwards.
    schema_reopen: bool,
    // The overlay currently owns an IME context for typing text annotations.
    ime_on: bool,
    high_surrogate: u16,
    // The pinned image being edited; it is hidden meanwhile and restored or replaced afterwards.
    editing_pin: Option<HWND>,
    // A running long (scrolling) screenshot, which has no overlay of its own.
    longshot: Option<longshot::Session>,
    recorder: Option<record::Session>,
    ocr_engine: OcrEngine,
    ocr_busy: bool,
    ocr_slot: OcrSlot,
    // Live text: the recognized text, selectable in place, while it is shown.
    text_layer: Option<TextLayer>,
    translate_target: TranslateTarget,
    translate_busy: bool,
    translate_slot: TranslateSlot,
    // Bumped whenever live text ends, so a late translation is not shown on something else.
    translate_epoch: u64,
    // The translate button was pressed before live text existed: translate as soon as it does.
    translate_after_ocr: bool,
    // Visible top-level windows (top to bottom) captured when the overlay opens, in overlay coordinates.
    windows: Vec<Rect>,
    hover_window: Option<Rect>,
}
impl App {
    unsafe fn refresh_tray_icon(&mut self, message: NOTIFY_ICON_MESSAGE) {
        match TrayIcon::small() {
            Ok(icon) => {
                let mut tray = self.tray;
                tray.hIcon = icon.0;
                if Shell_NotifyIconW(message, &tray).as_bool() {
                    self.tray = tray;
                    self.tray_icon = icon;
                    return;
                }
                eprintln!("Could not refresh the JShot tray icon");
            }
            Err(error) => eprintln!("Could not load the JShot tray icon: {error}"),
        }
        if message == NIM_ADD {
            let _ = Shell_NotifyIconW(NIM_ADD, &self.tray);
        }
    }

    unsafe fn activate(&mut self) -> Result<()> {
        self.begin_capture(None)
    }
    /// Start a capture. With `editing`, the pinned image in that window is drawn into the frozen
    /// screen and pre-selected, so the capture toolbar can keep annotating it.
    unsafe fn begin_capture(&mut self, editing: Option<HWND>) -> Result<()> {
        if self.visible || self.longshot.is_some() || self.recorder.is_some() {
            return Ok(());
        }
        // The window must not appear in the screenshot; it comes back when the capture ends.
        self.schema_reopen = schema::visible();
        schema::hide();
        self.previous = GetForegroundWindow();
        self.origin = POINT {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
        };
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let started = Instant::now();
        self.pixels = capture::Surface::capture(self.origin.x, self.origin.y, width, height)?;
        self.full = Rect::between(Point::default(), Point::new(width as f32, height as f32));
        let edit_area = editing.and_then(|window| {
            pin::draw_into(window, &mut self.pixels, width, height, self.origin)
        });
        // Remember window frames now, while the overlay is hidden, for hover and click selection.
        let mut frames: Vec<RECT> = Vec::new();
        let _ = EnumWindows(
            Some(collect_window),
            LPARAM(&mut frames as *mut Vec<RECT> as isize),
        );
        self.windows = frames
            .into_iter()
            .map(|frame| {
                Rect {
                    left: (frame.left - self.origin.x) as f32,
                    top: (frame.top - self.origin.y) as f32,
                    right: (frame.right - self.origin.x) as f32,
                    bottom: (frame.bottom - self.origin.y) as f32,
                }
                .clamp(self.full)
            })
            .filter(|frame| frame.width() >= 1. && frame.height() >= 1.)
            .collect();
        self.pointer = self.cursor();
        self.hover_window = self.window_at(self.pointer);
        let monitor = MonitorFromPoint(
            POINT {
                x: self.pointer.x as i32 + self.origin.x,
                y: self.pointer.y as i32 + self.origin.y,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        self.scale = x as f32 / 96.;
        SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            self.origin.x,
            self.origin.y,
            width,
            height,
            SWP_NOACTIVATE,
        )?;
        self.renderer = Some(render::Renderer::new(
            self.hwnd,
            width as u32,
            height as u32,
            &self.pixels,
            self.scale,
            self.theme,
        )?);
        self.pen_id = None;
        self.pen_clock = 0;
        self.doc = Document::default();
        self.reset_lock();
        self.gesture = None;
        self.click_start = None;
        self.pending_click = None;
        self.hover = None;
        self.space = false;
        self.hint.clear();
        self.drop_text_layer();
        if let (Some(window), Some(area)) = (editing, edit_area) {
            let frame = Rect {
                left: (area.left - self.origin.x) as f32,
                top: (area.top - self.origin.y) as f32,
                right: (area.right - self.origin.x) as f32,
                bottom: (area.bottom - self.origin.y) as f32,
            }
            .clamp(self.full);
            if frame.width() >= 1. && frame.height() >= 1. {
                self.doc.select(frame);
            }
            self.editing_pin = Some(window);
            // The pin itself is being edited: no dimming mask or selection frame around it.
            if let Some(renderer) = &self.renderer {
                renderer.frameless.set(true);
            }
            let _ = ShowWindow(window, SW_HIDE);
        }
        self.visible = true;
        let _ = ShowWindow(self.hwnd, SW_SHOW);
        let _ = SetForegroundWindow(self.hwnd);
        let _ = SetFocus(self.hwnd);
        SetTimer(self.hwnd, 1, 30, None);
        self.repaint();
        eprintln!("Capture ready in {} ms", started.elapsed().as_millis());
        Ok(())
    }
    unsafe fn close_overlay(&mut self) {
        // Any way of leaving the editor keeps the annotations: write them into the pin first.
        self.commit_pin_edit();
        self.drop_text_layer();
        self.visible = false;
        self.reset_lock();
        self.click_start = None;
        self.pending_click = None;
        self.gesture = None;
        self.space = false;
        self.pen_id = None;
        self.pen_clock = 0;
        self.doc = Document::default();
        let _ = ReleaseCapture();
        let _ = KillTimer(self.hwnd, 1);
        // Restore while we still own foreground activation rights; hiding first can transfer them.
        if !self.previous.is_invalid() && IsWindow(self.previous).as_bool() {
            let _ = SetForegroundWindow(self.previous);
        }
        let _ = ShowWindow(self.hwnd, SW_HIDE);
        self.renderer = None;
        self.pixels.clear();
        self.pixels.shrink_to_fit();
        // The pin being edited comes back, carrying the annotations written into it above.
        if let Some(window) = self.editing_pin.take() {
            if IsWindow(window).as_bool() {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            }
        }
        if std::mem::take(&mut self.schema_reopen) {
            if let Err(error) = schema::open(self.hwnd, self.theme, &self.bindings) {
                eprintln!("Could not reopen Input schema: {error}");
            }
        }
    }
    fn reset_lock(&mut self) {
        self.locked = false;
        self.lock_fade = schema::motion::Tween::new([0.], Instant::now());
        self.lock_fading = false;
    }
    /// Pick a drawing tool; picking the active tool again returns to dragging the selection.
    fn choose_tool(&mut self, tool: Tool) {
        self.drop_text_layer();
        self.doc.finish();
        if self.doc.drawing && self.doc.tool == tool {
            self.doc.drawing = false;
        } else {
            self.doc.tool = tool;
            self.doc.drawing = true;
        }
    }
    fn toggle_lock(&mut self) {
        self.flush_click();
        self.click_start = None;
        self.locked = !self.locked;
        self.hint = if self.locked {
            self.hint.replace(RETRY_KEY, RETRY_CLICK)
        } else {
            self.hint.replace(RETRY_CLICK, RETRY_KEY)
        };
        self.lock_fade.retarget(
            [f32::from(self.locked)],
            if self.locked {
                schema::motion::OPEN
            } else {
                schema::motion::CLOSE
            },
            Instant::now(),
        );
        if !schema::animations_enabled() {
            self.lock_fade.settle();
        }
        self.lock_fading = self.lock_fade.active(Instant::now());
    }
    fn copy_failure_hint(&self, error: &str) -> String {
        let retry = if self.locked { RETRY_CLICK } else { RETRY_KEY };
        format!("复制失败，图片已保留。{retry}。{error}")
    }
    fn flush_click(&mut self) {
        if self.pending_click.take().is_some() {
            self.doc.finish();
        }
    }
    fn discard_click(&mut self) {
        if self.pending_click.take().is_some() {
            // Keep the first click visible but uncommitted until recognition resolves.
            // Dropping it preserves both earlier annotations and the redo history.
            self.doc.active = None;
        }
    }
    unsafe fn copy(&mut self) {
        self.flush_click();
        if self.doc.selection.is_none() {
            return;
        }
        self.doc.finish();
        let started = Instant::now();
        let result = self
            .renderer
            .as_ref()
            .unwrap()
            .export(&self.doc, &self.pixels, self.full)
            .and_then(|surface| surface.to_clipboard_rounded(self.hwnd, self.corner_radius()));
        match result {
            Ok(publication) => {
                eprintln!(
                    "Clipboard bitmap ready in {} ms",
                    started.elapsed().as_millis()
                );
                self.close_overlay();
                clipboard::start_encoding();
                let image = self.save_to_local.0.then(|| publication.0.clone());
                drop(publication);
                if let Some(image) = image {
                    match self.saves.start(image) {
                        Ok(()) => {
                            SetTimer(self.hwnd, SAVE_TIMER, 100, None);
                        }
                        Err(error) => Self::save_errors(&[error.to_string()]),
                    }
                }
            }
            Err(error) => {
                eprintln!("Clipboard copy failed: {error}");
                self.hint = self.copy_failure_hint(&error.to_string());
                self.repaint();
            }
        }
    }
    /// Save the annotated image to the system Downloads folder, then close the overlay.
    /// The clipboard is left untouched; on failure the overlay stays open so the user can retry.
    unsafe fn save_download(&mut self) {
        self.flush_click();
        if self.doc.selection.is_none() {
            return;
        }
        self.doc.finish();
        let result = self
            .renderer
            .as_ref()
            .unwrap()
            .export(&self.doc, &self.pixels, self.full)
            .and_then(|surface| surface.to_image_rounded(self.corner_radius()))
            .map_err(|error| error.to_string())
            .and_then(|image| local_save::save_to_downloads(&image));
        match result {
            Ok(path) => {
                eprintln!("Saved image: {}", path.display());
                self.close_overlay();
            }
            Err(error) => {
                eprintln!("Save to Downloads failed: {error}");
                self.hint = format!("保存失败，图片已保留。{error}");
                self.repaint();
            }
        }
    }
    /// Keys while a text box is open: Enter or Esc finishes it, everything else is typed via WM_CHAR.
    unsafe fn text_key(&mut self, key: usize) {
        if matches!(key, 0x0d | 0x1b) {
            self.doc.finish();
            self.repaint();
        }
    }
    unsafe fn text_char(&mut self, unit: u32) {
        let Some(annotation) = self.doc.active.as_mut().filter(|a| a.tool == Tool::Text) else {
            return;
        };
        match unit {
            0x08 => {
                annotation.text.pop();
            }
            unit if unit < 0x20 => return,
            0xd800..=0xdbff => {
                self.high_surrogate = unit as u16;
                return;
            }
            0xdc00..=0xdfff => {
                let pair = [self.high_surrogate, unit as u16];
                if let Some(Ok(ch)) = char::decode_utf16(pair).next() {
                    annotation.text.push(ch);
                }
            }
            unit => {
                if let Some(ch) = char::from_u32(unit) {
                    annotation.text.push(ch);
                }
            }
        }
        self.repaint();
    }
    /// Give the overlay the system IME only while text is being typed, so shortcut keys stay plain keys.
    unsafe fn sync_text_ime(&mut self) {
        let editing = self.visible && self.doc.editing_text();
        if editing != self.ime_on {
            // 0x10 is IACE_DEFAULT: restore the default input context.
            let _ =
                ImmAssociateContextEx(self.hwnd, HIMC::default(), if editing { 0x10 } else { 0 });
            self.ime_on = editing;
        }
        if !editing {
            return;
        }
        let Some(annotation) = self.doc.active.as_ref() else {
            return;
        };
        let width = self
            .renderer
            .as_ref()
            .and_then(|r| r.text_extent(&annotation.text, annotation.width * 7.).ok())
            .map_or(0., |(width, _)| width);
        let himc = ImmGetContext(self.hwnd);
        if !himc.is_invalid() {
            let form = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: POINT {
                    x: (annotation.points[0].x + width) as i32 + 2,
                    y: annotation.points[0].y as i32,
                },
                rcArea: RECT::default(),
            };
            let _ = ImmSetCompositionWindow(himc, &form);
            let _ = ImmReleaseContext(self.hwnd, himc);
        }
    }
    fn window_at(&self, p: Point) -> Option<Rect> {
        self.windows.iter().copied().find(|frame| frame.contains(p))
    }
    /// Pin the finished image to the screen at its original position, then close the capture.
    /// Write the annotations drawn while editing a pin back into that pin's image.
    unsafe fn commit_pin_edit(&mut self) {
        let Some(window) = self.editing_pin else {
            return;
        };
        self.doc.finish();
        let Some(selection) = self.doc.selection else {
            return;
        };
        if self.doc.annotations.is_empty() {
            return;
        }
        let surface = self
            .renderer
            .as_ref()
            .and_then(|r| r.export(&self.doc, &self.pixels, self.full).ok());
        if let Some(surface) = surface {
            pin::replace_image(
                window,
                surface,
                self.origin.x + selection.left as i32,
                self.origin.y + selection.top as i32,
            );
        }
    }
    /// The BGRA pixels of the selected area of the screenshot itself, without the marks drawn on it.
    fn selection_pixels(&self, selection: Rect) -> Vec<u8> {
        let (left, top) = (selection.left as usize, selection.top as usize);
        let (width, height) = (selection.width() as usize, selection.height() as usize);
        let stride = self.full.width() as usize * 4;
        let mut crop = Vec::with_capacity(width * height * 4);
        for row in 0..height {
            let start = (top + row) * stride + left * 4;
            crop.extend_from_slice(&self.pixels[start..start + width * 4]);
        }
        crop
    }
    /// Read the text in the selected area (the screenshot itself, without the marks drawn on it)
    /// and copy it to the clipboard. The recognition runs on a worker thread.
    unsafe fn recognize_text(&mut self) {
        self.flush_click();
        if self.text_layer.is_some() {
            // Pressing the button again leaves live text.
            self.exit_text_layer();
            return;
        }
        if self.ocr_busy {
            return;
        }
        let Some(selection) = self.doc.selection else {
            return;
        };
        let (width, height) = (selection.width() as usize, selection.height() as usize);
        if width < 8 || height < 8 {
            self.hint = "选区太小，无法识别文字".to_string();
            self.repaint();
            return;
        }
        let crop = self.selection_pixels(selection);
        self.ocr_busy = true;
        self.hint = "正在识别文字…".to_string();
        self.repaint();
        let (engine, slot, window) = (self.ocr_engine, self.ocr_slot.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let result = ocr_setup::read_text(engine, &crop, width as i32, height as i32);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(result);
            }
            unsafe {
                let _ = PostMessageW(HWND(window as _), OCR_DONE, WPARAM(0), LPARAM(0));
            }
        });
    }
    unsafe fn finish_recognition(&mut self) {
        self.ocr_busy = false;
        let translate = std::mem::take(&mut self.translate_after_ocr);
        let Some(result) = self.ocr_slot.lock().ok().and_then(|mut slot| slot.take()) else {
            return;
        };
        match result {
            Ok((lines, note)) => {
                let mut layer = Layer::new(lines);
                let selection = self.doc.selection.filter(|_| self.visible);
                if layer.is_empty() {
                    self.hint = "没有识别到文字".to_string();
                } else if let Some(selection) = selection {
                    // Live text: the words can now be selected where they are on the image.
                    layer.shift(selection.left, selection.top);
                    self.hint = note.unwrap_or_default();
                    self.text_layer = Some(TextLayer {
                        layer,
                        anchor: None,
                        caret: None,
                        dragging: false,
                        last_click: None,
                        translated: None,
                        original: None,
                    });
                    if translate {
                        self.translate_layer();
                    }
                } else {
                    // The capture was closed meanwhile: keep the result by copying all of it.
                    let text = layer.all_text();
                    let _ = clipboard::set_text(self.hwnd, &text);
                }
            }
            Err(error) => {
                self.hint = "文字识别失败".to_string();
                show_error(&format!("文字识别失败。\n\n{error}"));
            }
        }
        if self.visible {
            self.repaint();
        }
    }
    fn sync_text_overlay(&self) {
        let Some(renderer) = &self.renderer else {
            return;
        };
        renderer.set_text_overlay(self.text_layer.as_ref().map(|state| render::TextOverlay {
            // The original text is covered while its translation is shown.
            lines: if state.translated.is_some() {
                Vec::new()
            } else {
                state.layer.boxes()
            },
            selected: match (state.anchor, state.caret) {
                (Some(a), Some(b)) => state.layer.highlights(a, b),
                _ => Vec::new(),
            },
        }));
    }
    /// Leave live text, taking any translation off the screenshot with it.
    fn drop_text_layer(&mut self) {
        self.text_layer = None;
        self.translate_epoch += 1;
        if let Some(renderer) = &self.renderer {
            renderer.clear_translation();
        }
    }
    unsafe fn exit_text_layer(&mut self) {
        self.drop_text_layer();
        self.hint.clear();
        self.repaint();
    }
    unsafe fn layer_down(&mut self, p: Point) {
        let (margin, near) = (3. * self.scale, 6. * self.scale);
        let Some(state) = self.text_layer.as_mut() else {
            return;
        };
        let now = Instant::now();
        let double = state.last_click.is_some_and(|(at, q)| {
            now.duration_since(at) < Duration::from_millis(400)
                && (p.x - q.x).abs() + (p.y - q.y).abs() < near
        });
        state.last_click = Some((now, p));
        if !state.layer.is_over_text(p.x, p.y, margin) {
            state.anchor = None;
            state.caret = None;
            state.dragging = false;
        } else if double {
            if let Some((start, end)) = state.layer.word_at(p.x, p.y) {
                state.anchor = Some(start);
                state.caret = Some(end);
            }
            state.dragging = false;
        } else {
            let caret = state.layer.caret_at(p.x, p.y);
            state.anchor = caret;
            state.caret = caret;
            state.dragging = true;
        }
        self.hint.clear();
        self.repaint();
    }
    unsafe fn layer_move(&mut self, p: Point) {
        if let Some(state) = self.text_layer.as_mut() {
            if state.dragging {
                state.caret = state.layer.caret_at(p.x, p.y);
            }
        }
        self.set_cursor();
        self.repaint();
    }
    unsafe fn layer_up(&mut self) {
        if let Some(state) = self.text_layer.as_mut() {
            state.dragging = false;
            // A click without a drag only clears the selection.
            if state.anchor == state.caret {
                state.anchor = None;
                state.caret = None;
            }
        }
        self.repaint();
    }
    /// Copy the selected text, or all of it when nothing is selected.
    unsafe fn copy_layer_text(&mut self) {
        let Some(state) = &self.text_layer else {
            return;
        };
        let text = match (state.anchor, state.caret) {
            (Some(a), Some(b)) if a != b => state.layer.text(a, b),
            // Nothing selected: all of the translation, one paragraph per line.
            _ => state
                .translated
                .clone()
                .unwrap_or_else(|| state.layer.all_text()),
        };
        if text.is_empty() {
            return;
        }
        let count = text.chars().count();
        self.hint = match clipboard::set_text(self.hwnd, &text) {
            Ok(()) => format!("已复制 {count} 个字符"),
            Err(error) => format!("无法写入剪贴板：{error}"),
        };
        self.repaint();
    }
    unsafe fn layer_key(&mut self, key: usize) {
        let control = GetKeyState(0x11) < 0;
        match key {
            0x1b => self.exit_text_layer(),
            0x41 if control => {
                if let Some(state) = self.text_layer.as_mut() {
                    if let Some((start, end)) = state.layer.everything() {
                        state.anchor = Some(start);
                        state.caret = Some(end);
                    }
                }
                self.repaint();
            }
            0x43 if control => self.copy_layer_text(),
            0x0d => self.copy_layer_text(),
            0x46 if !control && self.bindings.action(key as u16) != Some(Action::Ocr) => {
                self.translate_layer()
            }
            _ if self.bindings.action(key as u16) == Some(Action::Ocr) => self.exit_text_layer(),
            _ => {}
        }
    }
    /// The toolbar button and its key: recognize the text first when live text is not shown yet,
    /// then translate it in place; with live text shown it switches between translation and
    /// original.
    unsafe fn translate_action(&mut self) {
        self.flush_click();
        if self.text_layer.is_some() {
            self.translate_layer();
            return;
        }
        if self.ocr_busy {
            self.translate_after_ocr = true;
            return;
        }
        self.translate_after_ocr = true;
        self.recognize_text();
        // Recognition did not start (the area is too small): there is nothing to wait for.
        if !self.ocr_busy {
            self.translate_after_ocr = false;
        }
    }
    /// Translate the recognized text in place (or switch back to the original when shown).
    unsafe fn translate_layer(&mut self) {
        let Some(state) = self.text_layer.as_mut() else {
            return;
        };
        if state.translated.take().is_some() {
            if let Some(original) = state.original.take() {
                state.layer = original;
            }
            state.anchor = None;
            state.caret = None;
            if let Some(renderer) = &self.renderer {
                renderer.clear_translation();
            }
            self.hint.clear();
            self.repaint();
            return;
        }
        if self.translate_busy {
            return;
        }
        let Some(selection) = self.doc.selection else {
            return;
        };
        let (width, height) = (selection.width() as usize, selection.height() as usize);
        // The lines are in screen coordinates; the pixels are cropped, so move the lines back.
        let mut layer = state.layer.clone();
        let crop = self.selection_pixels(selection);
        layer.shift(-selection.left, -selection.top);
        let lines = layer.lines().to_vec();
        self.translate_busy = true;
        self.hint = "正在翻译…".to_string();
        self.repaint();
        let (target, slot, window) = (
            self.translate_target,
            self.translate_slot.clone(),
            self.hwnd.0 as isize,
        );
        let epoch = self.translate_epoch;
        std::thread::spawn(move || {
            let result =
                crate::translate::run(&http::request, &lines, &crop, width, height, target);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some((epoch, result));
            }
            unsafe {
                let _ = PostMessageW(HWND(window as _), TRANSLATE_DONE, WPARAM(0), LPARAM(0));
            }
        });
    }
    unsafe fn finish_translation(&mut self) {
        self.translate_busy = false;
        let Some((epoch, result)) = self
            .translate_slot
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
        else {
            return;
        };
        let selection = self.doc.selection.filter(|_| self.visible);
        let (Some(selection), true) = (selection, epoch == self.translate_epoch) else {
            return;
        };
        let (Some(state), Some(renderer)) = (self.text_layer.as_mut(), self.renderer.as_ref())
        else {
            return;
        };
        match result {
            Ok(blocks) if blocks.is_empty() => {
                self.hint = "没有需要翻译的文字".to_string();
            }
            Ok(mut blocks) => {
                for block in &mut blocks {
                    block.shift(selection.left, selection.top);
                }
                let text = blocks
                    .iter()
                    .map(|block| block.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let drawn = blocks
                    .into_iter()
                    .map(|block| render::TranslatedBlock {
                        rect: block.rect,
                        rows: block.rows,
                        pitch: block.pitch,
                        text: block.text,
                        background: block.background,
                        foreground: block.foreground,
                    })
                    .collect();
                match renderer.set_translation(drawn) {
                    Ok(lines) => {
                        let shown = std::mem::replace(&mut state.layer, Layer::new(lines));
                        state.original = Some(shown);
                        state.translated = Some(text);
                        state.anchor = None;
                        state.caret = None;
                        self.hint =
                            "已翻译 · 拖动选择文字复制 · Enter 复制全部译文 · 再按 F 查看原文"
                                .to_string();
                    }
                    Err(error) => self.hint = format!("无法显示译文：{error}"),
                }
            }
            Err(error) => self.hint = format!("翻译失败：{error}"),
        }
        self.repaint();
    }
    unsafe fn change_translate_target(&mut self, target: TranslateTarget) {
        self.translate_target = target;
        if let Err(error) = settings::path().and_then(|path| target.save(&path)) {
            show_error(&format!("无法保存翻译语言设置。\n\n{error}"));
        }
    }
    unsafe fn change_ocr_engine(&mut self, engine: OcrEngine) {
        match settings::path().and_then(|path| engine.save(&path)) {
            Ok(()) => self.ocr_engine = engine,
            Err(error) => show_error(&format!(
                "无法保存文字识别设置，已保留原有选择。\n\n{error}"
            )),
        }
    }
    unsafe fn begin_model_download(&mut self) {
        if ocr_setup::progress().is_some() {
            return;
        }
        let text = HSTRING::from(format!(
            "将下载约 {} MB：ONNX Runtime 运行库和 PP-OCRv6 多语言识别模型，保存在 %LOCALAPPDATA%\\JShot\\ocr。\n\n下载在后台进行，期间可以正常使用截图；完成后会自动切换为高精度识别。是否开始下载？",
            ocr_setup::DOWNLOAD_MEGABYTES
        ));
        if MessageBoxW(None, &text, w!("极限截图"), MB_YESNO | MB_ICONQUESTION) == IDYES {
            ocr_setup::start(self.hwnd);
        }
    }
    unsafe fn finish_model_download(&mut self, ok: bool) {
        if ok {
            self.change_ocr_engine(OcrEngine::Precise);
            let text = HSTRING::from(
                "高精度识别模型已就绪，已切换为高精度识别。第一次识别需要加载模型，可能稍慢。",
            );
            MessageBoxW(None, &text, w!("极限截图"), MB_OK | MB_ICONINFORMATION);
        } else {
            show_error(&format!(
                "高精度识别模型下载失败。\n\n{}\n\n可以稍后在托盘菜单的“文字识别”里重试。",
                ocr_setup::last_error()
            ));
        }
    }
    unsafe fn remove_models(&mut self) {
        match ocr_setup::remove() {
            Ok(()) => self.change_ocr_engine(OcrEngine::System),
            Err(error) => show_error(&format!("无法删除高精度识别模型。\n\n{error}")),
        }
    }
    /// Turn the selected area into a long screenshot: the overlay closes and the area is captured
    /// again and again while it scrolls, until it stops changing or the user finishes.
    unsafe fn start_long_shot(&mut self) {
        self.flush_click();
        if self.editing_pin.is_some() || self.longshot.is_some() {
            return;
        }
        let Some(selection) = self.doc.selection else {
            return;
        };
        if selection.width() < 80. || selection.height() < 150. {
            self.hint = "长截图的选区至少需要 80 × 150 像素".to_string();
            self.repaint();
            return;
        }
        let region = RECT {
            left: self.origin.x + selection.left as i32,
            top: self.origin.y + selection.top as i32,
            right: self.origin.x + selection.right as i32,
            bottom: self.origin.y + selection.bottom as i32,
        };
        self.close_overlay();
        match longshot::start(self.hwnd, region) {
            Ok(session) => self.longshot = Some(session),
            Err(error) => show_error(&format!("长截图无法开始。\n\n{error}")),
        }
    }
    /// Turn the selected area into a screen recording: the overlay closes and the area is
    /// recorded to an MP4 in the Downloads folder until the user stops it.
    unsafe fn start_recording(&mut self) {
        self.flush_click();
        if self.editing_pin.is_some() || self.longshot.is_some() || self.recorder.is_some() {
            return;
        }
        let Some(selection) = self.doc.selection else {
            return;
        };
        if selection.width() < record::MIN_SIZE as f32
            || selection.height() < record::MIN_SIZE as f32
        {
            self.hint = format!("录屏的选区至少需要 {0} × {0} 像素", record::MIN_SIZE);
            self.repaint();
            return;
        }
        let region = RECT {
            left: self.origin.x + selection.left as i32,
            top: self.origin.y + selection.top as i32,
            right: self.origin.x + selection.right as i32,
            bottom: self.origin.y + selection.bottom as i32,
        };
        self.close_overlay();
        match record::start(self.hwnd, region) {
            Ok(session) => self.recorder = Some(session),
            Err(error) => show_error(&format!("录屏无法开始。\n\n{error}")),
        }
    }
    /// Stop recording; with `keep` the video is saved and shown in Explorer.
    unsafe fn finish_recording(&mut self, keep: bool) {
        let Some(session) = self.recorder.take() else {
            return;
        };
        match session.finish(keep) {
            Ok(Some(path)) => {
                eprintln!("Saved recording: {}", path.display());
                // Explorer wants `/select,"path"` verbatim; `arg` would quote the whole thing when
                // the path has spaces, and Explorer then falls back to the Documents folder.
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("explorer.exe")
                    .raw_arg(format!("/select,\"{}\"", path.display()))
                    .spawn();
            }
            Ok(None) if keep => show_error("录屏没有录到任何画面，未保存文件。"),
            Ok(None) => {}
            Err(error) => show_error(&format!("录屏失败，未保存文件。\n\n{error}")),
        }
    }
    /// Enter completes the long screenshot by copying it (or discards if no frame was taken yet).
    unsafe fn long_shot_done(&mut self) {
        let Some(session) = self.longshot.as_ref() else {
            return;
        };
        if session.has_picture() {
            self.finish_long_shot(LongShotEnd::Copy);
        } else {
            self.longshot = None;
        }
    }
    unsafe fn finish_long_shot(&mut self, end: LongShotEnd) {
        let Some(session) = self.longshot.take() else {
            return;
        };
        if end == LongShotEnd::Discard {
            return;
        }
        let Some((pixels, width, height)) = session.into_result() else {
            return;
        };
        if end == LongShotEnd::Save {
            let saved = clipboard::Image::new(width, height, &pixels)
                .map_err(|error| error.to_string())
                .and_then(|image| local_save::save_to_downloads(&image));
            match saved {
                Ok(path) => {
                    eprintln!("Saved long screenshot: {}", path.display());
                    return;
                }
                Err(error) => show_error(&format!(
                    "长截图保存到下载文件夹失败，已改为复制到剪贴板。\n\n{error}"
                )),
            }
        }
        self.copy_long_shot(&pixels, width, height);
    }
    unsafe fn copy_long_shot(&mut self, pixels: &[u8], width: i32, height: i32) {
        let result = clipboard::Image::new(width, height, pixels)
            .and_then(|image| clipboard::publish(self.hwnd, image));
        match result {
            Ok(publication) => {
                clipboard::start_encoding();
                let image = self.save_to_local.0.then(|| publication.0.clone());
                drop(publication);
                if let Some(image) = image {
                    match self.saves.start(image) {
                        Ok(()) => {
                            SetTimer(self.hwnd, SAVE_TIMER, 100, None);
                        }
                        Err(error) => Self::save_errors(&[error.to_string()]),
                    }
                }
            }
            Err(error) => show_error(&format!("长截图复制失败。\n\n{error}")),
        }
    }
    /// Hand the mouse to the live pin so it can be dragged; the editor reopens on release.
    unsafe fn drag_pin(&mut self) {
        let Some(window) = self.editing_pin else {
            return;
        };
        self.close_overlay();
        pin::begin_drag(window);
    }
    unsafe fn pin(&mut self) {
        self.flush_click();
        if self.editing_pin.is_some() {
            // Editing a pin: finishing keeps the annotations on that same pin.
            self.close_overlay();
            return;
        }
        let Some(selection) = self.doc.selection else {
            return;
        };
        self.doc.finish();
        let result = self
            .renderer
            .as_ref()
            .unwrap()
            .export(&self.doc, &self.pixels, self.full)
            .and_then(|surface| {
                pin::create(
                    surface,
                    self.origin.x + selection.left as i32,
                    self.origin.y + selection.top as i32,
                    self.hwnd,
                )
            });
        match result {
            Ok(()) => self.close_overlay(),
            Err(error) => {
                eprintln!("Pin failed: {error}");
                self.hint = format!("钉图失败，图片已保留。{error}");
                self.repaint();
            }
        }
    }
    unsafe fn cursor(&self) -> Point {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        Point::new((p.x - self.origin.x) as f32, (p.y - self.origin.y) as f32)
    }
    unsafe fn monitor(&self, p: Point) -> Rect {
        let monitor = MonitorFromPoint(
            POINT {
                x: self.origin.x + p.x as i32,
                y: self.origin.y + p.y as i32,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return self.full;
        }
        Rect {
            left: (info.rcMonitor.left - self.origin.x) as f32,
            top: (info.rcMonitor.top - self.origin.y) as f32,
            right: (info.rcMonitor.right - self.origin.x) as f32,
            bottom: (info.rcMonitor.bottom - self.origin.y) as f32,
        }
    }
    unsafe fn toolbar(&self) -> Option<Rect> {
        let selection = self.doc.selection?;
        let monitor = self.monitor(Point::new(
            (selection.left + selection.right) / 2.,
            (selection.top + selection.bottom) / 2.,
        ));
        // The right end shows the live selection size, sized to its text.
        let label = render::readout_label(selection);
        let readout = self
            .renderer
            .as_ref()
            .map_or(label.chars().count() as f32 * 7., |r| {
                r.small_text_width(&label)
            })
            + 2. * render::READOUT_PADDING * self.scale;
        let width = render::TOOLBAR_CELL * render::TOOLBAR_BUTTONS as f32 * self.scale + readout;
        let height = render::TOOLBAR_HEIGHT * self.scale;
        let gap = 12. * self.scale;
        let x = selection.left.clamp(
            monitor.left + gap,
            (monitor.right - width - gap).max(monitor.left + gap),
        );
        let y = if selection.bottom + height + gap + 45. * self.scale <= monitor.bottom {
            selection.bottom + gap
        } else if selection.top - height - gap >= monitor.top {
            selection.top - height - gap
        } else {
            monitor.top + gap
        };
        Some(Rect {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        })
    }
    unsafe fn down(&mut self, input: Input) {
        self.down_sample(input, self.cursor(), None, GetMessageTime() as u32);
    }
    unsafe fn down_sample(&mut self, input: Input, p: Point, pressure: Option<f32>, time: u32) {
        if !self.visible || self.gesture.is_some() || self.space {
            return;
        }
        self.pointer = p;
        let toolbar = self.toolbar().is_some_and(|bar| bar.contains(p));
        let resizing = self.doc.selection.is_some_and(|selection| {
            self.hover.is_some_and(|(edge, since)| {
                since.elapsed().as_millis() >= 350
                    && hit_edge(selection, p, 6. * self.scale) == edge
            })
        });
        if !self.locked
            && !toolbar
            && !resizing
            && self
                .pending_click
                .is_some_and(|click| click.matches(p, input, self.scale))
        {
            self.discard_click();
            self.copy();
            return;
        }
        self.flush_click();
        self.click_start = None;
        if self.doc.selection.is_none() {
            self.gesture = Some(Gesture::Select { start: p });
            self.click_start = Some(Click {
                point: p,
                since: Instant::now(),
                input,
            });
        } else {
            if let Some(bar) = self.toolbar() {
                if bar.contains(p) {
                    let item = ((p.x - bar.left) / (render::TOOLBAR_CELL * self.scale)) as usize;
                    match item {
                        0..=5 => self.choose_tool(Tool::ALL[item]),
                        6 => self.pin(),
                        7 => self.start_long_shot(),
                        8 => self.recognize_text(),
                        9 => self.translate_action(),
                        10 => self.scan_qr(),
                        11 => self.start_recording(),
                        12 => self.copy(),
                        13 => self.save_download(),
                        14 => self.close_overlay(),
                        _ => {}
                    }
                    self.repaint();
                    return;
                }
            }
            if self.text_layer.is_some() {
                self.layer_down(p);
                return;
            }
            let selection = self.doc.selection.unwrap();
            if resizing {
                self.gesture = Some(Gesture::Resize {
                    original: selection,
                    edge: self.hover.unwrap().0,
                });
            } else if self.editing_pin.is_some()
                && !self.doc.drawing
                && input == Input::Mouse
                && selection.contains(p)
            {
                // With no tool chosen, dragging inside a pin being edited moves the pin itself.
                self.drag_pin();
                return;
            } else if !self.doc.drawing && input == Input::Mouse && selection.contains(p) {
                // Default behavior inside the selection: drag to move the whole region.
                self.gesture = Some(Gesture::Move {
                    original: selection,
                    start: p,
                });
                self.click_start = Some(Click {
                    point: p,
                    since: Instant::now(),
                    input,
                });
            } else {
                // Clicking elsewhere finishes any text being typed before a new mark starts.
                if self.doc.editing_text() {
                    self.doc.finish();
                }
                self.doc.begin_sample(p, self.scale, pressure, time);
                // Outside clicks still participate in completion, but create no ink.
                self.gesture = Some(Gesture::Draw);
                self.click_start = Some(Click {
                    point: p,
                    since: Instant::now(),
                    input,
                });
            }
        }
        if self.gesture.is_some() {
            SetCapture(self.hwnd);
            self.space = input == Input::Space;
        }
        self.repaint();
    }
    unsafe fn up(&mut self, input: Input) {
        self.up_sample(input, self.cursor(), None, GetMessageTime() as u32);
    }
    unsafe fn up_sample(&mut self, input: Input, p: Point, pressure: Option<f32>, time: u32) {
        if self.text_layer.is_some() {
            self.layer_up();
            return;
        }
        if self.space != (input == Input::Space) {
            return;
        }
        match self.gesture {
            Some(Gesture::Select { start }) => {
                let distance = (p.x - start.x).abs() + (p.y - start.y).abs();
                let selection = if distance < 6. * self.scale {
                    // A click picks the window under the pointer, or the monitor when none.
                    self.window_at(p).unwrap_or_else(|| self.monitor(p))
                } else {
                    Rect::between(start, p).clamp(self.full)
                };
                if selection.width() >= 1. && selection.height() >= 1. {
                    self.doc.select(selection);
                }
            }
            Some(Gesture::Draw) => {
                if input != Input::Pen {
                    self.doc.update_sample(p, pressure, time);
                }
            }
            Some(Gesture::Resize { original, edge }) => {
                self.doc.selection = Some(resize(original, edge, p, self.full, 1.))
            }
            Some(Gesture::Move { original, start }) => {
                self.doc.selection = Some(translate(original, start, p, self.full))
            }
            _ => return,
        }
        // A text box stays open for typing: it neither completes a double-click nor finishes here.
        let typing = self.doc.editing_text();
        self.pending_click = self
            .click_start
            .take()
            .filter(|click| !typing && !self.locked && click.matches(p, input, self.scale));
        if self.pending_click.is_none() && !typing {
            self.doc.finish();
        }
        self.space = false;
        self.gesture = None;
        let _ = ReleaseCapture();
        self.repaint();
    }
    unsafe fn moved(&mut self) {
        self.moved_sample(self.cursor(), None, GetMessageTime() as u32);
    }
    unsafe fn moved_sample(&mut self, p: Point, pressure: Option<f32>, time: u32) {
        self.pointer = p;
        if self.text_layer.is_some() {
            self.layer_move(p);
            return;
        }
        if self.click_start.is_some_and(|click| {
            (p.x - click.point.x).abs() + (p.y - click.point.y).abs() >= 6. * self.scale
        }) {
            self.click_start = None;
        }
        match self.gesture {
            Some(Gesture::Draw) => self.doc.update_sample(p, pressure, time),
            Some(Gesture::Resize { original, edge }) => {
                self.doc.selection = Some(resize(original, edge, p, self.full, 1.))
            }
            Some(Gesture::Move { original, start }) => {
                self.doc.selection = Some(translate(original, start, p, self.full))
            }
            Some(Gesture::Select { .. }) => {}
            None if self.space => self.doc.update_sample(p, pressure, time),
            None => {
                let edge = self
                    .doc
                    .selection
                    .filter(|_| self.editing_pin.is_none())
                    .map_or(0, |r| hit_edge(r, p, 6. * self.scale));
                if edge == 0 {
                    self.hover = None;
                } else if self.hover.is_none_or(|(previous, _)| previous != edge) {
                    self.hover = Some((edge, Instant::now()));
                }
            }
        }
        self.hover_window = if self.doc.selection.is_none() && self.gesture.is_none() {
            self.window_at(p)
        } else {
            None
        };
        self.set_cursor();
        self.repaint();
    }
    unsafe fn set_cursor(&self) {
        if let Some(state) = &self.text_layer {
            let over_text =
                state
                    .layer
                    .is_over_text(self.pointer.x, self.pointer.y, 2. * self.scale);
            let id = if self.toolbar().is_some_and(|r| r.contains(self.pointer)) {
                IDC_HAND
            } else if over_text {
                IDC_IBEAM
            } else {
                IDC_ARROW
            };
            if let Ok(cursor) = LoadCursorW(None, id) {
                SetCursor(cursor);
            }
            return;
        }
        let edge = match self.gesture {
            Some(Gesture::Resize { edge, .. }) => edge,
            _ => self
                .hover
                .filter(|(_, since)| since.elapsed().as_millis() >= 350)
                .map_or(0, |(e, _)| e),
        };
        let id = match edge {
            1 | 4 => IDC_SIZEWE,
            2 | 8 => IDC_SIZENS,
            3 | 12 => IDC_SIZENWSE,
            6 | 9 => IDC_SIZENESW,
            _ if matches!(self.gesture, Some(Gesture::Move { .. })) => IDC_SIZEALL,
            _ if !self.doc.drawing
                && self.gesture.is_none()
                && self.doc.selection.is_some_and(|r| r.contains(self.pointer)) =>
            {
                IDC_SIZEALL
            }
            _ if self.doc.drawing
                && self.doc.tool == Tool::Text
                && self.doc.selection.is_some_and(|r| r.contains(self.pointer)) =>
            {
                IDC_IBEAM
            }
            _ => IDC_CROSS,
        };
        let id = if self.toolbar().is_some_and(|r| r.contains(self.pointer)) {
            IDC_HAND
        } else {
            id
        };
        if let Ok(cursor) = LoadCursorW(None, id) {
            SetCursor(cursor);
        }
    }
    unsafe fn key(&mut self, key: usize, repeat: bool) {
        if crate::input::normalize_key(key as u16) == 0x10 {
            if !repeat {
                self.toggle_lock();
                self.repaint();
            }
            return;
        }
        let action = self.bindings.action(key as u16);
        // Esc always cancels; it is not configurable.
        let cancel = key == 0x1b;
        if self.locked
            && (key == 0x0d
                || cancel
                || matches!(
                    action,
                    Some(Action::Copy | Action::Save | Action::Pin | Action::LongShot)
                ))
        {
            return;
        }
        if key == 0x20 {
            if !repeat {
                self.down(Input::Space);
            }
            return;
        }
        if !cancel {
            self.flush_click();
            self.click_start = None;
        }
        if cancel {
            self.close_overlay();
            return;
        }
        if key == 0x0D && !repeat {
            self.copy();
            return;
        }
        // F translates, unless it was given to another action.
        if key == 0x46 && action.is_none() && !repeat && GetKeyState(0x11) >= 0 {
            self.translate_action();
            return;
        }
        match action {
            Some(Action::Copy) if !repeat => self.copy(),
            Some(
                action @ (Action::Pen
                | Action::Arrow
                | Action::Rectangle
                | Action::Text
                | Action::Number
                | Action::Mosaic),
            ) if !repeat => {
                self.choose_tool(Tool::ALL[action as usize]);
            }
            Some(Action::Pin) if !repeat => self.pin(),
            Some(Action::LongShot) if !repeat => self.start_long_shot(),
            Some(Action::Ocr) if !repeat => self.recognize_text(),
            Some(Action::Save) if !repeat => self.save_download(),
            Some(Action::Undo) if !repeat => {
                self.gesture = None;
                self.space = false;
                self.doc.undo();
                let _ = ReleaseCapture();
            }
            Some(Action::Redo) if !repeat => self.doc.redo(),
            Some(Action::Clear) if !repeat => {
                self.gesture = None;
                self.space = false;
                self.doc.reset();
                let _ = ReleaseCapture();
            }
            _ => {}
        }
        self.repaint();
    }
    unsafe fn repaint(&self) {
        if self.visible {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
    unsafe fn paint(&mut self) {
        let mut ps = PAINTSTRUCT::default();
        BeginPaint(self.hwnd, &mut ps);
        if self.visible {
            let selecting = if let Some(Gesture::Select { start, .. }) = self.gesture {
                let dragged = Rect::between(start, self.pointer);
                // A press without movement is a window click: preview that window.
                if (self.pointer.x - start.x).abs() + (self.pointer.y - start.y).abs()
                    < 6. * self.scale
                {
                    self.window_at(start).or(Some(dragged))
                } else {
                    Some(dragged)
                }
            } else if self.doc.selection.is_none() {
                self.hover_window
            } else {
                None
            };
            let toolbar_label = self.toolbar().and_then(|bar| {
                bar.contains(self.pointer).then(|| {
                    let item = ((self.pointer.x - bar.left) / (render::TOOLBAR_CELL * self.scale))
                        as usize;
                    self.input_hints
                        .toolbar
                        .get(item)
                        .map(|label| {
                            if self.locked && item == 12 {
                                "复制图片并关闭"
                            } else if self.locked && item == 14 {
                                "取消截图"
                            } else {
                                label.as_str()
                            }
                        })
                        .unwrap_or("")
                })
            });
            self.sync_text_overlay();
            let hint = if !self.hint.is_empty() {
                self.hint.as_str()
            } else if let Some(label) = toolbar_label {
                label
            } else if self.text_layer.is_some() {
                &self.input_hints.text_layer
            } else if self.doc.selection.is_some() && !self.doc.drawing {
                // No tool chosen yet: there is nothing to explain.
                ""
            } else if self.doc.selection.is_some() && self.locked {
                &self.input_hints.locked_workflow
            } else if self.doc.selection.is_some() && self.editing_pin.is_some() {
                &self.input_hints.editing_workflow
            } else if self.doc.selection.is_some() {
                &self.input_hints.workflow
            } else {
                &self.input_hints.selection
            };
            let result = self.renderer.as_ref().map(|r| {
                r.paint(
                    &self.doc,
                    self.full,
                    selecting,
                    self.toolbar(),
                    self.pointer,
                    hint,
                    self.lock_fade.sample(Instant::now())[0],
                )
            });
            if let Some(Err(error)) = result {
                self.hint = format!("显示错误：{error}。请用工具栏取消后重新截图。");
            }
        }
        let _ = EndPaint(self.hwnd, &ps);
    }
    unsafe fn change_bindings(&mut self, bindings: Bindings) -> std::result::Result<(), String> {
        let changed = bindings.capture != self.bindings.capture;
        let next = if self.hotkey_id == HOTKEY {
            HOTKEY_ALTERNATE
        } else {
            HOTKEY
        };
        if changed {
            RegisterHotKey(
                self.hwnd,
                next,
                HOT_KEY_MODIFIERS(bindings.capture.modifiers) | MOD_NOREPEAT,
                bindings.capture.key as u32,
            )
            .map_err(|_| format!("{} 已被占用，已保留原有快捷键。", bindings.capture.label()))?;
        }
        if let Err(error) = settings::path().and_then(|path| bindings.save(&path)) {
            if changed {
                let _ = UnregisterHotKey(self.hwnd, next);
            }
            return Err(format!("无法保存快捷键，已保留原有设置。{error}"));
        }
        if changed {
            let _ = UnregisterHotKey(self.hwnd, self.hotkey_id);
            self.hotkey_id = next;
        }
        self.bindings = bindings;
        self.input_hints = InputHints::new(&self.bindings);
        self.repaint();
        Ok(())
    }
    unsafe fn change_theme(&mut self, theme: Theme) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        if let Some(renderer) = &mut self.renderer {
            renderer.theme = theme;
        }
        self.repaint();
        schema::update(self.theme, &self.bindings);
        if let Err(error) = settings::path().and_then(|path| theme.save(&path)) {
            show_error(&format!(
                "主题已在本次运行中切换，但无法保存。\n\n{error}\n\n请检查 %LOCALAPPDATA%\\JShot\\settings.toml 及其所在文件夹的权限。"
            ));
        }
    }
    fn save_errors(errors: &[String]) {
        if !errors.is_empty() {
            show_error(&format!(
                "无法保存图片到 图片\\Screenshots。剪贴板中的图片已复制成功。\n\n{}",
                errors.join("\n")
            ));
        }
    }
    /// Corner radius in pixels for copied and saved screenshots (0 when rounding is off).
    fn corner_radius(&self) -> i32 {
        if self.rounded.0 {
            (12. * self.scale).round() as i32
        } else {
            0
        }
    }
    /// Scan the selected area for QR codes: the content is copied to the clipboard, and a link
    /// can be opened after confirming.
    unsafe fn scan_qr(&mut self) {
        self.flush_click();
        let Some(selection) = self.doc.selection else {
            return;
        };
        let (width, height) = (selection.width() as usize, selection.height() as usize);
        if width < 21 || height < 21 {
            self.hint = "选区太小，无法扫描二维码".to_string();
            self.repaint();
            return;
        }
        let found = qr::scan(&self.selection_pixels(selection), width, height);
        let Some(first) = found.first().map(|text| text.trim().to_string()) else {
            self.hint = "没有识别到二维码".to_string();
            self.repaint();
            return;
        };
        let text = found.join("\n");
        let copied = clipboard::set_text(self.hwnd, &text).is_ok();
        let shown = if text.chars().count() > 600 {
            text.chars().take(600).collect::<String>() + "…"
        } else {
            text
        };
        // The overlay is topmost: close it so the dialog is visible.
        self.close_overlay();
        let title = w!("极限截图 · 二维码");
        let note = if copied { "（已复制）" } else { "" };
        let is_link =
            found.len() == 1 && (first.starts_with("http://") || first.starts_with("https://"));
        if is_link {
            let message = HSTRING::from(format!(
                "二维码内容{note}：\n\n{shown}\n\n要用浏览器打开这个链接吗？"
            ));
            if MessageBoxW(
                None,
                &message,
                title,
                MB_YESNO | MB_ICONQUESTION | MB_TOPMOST,
            ) == IDYES
            {
                ShellExecuteW(
                    None,
                    w!("open"),
                    &HSTRING::from(first.as_str()),
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
            }
        } else {
            let message = HSTRING::from(format!("二维码内容{note}：\n\n{shown}"));
            MessageBoxW(
                None,
                &message,
                title,
                MB_OK | MB_ICONINFORMATION | MB_TOPMOST,
            );
        }
    }
    /// The text drawn on a light card, wrapped to a reasonable width, as a picture to pin.
    unsafe fn text_picture(&self, text: &str, work: RECT) -> Result<capture::Surface> {
        let scale = self.scale;
        let pad = (16. * scale).round() as i32;
        let max_width = (((work.right - work.left) as f32 * 0.6).min(760. * scale) as i32)
            .max((240. * scale) as i32);
        let max_height = (((work.bottom - work.top) as f32 * 0.9) as i32).max(4 * pad);
        let mut wide: Vec<u16> = text
            .trim_end()
            .chars()
            .take(20_000)
            .collect::<String>()
            .encode_utf16()
            .collect();
        let flags = DT_WORDBREAK | DT_NOPREFIX | DT_EXPANDTABS;
        let font = record::font(18. * scale, "Microsoft YaHei UI");
        let measure = CreateCompatibleDC(None);
        let old = SelectObject(measure, font);
        let mut area = RECT {
            right: max_width - 2 * pad,
            ..Default::default()
        };
        DrawTextW(measure, &mut wide, &mut area, flags | DT_CALCRECT);
        SelectObject(measure, old);
        let _ = DeleteDC(measure);
        let text_width = area.right.max(1);
        let text_height = area.bottom.min(max_height - 2 * pad).max(1);
        let (width, height) = (text_width + 2 * pad, text_height + 2 * pad);
        let surface = capture::Surface::new(width, height)?;
        let background = CreateSolidBrush(COLORREF(0x00FA_FAFA));
        let border = CreateSolidBrush(COLORREF(0x00C8_C8C8));
        let whole = RECT {
            right: width,
            bottom: height,
            ..Default::default()
        };
        FillRect(surface.dc, &whole, background);
        FrameRect(surface.dc, &whole, border);
        let old = SelectObject(surface.dc, font);
        SetBkMode(surface.dc, TRANSPARENT);
        SetTextColor(surface.dc, COLORREF(0x001F_1F1F));
        let mut target = RECT {
            left: pad,
            top: pad,
            right: pad + text_width,
            bottom: pad + text_height,
        };
        DrawTextW(surface.dc, &mut wide, &mut target, flags);
        SelectObject(surface.dc, old);
        let _ = DeleteObject(font);
        let _ = DeleteObject(background);
        let _ = DeleteObject(border);
        let _ = GdiFlush();
        Ok(surface)
    }
    /// Pin the clipboard's image (or, failing that, its text drawn as a picture) in the middle of
    /// the screen the mouse is on, shrunk to fit when it is larger than that screen.
    unsafe fn paste_pin(&mut self) {
        let result = (|| -> Result<bool> {
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(
                MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST),
                &mut info,
            );
            let work = info.rcWork;
            let source = if let Ok((width, height, pixels)) = clipboard::read_image(self.hwnd) {
                let mut surface = capture::Surface::new(width, height)?;
                surface.pixels_mut().copy_from_slice(&pixels);
                surface
            } else {
                match clipboard::read_text(self.hwnd) {
                    Ok(text) if !text.trim().is_empty() => self.text_picture(&text, work)?,
                    _ => return Ok(false),
                }
            };
            let (width, height) = (source.width, source.height);
            let (room_w, room_h) = (
                ((work.right - work.left) as f32 * 0.9).max(1.),
                ((work.bottom - work.top) as f32 * 0.9).max(1.),
            );
            let factor = (room_w / width as f32).min(room_h / height as f32).min(1.);
            let (shown_w, shown_h) = (
                ((width as f32 * factor).round() as i32).max(1),
                ((height as f32 * factor).round() as i32).max(1),
            );
            let surface = if factor < 1. {
                let scaled = capture::Surface::new(shown_w, shown_h)?;
                SetStretchBltMode(scaled.dc, HALFTONE);
                let _ = SetBrushOrgEx(scaled.dc, 0, 0, None);
                let _ = StretchBlt(
                    scaled.dc, 0, 0, shown_w, shown_h, source.dc, 0, 0, width, height, SRCCOPY,
                );
                let _ = GdiFlush();
                scaled
            } else {
                source
            };
            let x = work.left + ((work.right - work.left - shown_w) / 2).max(0);
            let y = work.top + ((work.bottom - work.top - shown_h) / 2).max(0);
            pin::create(surface, x, y, self.hwnd)?;
            Ok(true)
        })();
        match result {
            Ok(true) => {}
            Ok(false) => show_error(
                "剪贴板里没有可以贴的图片或文字。\n\n先复制一张图片（比如截图后点复制，或在网页上右键“复制图片”）或一段文字，再试一次。",
            ),
            Err(error) => show_error(&format!("无法贴图。\n\n{error}")),
        }
    }
    unsafe fn change_rounded_corners(&mut self) {
        let next = RoundedCorners(!self.rounded.0);
        match settings::path().and_then(|path| next.save(&path)) {
            Ok(()) => self.rounded = next,
            Err(error) => show_error(&format!(
                "无法保存“圆角截图”设置，已保留原有选择。\n\n{error}"
            )),
        }
    }
    unsafe fn change_save_to_local(&mut self) {
        let next = SaveToLocal(!self.save_to_local.0);
        match settings::path().and_then(|path| next.save(&path)) {
            Ok(()) => self.save_to_local = next,
            Err(error) => show_error(&format!(
                "无法保存“保存本地”设置，已保留原有选择。\n\n{error}"
            )),
        }
    }
    unsafe fn tray_menu(&mut self) {
        if let Ok(menu) = CreatePopupMenu() {
            let theme_flags = if self.theme == Theme::Dark {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            if self.recorder.is_some() {
                let _ = AppendMenuW(menu, MF_STRING, RECORD_STOP, w!("停止录屏并保存"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let _ = AppendMenuW(menu, MF_STRING, PASTE_PIN, w!("从剪贴板贴图"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, theme_flags, DARK_THEME, w!("深色主题"));
            let startup_state = startup::enabled();
            let (startup_flags, startup_label) = match &startup_state {
                Ok(true) if startup::disabled_in_windows() => (
                    MF_STRING | MF_CHECKED,
                    w!("开机自启（已在 Windows 中禁用）"),
                ),
                Ok(true) => (MF_STRING | MF_CHECKED, w!("开机自启")),
                Ok(false) => (MF_STRING, w!("开机自启")),
                Err(_) => (MF_STRING | MF_GRAYED, w!("开机自启（状态不可用）")),
            };
            let _ = AppendMenuW(menu, startup_flags, START_AT_LOGIN, startup_label);
            let save_flags = if self.save_to_local.0 {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let _ = AppendMenuW(menu, save_flags, SAVE_TO_LOCAL, w!("保存本地"));
            let rounded_flags = if self.rounded.0 {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let _ = AppendMenuW(menu, rounded_flags, ROUNDED_CORNERS, w!("圆角截图"));
            if let Ok(submenu) = CreatePopupMenu() {
                let checked = |on: bool| {
                    if on {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    }
                };
                let _ = AppendMenuW(
                    submenu,
                    checked(self.ocr_engine == OcrEngine::System),
                    OCR_SYSTEM,
                    w!("系统默认"),
                );
                if let Some(percent) = ocr_setup::progress() {
                    let label = HSTRING::from(format!("正在下载高精度模型… {percent}%"));
                    let _ = AppendMenuW(submenu, MF_STRING | MF_GRAYED, OCR_DOWNLOAD, &label);
                } else if ocr_setup::installed() {
                    let _ = AppendMenuW(
                        submenu,
                        checked(self.ocr_engine == OcrEngine::Precise),
                        OCR_PRECISE,
                        w!("高精度识别（PP-OCRv6）"),
                    );
                    let _ = AppendMenuW(submenu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(submenu, MF_STRING, OCR_REMOVE, w!("删除高精度识别模型"));
                } else {
                    let _ = AppendMenuW(submenu, MF_STRING, OCR_DOWNLOAD, w!("下载高精度模型"));
                }
                let _ = AppendMenuW(menu, MF_POPUP, submenu.0 as usize, w!("文字识别"));
            }
            if let Ok(submenu) = CreatePopupMenu() {
                let labels = [
                    w!("自动中英互译"),
                    w!("简体中文"),
                    w!("English"),
                    w!("日本語"),
                    w!("한국어"),
                ];
                for (index, (target, label)) in
                    TranslateTarget::ALL.into_iter().zip(labels).enumerate()
                {
                    let flags = if self.translate_target == target {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    let _ = AppendMenuW(submenu, flags, TRANSLATE_TARGET + index, label);
                }
                let _ = AppendMenuW(menu, MF_POPUP, submenu.0 as usize, w!("截图翻译"));
            }
            let _ = AppendMenuW(menu, MF_STRING, INPUT_SCHEMA, w!("快捷键设置"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("退出"));
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = SetForegroundWindow(self.hwnd);
            let action = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                0,
                self.hwnd,
                None,
            )
            .0 as usize;
            let _ = DestroyMenu(menu);
            let _ = PostMessageW(self.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            match action {
                INPUT_SCHEMA => {
                    if let Err(error) = schema::open(self.hwnd, self.theme, &self.bindings) {
                        show_error(&format!("无法打开快捷键设置。\n\n{error}"));
                    }
                }
                DARK_THEME => self.change_theme(if self.theme == Theme::Dark {
                    Theme::Light
                } else {
                    Theme::Dark
                }),
                START_AT_LOGIN => {
                    // Recheck after the menu closes in case another process changed the entry.
                    if let Err(error) =
                        startup::enabled().and_then(|enabled| startup::set_enabled(!enabled))
                    {
                        show_error(&format!(
                            "无法更改开机自启。\n\n{error}\n\n请检查 Windows 启动项权限。重新打开托盘菜单可查看当前状态。"
                        ));
                    }
                }
                SAVE_TO_LOCAL => self.change_save_to_local(),
                ROUNDED_CORNERS => self.change_rounded_corners(),
                PASTE_PIN => self.paste_pin(),
                OCR_SYSTEM => self.change_ocr_engine(OcrEngine::System),
                OCR_PRECISE => self.change_ocr_engine(OcrEngine::Precise),
                RECORD_STOP => self.finish_recording(true),
                OCR_DOWNLOAD => self.begin_model_download(),
                OCR_REMOVE => self.remove_models(),
                id @ TRANSLATE_TARGET..=24 => {
                    self.change_translate_target(TranslateTarget::ALL[id - TRANSLATE_TARGET])
                }
                QUIT => {
                    let _ = DestroyWindow(self.hwnd);
                }
                _ => {}
            }
            if let Err(error) = startup_state {
                show_error(&format!(
                    "无法读取开机自启状态，未更改任何启动项。\n\n{error}\n\n请检查 Windows 启动项权限。"
                ));
            }
        }
    }
    unsafe fn pen_message(&mut self, msg: u32, id: u32) -> bool {
        let mut kind = POINTER_INPUT_TYPE::default();
        if GetPointerType(id, &mut kind).is_err() || kind != PT_PEN {
            return false;
        }
        let mut pen = POINTER_PEN_INFO::default();
        if GetPointerPenInfo(id, &mut pen).is_err() {
            return true;
        }
        if pen.pointerInfo.pointerFlags.0 & POINTER_FLAG_CANCELED.0 != 0 {
            if self.pen_id == Some(id) {
                self.pen_id = None;
                self.pen_clock = 0;
                self.doc.finish();
                self.gesture = None;
                self.click_start = None;
                self.repaint();
            }
            return true;
        }
        let origin = self.origin;
        let position = |pen: &POINTER_PEN_INFO| {
            Point::new(
                (pen.pointerInfo.ptPixelLocation.x - origin.x) as f32,
                (pen.pointerInfo.ptPixelLocation.y - origin.y) as f32,
            )
        };
        let pressure = |pen: &POINTER_PEN_INFO| {
            (pen.penMask & PEN_MASK_PRESSURE != 0).then_some(pen.pressure.min(1024) as f32 / 1024.)
        };
        if msg == WM_POINTERDOWN {
            if self.pen_id.is_some() || self.gesture.is_some() || self.space {
                return true;
            }
            self.pen_id = Some(id);
            self.pen_clock = pen.pointerInfo.PerformanceCount;
            self.down_sample(
                Input::Pen,
                position(&pen),
                pressure(&pen),
                pen.pointerInfo.dwTime,
            );
            return true;
        }
        if self.pen_id != Some(id) {
            return true;
        }
        let mut count = pen.pointerInfo.historyCount.max(1);
        let mut history = vec![POINTER_PEN_INFO::default(); count as usize];
        if GetPointerPenInfoHistory(id, &mut count, Some(history.as_mut_ptr())).is_err() {
            history = vec![pen];
        } else {
            history.truncate(count as usize);
        }
        for sample in history.iter().rev() {
            let clock = sample.pointerInfo.PerformanceCount;
            if clock != 0 && clock <= self.pen_clock {
                continue;
            }
            self.moved_sample(
                position(sample),
                pressure(sample),
                sample.pointerInfo.dwTime,
            );
            self.pen_clock = clock;
        }
        if msg == WM_POINTERUP {
            // The final history sample is already applied; do not substitute mouse coordinates or pressure.
            self.up_sample(
                Input::Pen,
                position(&pen),
                pressure(&pen),
                pen.pointerInfo.dwTime,
            );
            self.pen_id = None;
            self.pen_clock = 0;
        }
        true
    }
    unsafe fn message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let result = self.dispatch(msg, wparam, lparam);
        if msg != WM_MOUSEMOVE && msg != WM_TIMER {
            self.sync_text_ime();
        }
        result
    }
    unsafe fn dispatch(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_HOTKEY if wparam.0 == self.hotkey_id as usize || wparam.0 == HOTKEY as usize => {
                if schema::recording() || self.longshot.is_some() {
                    return Some(LRESULT(0));
                }
                // Pressing the capture shortcut during a recording stops and saves it.
                if self.recorder.is_some() {
                    self.finish_recording(true);
                    return Some(LRESULT(0));
                }
                if let Err(e) = self.activate() {
                    show_error(&format!("截图失败。\n\n{e}"));
                }
            }
            WM_HOTKEY if wparam.0 == longshot::HOTKEY_DONE as usize => self.long_shot_done(),
            WM_HOTKEY if wparam.0 == longshot::HOTKEY_CANCEL as usize => {
                self.finish_long_shot(LongShotEnd::Discard)
            }
            OCR_DONE => self.finish_recognition(),
            TRANSLATE_DONE => self.finish_translation(),
            ocr_setup::DONE => self.finish_model_download(wparam.0 == 1),
            longshot::AUTO => {
                if let Some(session) = self.longshot.as_mut() {
                    session.toggle_auto();
                }
            }
            longshot::COPY => self.finish_long_shot(LongShotEnd::Copy),
            longshot::SAVE => self.finish_long_shot(LongShotEnd::Save),
            longshot::CANCEL => self.finish_long_shot(LongShotEnd::Discard),
            record::STOP => self.finish_recording(true),
            record::CANCEL => self.finish_recording(false),
            WM_TIMER if wparam.0 == record::TIMER => {
                if let Some(session) = self.recorder.as_mut() {
                    session.tick();
                }
            }
            WM_TIMER if wparam.0 == longshot::TIMER => {
                if let Some(session) = self.longshot.as_mut() {
                    session.tick();
                }
            }
            pin::EDIT => {
                if !self.visible {
                    if let Err(error) = self.begin_capture(Some(HWND(lparam.0 as _))) {
                        show_error(&format!("截图失败。\n\n{error}"));
                    }
                }
            }
            schema::APPLY => {
                if let Some(bindings) = schema::take_request() {
                    if let Err(error) = self.change_bindings(bindings.clone()) {
                        eprintln!("Shortcut change rejected: {error}");
                        // When only the capture shortcut is unavailable (for example the default
                        // is taken by another app), still apply the other keys, e.g. on Reset.
                        let mut others = bindings;
                        others.capture = self.bindings.capture;
                        let applied =
                            others != self.bindings && self.change_bindings(others).is_ok();
                        show_error(&if applied {
                            format!(
                                "{error}\n\n其余快捷键已更新，截图快捷键仍为 {}。",
                                self.bindings.capture.label()
                            )
                        } else {
                            error
                        });
                    }
                    schema::update(self.theme, &self.bindings);
                }
            }
            WM_PAINT => self.paint(),
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP if self.visible => {
                if self.pen_message(msg, wparam.0 as u32 & 0xffff) {
                    return Some(LRESULT(0));
                }
                return None;
            }
            WM_CAPTURECHANGED if self.gesture.is_some() => {
                self.doc.finish();
                self.gesture = None;
                self.space = false;
                self.pen_id = None;
                self.click_start = None;
                self.repaint();
            }
            WM_POINTERCAPTURECHANGED if self.pen_id.is_some() => {
                self.pen_id = None;
                self.pen_clock = 0;
                self.doc.finish();
                self.gesture = None;
                self.click_start = None;
                self.repaint();
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE
                if self.pen_id.is_some()
                    || (GetMessageExtraInfo().0 as usize & 0xffffff80) == 0xff515700 => {}
            WM_LBUTTONDOWN => self.down(Input::Mouse),
            WM_LBUTTONUP => self.up(Input::Mouse),
            // Right button exits the capture like Esc; act on release so the click does not leak through.
            WM_MBUTTONDOWN => {}
            WM_MBUTTONUP if self.visible => {
                if !self.locked && self.doc.selection.is_some() {
                    self.pin();
                }
            }
            WM_RBUTTONDOWN => {}
            WM_RBUTTONUP if self.visible => {
                if self.text_layer.is_some() {
                    self.exit_text_layer();
                } else if !self.locked {
                    self.close_overlay();
                }
            }
            WM_MOUSEMOVE if self.visible => self.moved(),
            WM_TIMER if wparam.0 == SAVE_TIMER => {
                // Defer error dialogs while the user is drawing another capture.
                if !self.visible {
                    let errors = self.saves.collect(false);
                    if self.saves.is_empty() {
                        let _ = KillTimer(self.hwnd, SAVE_TIMER);
                    }
                    Self::save_errors(&errors);
                }
            }
            WM_TIMER if self.visible => {
                if self.lock_fading {
                    self.repaint();
                    self.lock_fading = self.lock_fade.active(Instant::now());
                }
                if self
                    .pending_click
                    .is_some_and(|click| click.since.elapsed() > DOUBLE_CLICK_TIME)
                {
                    self.flush_click();
                }
                self.set_cursor();
            }
            WM_SETCURSOR if self.visible => {
                self.set_cursor();
                return Some(LRESULT(1));
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if self.visible && self.text_layer.is_some() => {
                self.layer_key(wparam.0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if self.visible && self.doc.editing_text() => {
                self.text_key(wparam.0)
            }
            WM_CHAR if self.visible && self.doc.editing_text() => self.text_char(wparam.0 as u32),
            WM_KEYDOWN | WM_SYSKEYDOWN if self.visible => {
                self.key(wparam.0, lparam.0 & (1 << 30) != 0)
            }
            WM_KEYUP if wparam.0 == 0x20 && self.space => {
                self.up(Input::Space);
            }
            WM_KILLFOCUS if self.visible => {
                self.pen_id = None;
                self.pen_clock = 0;
                self.flush_click();
                self.click_start = None;
                self.doc.finish();
                self.space = false;
                self.gesture = None;
                let _ = ReleaseCapture();
                self.repaint();
            }
            WM_DISPLAYCHANGE => {
                if self.visible {
                    self.close_overlay();
                }
                self.refresh_tray_icon(NIM_MODIFY);
            }
            WM_SETTINGCHANGE => self.refresh_tray_icon(NIM_MODIFY),
            WM_CLOSE => {
                if self.visible {
                    self.close_overlay();
                } else {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            TRAY => match lparam.0 as u32 {
                WM_LBUTTONUP => {
                    if let Err(error) = schema::open(self.hwnd, self.theme, &self.bindings) {
                        show_error(&format!("无法打开快捷键设置。\n\n{error}"));
                    }
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => self.tray_menu(),
                _ => {}
            },
            _ if msg == self.taskbar_created => self.refresh_tray_icon(NIM_ADD),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(result) = clipboard::message(hwnd, msg, wparam) {
        return result;
    }
    if msg == WM_DESTROY {
        clipboard::shutdown(hwnd);
        PostQuitMessage(0);
        return LRESULT(0);
    }
    // Native calls can synchronously re-enter the window procedure. Defer those messages to Win32.
    let result = APP.with(|app| {
        app.try_borrow_mut()
            .ok()
            .and_then(|mut app| app.as_mut().and_then(|a| a.message(msg, wparam, lparam)))
    });
    result.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}

fn update_tray_tip(tray: &mut NOTIFYICONDATAW) {
    tray.szTip.fill(0);
    let tip = "极限截图";
    for (slot, unit) in tray.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *slot = unit;
    }
}

pub fn show_error(message: &str) {
    unsafe {
        let text = HSTRING::from(message);
        MessageBoxW(None, &text, w!("极限截图"), MB_OK | MB_ICONERROR);
    }
}

unsafe fn disable_ime(hwnd: HWND) -> Result<()> {
    // Detach only this non-text window; leave the user's input layout and IME mode untouched.
    if !ImmAssociateContextEx(hwnd, HIMC::default(), 0).as_bool() {
        return Err(Error::new(E_FAIL, "无法为截图快捷键关闭输入法"));
    }
    Ok(())
}

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let instance = GetModuleHandleW(None)?;
        let class = w!("JShot.Native.Overlay");
        // One owner of the shortcut and tray. Launching again opens the resident app.
        let existing = FindWindowW(class, PCWSTR::null()).unwrap_or_default();
        if !existing.is_invalid() {
            PostMessageW(existing, WM_HOTKEY, WPARAM(HOTKEY as usize), LPARAM(0))?;
            CoUninitialize();
            return Ok(());
        }
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_CROSS)?,
            hIcon: LoadIconW(instance, PCWSTR(std::ptr::without_provenance(1)))?,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_win32());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("极限截图"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            instance,
            None,
        )?;
        if let Err(error) = disable_ime(hwnd) {
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
        let mut bindings = settings::path()
            .and_then(|path| Bindings::load(&path))
            .unwrap_or_else(|error| {
                eprintln!("Could not load input settings; using defaults: {error}");
                Bindings::default()
            });
        if RegisterHotKey(
            hwnd,
            HOTKEY,
            HOT_KEY_MODIFIERS(bindings.capture.modifiers) | MOD_NOREPEAT,
            bindings.capture.key as u32,
        )
        .is_err()
        {
            let saved = bindings.capture;
            // Try the default (Ctrl+Alt+A), then Ctrl+Alt+S, so a conflict with another app
            // does not stop JShot from starting.
            let fallback = crate::input::Shortcut {
                key: b'S' as u16,
                modifiers: crate::input::CTRL | crate::input::ALT,
            };
            let chosen = [crate::input::Shortcut::default(), fallback]
                .into_iter()
                .filter(|candidate| *candidate != saved)
                .find(|candidate| {
                    RegisterHotKey(
                        hwnd,
                        HOTKEY,
                        HOT_KEY_MODIFIERS(candidate.modifiers) | MOD_NOREPEAT,
                        candidate.key as u32,
                    )
                    .is_ok()
                });
            let Some(chosen) = chosen else {
                let _ = DestroyWindow(hwnd);
                return Err(Error::new(
                    E_FAIL,
                    "截图快捷键已被占用。请关闭占用它的软件后重新启动极限截图。",
                ));
            };
            bindings.capture = chosen;
            show_error(&format!(
                "{} 已被占用，本次运行改用 {}。",
                saved.label(),
                chosen.label()
            ));
        }
        let tray_icon = match TrayIcon::small() {
            Ok(icon) => icon,
            Err(error) => {
                let _ = UnregisterHotKey(hwnd, HOTKEY);
                let _ = DestroyWindow(hwnd);
                return Err(error);
            }
        };
        let mut tray = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: tray_icon.0,
            ..Default::default()
        };
        update_tray_tip(&mut tray);
        if !Shell_NotifyIconW(NIM_ADD, &tray).as_bool() {
            let _ = UnregisterHotKey(hwnd, HOTKEY);
            let _ = DestroyWindow(hwnd);
            return Err(Error::new(E_FAIL, "无法添加托盘图标"));
        }
        let theme = settings::path()
            .and_then(|path| Theme::load(&path))
            .unwrap_or_else(|error| {
                eprintln!("Could not load theme settings; using Dark: {error}");
                Theme::Dark
            });
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd,
                previous: HWND::default(),
                doc: Document::default(),
                renderer: None,
                theme,
                save_to_local: settings::path()
                    .and_then(|path| SaveToLocal::load(&path))
                    .unwrap_or_default(),
                rounded: settings::path()
                    .and_then(|path| RoundedCorners::load(&path))
                    .unwrap_or_default(),
                saves: local_save::Saves::default(),
                input_hints: InputHints::new(&bindings),
                bindings,
                hotkey_id: HOTKEY,
                pixels: vec![],
                origin: POINT::default(),
                full: Rect::default(),
                scale: 1.,
                visible: false,
                pointer: Point::default(),
                gesture: None,
                click_start: None,
                pending_click: None,
                locked: false,
                lock_fade: schema::motion::Tween::new([0.], Instant::now()),
                lock_fading: false,
                space: false,
                pen_id: None,
                pen_clock: 0,
                hover: None,
                hint: String::new(),
                tray,
                tray_icon,
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
                schema_reopen: false,
                ime_on: false,
                high_surrogate: 0,
                editing_pin: None,
                longshot: None,
                recorder: None,
                ocr_engine: settings::path()
                    .and_then(|path| OcrEngine::load(&path))
                    .unwrap_or_default(),
                ocr_busy: false,
                ocr_slot: Arc::new(Mutex::new(None)),
                text_layer: None,
                translate_target: settings::path()
                    .and_then(|path| TranslateTarget::load(&path))
                    .unwrap_or_default(),
                translate_busy: false,
                translate_slot: Arc::new(Mutex::new(None)),
                translate_epoch: 0,
                translate_after_ocr: false,
                windows: Vec::new(),
                hover_window: None,
            })
        });
        if std::env::args().any(|arg| arg == "--capture") {
            PostMessageW(hwnd, WM_HOTKEY, WPARAM(HOTKEY as usize), LPARAM(0))?;
        }
        let mut msg = MSG::default();
        loop {
            let result = GetMessageW(&mut msg, None, 0, 0).0;
            if result <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        APP.with(|a| {
            if let Some(mut app) = a.borrow_mut().take() {
                App::save_errors(&app.saves.collect(true));
                schema::close();
                let _ = Shell_NotifyIconW(NIM_DELETE, &app.tray);
                let _ = UnregisterHotKey(app.hwnd, app.hotkey_id);
            }
        });
        CoUninitialize();
        Ok(())
    }
}
