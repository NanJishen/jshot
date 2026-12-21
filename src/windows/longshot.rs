//! Long (scrolling) screenshots: the chosen screen region is captured repeatedly while the
//! user scrolls manually (up or down), with a live stitched preview shown alongside the frame.
//!
//! While a session runs, a thin frame outlines the region (a region-shaped window, so the
//! region itself stays click-through and is never covered), a preview window shows the stitched
//! image on one side, and a small control strip sits next to the region with Copy, Save, and
//! Discard buttons. Enter copies and closes; Esc or Discard abandons it.
use super::capture::Surface;
use super::clipboard::header as dib_header;
use crate::stitch::Stitcher;
use ::windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForSystem,
            Input::KeyboardAndMouse::{
                RegisterHotKey, SendInput, TrackMouseEvent, UnregisterHotKey, INPUT, INPUT_0,
                INPUT_MOUSE, MOD_NOREPEAT, MOUSEEVENTF_WHEEL, MOUSEINPUT, TME_LEAVE,
                TRACKMOUSEEVENT,
            },
            WindowsAndMessaging::*,
        },
    },
};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// Posted to the app window by the control strip's buttons.
pub const CANCEL: u32 = WM_APP + 42;
pub const COPY: u32 = WM_APP + 46;
pub const SAVE: u32 = WM_APP + 47;
pub const AUTO: u32 = WM_APP + 50;
pub const TIMER: usize = 4;
pub const HOTKEY_DONE: i32 = 0x4A01;
pub const HOTKEY_CANCEL: i32 = 0x4A02;

const FRAME_CLASS: PCWSTR = w!("JShot.Native.LongFrame");
const PANEL_CLASS: PCWSTR = w!("JShot.Native.LongPanel");
const PREVIEW_CLASS: PCWSTR = w!("JShot.Native.LongPreview");
const TICK_MS: u32 = 50;
const BORDER: i32 = 3;
const ACCENT: COLORREF = COLORREF(0x00D8_6558);
const WM_MOUSELEAVE_MESSAGE: u32 = 0x02A3;
const PANEL_WIDTH: f32 = 400.;
const PANEL_HEIGHT: f32 = 40.;
const PANEL_PAD: f32 = 5.;

/// The strip's buttons as (icon glyph in Segoe MDL2 Assets, width, message, hover hint):
/// automatic scrolling, copy, save and discard.
type Button = (&'static str, f32, u32, &'static str);
const BUTTONS: [Button; 4] = [
    ("\u{E768}", 40., AUTO, "自动滚动"),
    ("\u{E8C8}", 40., COPY, "复制到剪贴板"),
    ("\u{E74E}", 40., SAVE, "保存到下载文件夹"),
    ("\u{E711}", 40., CANCEL, "放弃"),
];

/// What the control strip shows and reacts to; owned by the session, read by the strip's window.
struct PanelState {
    owner: HWND,
    rows: Cell<usize>,
    /// Set while the frames cannot be matched up, to tell the user how to recover.
    stuck: Cell<bool>,
    /// Automatic scrolling is on / has just stopped because the page ended.
    auto: Cell<bool>,
    at_bottom: Cell<bool>,
    hover: Cell<Option<usize>>,
    tracking: Cell<bool>,
}

/// Snapshot pointers into the active `Stitcher` for painting the side preview window.
/// Valid only while `Session` owns the stitcher; cleared before `DestroyWindow` in `Drop`.
struct PreviewState {
    pixels: Cell<*const u8>,
    width: Cell<usize>,
    rows: Cell<usize>,
    view_top: Cell<usize>,
    view_height: Cell<usize>,
}

pub struct Session {
    owner: HWND,
    region: RECT,
    work: RECT,
    scale: f32,
    frame: HWND,
    panel: HWND,
    preview: HWND,
    state: *mut PanelState,
    preview_state: *mut PreviewState,
    hotkeys: bool,
    stitcher: Option<Stitcher>,
    /// The frame captured on the previous tick, to avoid wait-for-hide overlay flicker.
    previous: Vec<u8>,
    ticks: u32,
    /// Consecutive ticks whose frame could not be matched to the stitched image.
    failures: u32,
    /// Consecutive ticks with an unchanged frame (the page is at rest).
    still: u32,
    /// `JSHOT_LONGSHOT_DEBUG` is set: log every tick and keep the frames of failures.
    debug: bool,
    dumped_first_failure: bool,
    /// The latest frame could not be placed: an unchanged frame is not tried again.
    last_failed: bool,
    /// Automatic scrolling: the wheel is turned for the user every `auto_interval` ms.
    auto: bool,
    auto_interval: u64,
    auto_idle: u32,
    last_auto: Instant,
    /// Where the cursor was put for the latest wheel step (to notice the user taking over).
    auto_cursor: Option<(i32, i32)>,
    last_preview_key: (usize, usize),
    last_preview_rect: RECT,
}

/// What one timer tick did, for the automatic scrolling to react to.
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    /// Nothing to compare yet.
    Waiting,
    /// The frame is the same as the last stitched one.
    Unchanged,
    /// New content was stitched.
    Stitched,
    /// The frame could not be placed.
    Failed,
}

/// Automatic scrolling ends after this many wheel steps without anything new on screen.
const AUTO_END_STEPS: u32 = 11;
/// ...or after this many frames in a row that could not be placed.
const AUTO_GIVE_UP_FAILURES: u32 = 8;

/// With the `JSHOT_LONGSHOT_DEBUG` environment variable set, frames that could not be stitched
/// are written as PNG files to `%TEMP%\JShot-longshot-debug` so the failure can be examined.
unsafe fn dump_debug_frames(frames: &[(&str, &[u8])], width: i32, height: i32) {
    let directory = std::env::temp_dir().join("JShot-longshot-debug");
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    for (name, pixels) in frames {
        if let Ok(image) = super::clipboard::Image::new(width, height, pixels) {
            if let Ok(png) = image.png() {
                let _ = std::fs::write(directory.join(format!("{name}.png")), png);
            }
        }
    }
    eprintln!("Long screenshot debug frames: {}", directory.display());
}

fn preview_rect(region: RECT, work: RECT, scale: f32, src_w: usize, src_rows: usize) -> RECT {
    let region_w = region.right - region.left;
    let region_h = region.bottom - region.top;
    let gap = (8. * scale).round() as i32;
    let target_w = ((region_w as f32 * 0.35).round() as i32)
        .clamp((140. * scale).round() as i32, (280. * scale).round() as i32);
    let right_space = work.right - (region.right + BORDER + gap);
    let left_space = (region.left - BORDER - gap) - work.left;
    let min_outside = (80. * scale).round() as i32;

    let (x, w) = if right_space >= min_outside && right_space >= left_space {
        (region.right + BORDER + gap, target_w.min(right_space))
    } else if left_space >= min_outside {
        let w = target_w.min(left_space);
        (region.left - BORDER - gap - w, w)
    } else if right_space >= left_space && right_space >= (48. * scale).round() as i32 {
        (region.right + BORDER + gap, target_w.min(right_space))
    } else if left_space >= (48. * scale).round() as i32 {
        let w = target_w.min(left_space);
        (region.left - BORDER - gap - w, w)
    } else {
        // Fallback inside the right edge when the region spans the full monitor width;
        // WDA_EXCLUDEFROMCAPTURE keeps it out of captured frames.
        let w = target_w
            .min(region_w / 3)
            .max((80. * scale).round() as i32)
            .min(region_w);
        (region.right - w - gap, w)
    };

    let inner_w = (w - 2).max(1);
    let (img_w, img_h) = if src_w > 0 && src_rows > 0 {
        (src_w as f64, src_rows as f64)
    } else {
        (region_w.max(1) as f64, region_h.max(1) as f64)
    };
    let desired_h = (img_h * inner_w as f64 / img_w).round() as i32 + 2;
    let max_h = (work.bottom - work.top).max(1);
    let min_h = (40. * scale).round() as i32;
    let h = desired_h.clamp(min_h.min(max_h), max_h);
    let top = (region.top - BORDER).clamp(work.top, (work.bottom - h).max(work.top));
    RECT {
        left: x,
        top,
        right: x + w,
        bottom: top + h,
    }
}

/// Begin a session on a screen region. The capture overlay must already be hidden.
pub unsafe fn start(owner: HWND, region: RECT) -> Result<Session> {
    let width = region.right - region.left;
    let height = region.bottom - region.top;
    let instance = GetModuleHandleW(None)?;
    let frame_class = WNDCLASSW {
        lpfnWndProc: Some(frame_proc),
        hInstance: instance.into(),
        lpszClassName: FRAME_CLASS,
        hbrBackground: CreateSolidBrush(ACCENT),
        ..Default::default()
    };
    let panel_class = WNDCLASSW {
        lpfnWndProc: Some(panel_proc),
        hInstance: instance.into(),
        lpszClassName: PANEL_CLASS,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    };
    let preview_class = WNDCLASSW {
        lpfnWndProc: Some(preview_proc),
        hInstance: instance.into(),
        lpszClassName: PREVIEW_CLASS,
        ..Default::default()
    };
    // Registering again fails harmlessly once a class exists.
    RegisterClassW(&frame_class);
    RegisterClassW(&panel_class);
    RegisterClassW(&preview_class);

    // A ring just outside the region: its window is shaped like a frame, so the region stays
    // click-through and the ring never appears in captured frames.
    let (frame_width, frame_height) = (width + 2 * BORDER, height + 2 * BORDER);
    let frame = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        FRAME_CLASS,
        w!("极限截图"),
        WS_POPUP,
        region.left - BORDER,
        region.top - BORDER,
        frame_width,
        frame_height,
        None,
        None,
        instance,
        None,
    )?;
    let outer = CreateRectRgn(0, 0, frame_width, frame_height);
    let inner = CreateRectRgn(BORDER, BORDER, BORDER + width, BORDER + height);
    CombineRgn(outer, outer, inner, RGN_DIFF);
    let _ = DeleteObject(inner);
    SetWindowRgn(frame, outer, true);

    let scale = GetDpiForSystem() as f32 / 96.;
    let (panel_width, panel_height) = (
        (PANEL_WIDTH * scale).round() as i32,
        (PANEL_HEIGHT * scale).round() as i32,
    );
    let monitor = MonitorFromRect(&region, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let work = info.rcWork;
    let gap = (8. * scale).round() as i32;
    // Below the region if it fits, else above, else tucked inside its top-right corner.
    let mut x = region.right - panel_width;
    let mut y = region.bottom + BORDER + gap;
    if y + panel_height > work.bottom {
        y = region.top - BORDER - gap - panel_height;
    }
    if y < work.top {
        y = region.top + gap;
        x = region.right - panel_width - gap;
    }
    x = x.clamp(work.left, (work.right - panel_width).max(work.left));
    let panel = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        PANEL_CLASS,
        w!("极限截图"),
        WS_POPUP,
        x,
        y,
        panel_width,
        panel_height,
        None,
        None,
        instance,
        None,
    )?;
    let state = Box::into_raw(Box::new(PanelState {
        owner,
        rows: Cell::new(0),
        stuck: Cell::new(false),
        auto: Cell::new(false),
        at_bottom: Cell::new(false),
        hover: Cell::new(None),
        tracking: Cell::new(false),
    }));
    SetWindowLongPtrW(panel, GWLP_USERDATA, state as isize);
    // Keep the control strip out of captured frames when a tall region forces it inside.
    let _ = SetWindowDisplayAffinity(panel, WDA_EXCLUDEFROMCAPTURE);

    let pr = preview_rect(region, work, scale, 0, 0);
    let preview = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        PREVIEW_CLASS,
        w!("极限截图预览"),
        WS_POPUP,
        pr.left,
        pr.top,
        pr.right - pr.left,
        pr.bottom - pr.top,
        None,
        None,
        instance,
        None,
    )?;
    let preview_state = Box::into_raw(Box::new(PreviewState {
        pixels: Cell::new(std::ptr::null()),
        width: Cell::new(0),
        rows: Cell::new(0),
        view_top: Cell::new(0),
        view_height: Cell::new(0),
    }));
    SetWindowLongPtrW(preview, GWLP_USERDATA, preview_state as isize);
    let _ = SetWindowDisplayAffinity(preview, WDA_EXCLUDEFROMCAPTURE);

    let _ = ShowWindow(frame, SW_SHOWNOACTIVATE);
    let _ = ShowWindow(preview, SW_SHOWNOACTIVATE);
    let _ = ShowWindow(panel, SW_SHOWNOACTIVATE);

    // Enter and Esc work while another app has the focus.
    let hotkeys = RegisterHotKey(owner, HOTKEY_DONE, MOD_NOREPEAT, 0x0D).is_ok()
        & RegisterHotKey(owner, HOTKEY_CANCEL, MOD_NOREPEAT, 0x1B).is_ok();
    SetTimer(owner, TIMER, TICK_MS, None);
    Ok(Session {
        owner,
        region,
        work,
        scale,
        frame,
        panel,
        preview,
        state,
        preview_state,
        hotkeys,
        stitcher: None,
        previous: Vec::new(),
        ticks: 0,
        failures: 0,
        still: 0,
        debug: std::env::var_os("JSHOT_LONGSHOT_DEBUG").is_some(),
        dumped_first_failure: false,
        last_failed: false,
        auto: false,
        auto_interval: if region.bottom - region.top < 360 {
            135
        } else {
            105
        },
        auto_idle: 0,
        last_auto: Instant::now(),
        auto_cursor: None,
        last_preview_key: (0, 0),
        last_preview_rect: pr,
    })
}

impl Session {
    fn size(&self) -> (i32, i32) {
        (
            self.region.right - self.region.left,
            self.region.bottom - self.region.top,
        )
    }

    /// Whether any frame has been captured, i.e. there is a picture to keep.
    pub fn has_picture(&self) -> bool {
        self.stitcher.is_some()
    }

    unsafe fn sync_ui(&mut self) {
        if let Some(stitcher) = &self.stitcher {
            let width = stitcher.width();
            let rows = stitcher.total_rows();
            let view_top = stitcher.view_top();
            let view_height = stitcher.height();
            let pixels = stitcher.pixels().as_ptr();
            (*self.state).rows.set(rows);
            (*self.preview_state).pixels.set(pixels);
            (*self.preview_state).width.set(width);
            (*self.preview_state).rows.set(rows);
            (*self.preview_state).view_top.set(view_top);
            (*self.preview_state).view_height.set(view_height);
            let pr = preview_rect(self.region, self.work, self.scale, width, rows);
            if pr != self.last_preview_rect {
                self.last_preview_rect = pr;
                let _ = SetWindowPos(
                    self.preview,
                    None,
                    pr.left,
                    pr.top,
                    pr.right - pr.left,
                    pr.bottom - pr.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if (rows, view_top) != self.last_preview_key {
                self.last_preview_key = (rows, view_top);
                let _ = InvalidateRect(self.preview, None, false);
            }
        }
        let _ = InvalidateRect(self.panel, None, false);
    }

    /// Advance the session by one timer tick: capture and stitch any manual scroll movement.
    pub unsafe fn tick(&mut self) {
        let outcome = self.capture_step();
        self.auto_step(outcome);
    }

    unsafe fn capture_step(&mut self) -> Outcome {
        let started = std::time::Instant::now();
        let (width, height) = self.size();
        let Ok(frame) = Surface::capture(self.region.left, self.region.top, width, height) else {
            return Outcome::Waiting;
        };
        self.ticks += 1;
        let stable = frame == self.previous;
        self.previous = frame;
        self.still = if stable { self.still + 1 } else { 0 };

        let Some(stitcher) = self.stitcher.as_mut() else {
            // Wait briefly for the overlay to hide, but don't stall on animated pages or
            // immediate manual scrolling.
            if self.ticks < 2 || (!stable && self.ticks < 3) {
                return Outcome::Waiting;
            }
            self.stitcher = Some(Stitcher::new(
                width as usize,
                height as usize,
                self.previous.clone(),
            ));
            self.sync_ui();
            return Outcome::Waiting;
        };

        if self.previous == stitcher.last_frame() {
            return Outcome::Unchanged;
        }
        // The matching can take a while on a big region: do not repeat it for a frame that
        // already failed and has not changed since.
        let aligned = if stable && self.last_failed {
            None
        } else {
            stitcher.push_manual(self.previous.clone())
        };
        self.last_failed = aligned.is_none();
        if self.debug {
            eprintln!(
                "longshot tick {}: {} ms, shift {:?} ({}), rows {}, failures {}",
                self.ticks,
                started.elapsed().as_millis(),
                aligned,
                stitcher.last_method(),
                stitcher.total_rows(),
                self.failures
            );
        }
        if aligned.is_some() {
            self.failures = 0;
            (*self.state).stuck.set(false);
            self.sync_ui();
            return Outcome::Stitched;
        }
        self.failures += 1;
        if self.debug && !self.dumped_first_failure {
            // The first frame that could not be placed is the most telling one: it is still
            // close to the stitched picture.
            self.dumped_first_failure = true;
            dump_debug_frames(
                &[
                    ("first-failure-stitched-last", stitcher.last_frame()),
                    ("first-failure-current", self.previous.as_slice()),
                ],
                width,
                height,
            );
        }
        // Nothing has been stitched yet and the page is at rest: the first frame was probably a
        // stale one (the overlay still fading out, a window still repainting), so start over
        // from what is on screen now.
        if self.failures >= 6 && self.still >= 2 && stitcher.total_rows() == height as usize {
            self.stitcher = Some(Stitcher::new(
                width as usize,
                height as usize,
                self.previous.clone(),
            ));
            self.failures = 0;
            self.sync_ui();
            return Outcome::Waiting;
        }
        if self.failures == 10 {
            (*self.state).stuck.set(true);
            let _ = InvalidateRect(self.panel, None, false);
            if self.debug {
                dump_debug_frames(
                    &[
                        ("stitched-last", stitcher.last_frame()),
                        ("current", self.previous.as_slice()),
                    ],
                    width,
                    height,
                );
            }
        }
        Outcome::Failed
    }

    /// Start or stop turning the mouse wheel for the user.
    pub unsafe fn toggle_auto(&mut self) {
        if self.auto {
            self.stop_auto(false);
            return;
        }
        if self.stitcher.is_none() {
            return;
        }
        self.auto = true;
        self.auto_idle = 0;
        self.failures = 0;
        self.last_auto = Instant::now() - Duration::from_millis(self.auto_interval);
        (*self.state).auto.set(true);
        (*self.state).at_bottom.set(false);
        (*self.state).stuck.set(false);
        // Let the page under the region take the wheel.
        let (cx, cy) = self.center();
        let target = WindowFromPoint(POINT { x: cx, y: cy });
        if !target.is_invalid() {
            let root = GetAncestor(target, GA_ROOT);
            let _ = SetForegroundWindow(if root.is_invalid() { target } else { root });
        }
        let _ = InvalidateRect(self.panel, None, false);
    }

    unsafe fn stop_auto(&mut self, at_bottom: bool) {
        self.auto = false;
        self.auto_cursor = None;
        (*self.state).auto.set(false);
        (*self.state).at_bottom.set(at_bottom);
        let _ = InvalidateRect(self.panel, None, false);
    }

    fn center(&self) -> (i32, i32) {
        (
            (self.region.left + self.region.right) / 2,
            (self.region.top + self.region.bottom) / 2,
        )
    }

    /// While automatic scrolling is on, one wheel notch every `auto_interval` ms. It stops when the
    /// page stops moving (the end), when frames cannot be matched, or when the user moves the mouse.
    unsafe fn auto_step(&mut self, outcome: Outcome) {
        if !self.auto {
            return;
        }
        if let Some((x, y)) = self.auto_cursor {
            let mut cursor = POINT::default();
            if GetCursorPos(&mut cursor).is_ok()
                && ((cursor.x - x).abs() > 48 || (cursor.y - y).abs() > 48)
            {
                self.stop_auto(false);
                return;
            }
        }
        let now = Instant::now();
        if now.duration_since(self.last_auto) < Duration::from_millis(self.auto_interval) {
            return;
        }
        self.last_auto = now;
        match outcome {
            Outcome::Stitched => self.auto_idle = 0,
            Outcome::Unchanged => {
                self.auto_idle += 1;
                if self.auto_idle >= AUTO_END_STEPS {
                    self.stop_auto(true);
                    return;
                }
            }
            Outcome::Failed => {
                // Too fast for the matching: slow down, and give up if it keeps failing.
                self.auto_interval = (self.auto_interval + 30).min(180);
                if self.failures >= AUTO_GIVE_UP_FAILURES {
                    self.stop_auto(false);
                    (*self.state).stuck.set(true);
                    return;
                }
            }
            Outcome::Waiting => {}
        }
        let (cx, cy) = self.center();
        let _ = SetCursorPos(cx, cy);
        self.auto_cursor = Some((cx, cy));
        let wheel = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: (-120i32) as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let _ = SendInput(&[wheel], size_of::<INPUT>() as i32);
    }

    /// The stitched image (BGRA, `width` x `height`), if at least one frame was captured.
    pub fn into_result(mut self) -> Option<(Vec<u8>, i32, i32)> {
        let stitcher = self.stitcher.take()?;
        let width = self.size().0;
        let rows = stitcher.total_rows() as i32;
        Some((stitcher.into_pixels(), width, rows))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(self.owner, TIMER);
            if self.hotkeys {
                let _ = UnregisterHotKey(self.owner, HOTKEY_DONE);
                let _ = UnregisterHotKey(self.owner, HOTKEY_CANCEL);
            }
            if !self.preview_state.is_null() {
                (*self.preview_state).pixels.set(std::ptr::null());
            }
            let _ = DestroyWindow(self.preview);
            let _ = DestroyWindow(self.panel);
            let _ = DestroyWindow(self.frame);
            drop(Box::from_raw(self.preview_state));
            drop(Box::from_raw(self.state));
        }
    }
}

unsafe extern "system" fn frame_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// An off-screen copy of a window's client area: everything is drawn there and copied to the
/// window in one step, so the window never shows a half-painted state (flicker).
pub(super) struct Buffer {
    window: HDC,
    pub(super) dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    width: i32,
    height: i32,
}

pub(super) unsafe fn buffer(window: HDC, client: &RECT) -> Buffer {
    let (width, height) = (client.right - client.left, client.bottom - client.top);
    let dc = CreateCompatibleDC(window);
    let bitmap = CreateCompatibleBitmap(window, width.max(1), height.max(1));
    let old = SelectObject(dc, bitmap);
    Buffer {
        window,
        dc,
        bitmap,
        old,
        width,
        height,
    }
}

pub(super) unsafe fn flush(buffer: Buffer) {
    let _ = BitBlt(
        buffer.window,
        0,
        0,
        buffer.width,
        buffer.height,
        buffer.dc,
        0,
        0,
        SRCCOPY,
    );
    SelectObject(buffer.dc, buffer.old);
    let _ = DeleteObject(buffer.bitmap);
    let _ = DeleteDC(buffer.dc);
}

unsafe fn paint_preview(hwnd: HWND, state: &PreviewState) {
    let mut ps = PAINTSTRUCT::default();
    let window_dc = BeginPaint(hwnd, &mut ps);
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let surface = buffer(window_dc, &client);
    let dc = surface.dc;
    let background = CreateSolidBrush(COLORREF(0x0031_2B2B));
    let border = CreateSolidBrush(COLORREF(0x005E_5555));
    let accent = CreateSolidBrush(ACCENT);
    FillRect(dc, &client, background);

    let pixels = state.pixels.get();
    let width = state.width.get();
    let rows = state.rows.get();
    let view_top = state.view_top.get();
    let view_height = state.view_height.get();
    let inner_w = (client.right - client.left - 2).max(0);
    let inner_h = (client.bottom - client.top - 2).max(0);

    if !pixels.is_null() && width > 0 && rows > 0 && inner_w > 0 && inner_h > 0 {
        let scaled_total = (rows as f64 * inner_w as f64 / width as f64).round() as i32;
        let (src_top, src_rows, dst_h) = if scaled_total <= inner_h {
            (0usize, rows, scaled_total.max(1))
        } else {
            let visible =
                ((inner_h as f64 * width as f64 / inner_w as f64).floor() as usize).clamp(1, rows);
            let top = if view_top + view_height >= rows {
                rows.saturating_sub(visible)
            } else if view_top == 0 {
                0
            } else {
                let mid = view_top + view_height / 2;
                mid.saturating_sub(visible / 2)
                    .min(rows.saturating_sub(visible))
            };
            (top, visible, inner_h)
        };

        let info = BITMAPINFO {
            bmiHeader: dib_header(width as i32, src_rows as i32),
            ..Default::default()
        };
        let _ = SetStretchBltMode(dc, HALFTONE);
        let _ = SetBrushOrgEx(dc, 0, 0, None);
        let src_ptr = pixels.add(src_top * width * 4);
        let _ = StretchDIBits(
            dc,
            1,
            1,
            inner_w,
            dst_h,
            0,
            0,
            width as i32,
            src_rows as i32,
            Some(src_ptr.cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );

        // Show where the live region sits inside the stitched long image.
        let bar_top = 1 + (view_top as f64 / rows as f64 * dst_h as f64).round() as i32;
        let bar_h = ((view_height as f64 / rows as f64 * dst_h as f64).round() as i32).max(4);
        let bar = RECT {
            left: (client.right - 4).max(1),
            top: bar_top.clamp(1, (1 + dst_h - bar_h).max(1)),
            right: (client.right - 1).max(2),
            bottom: (bar_top + bar_h).min(1 + dst_h),
        };
        FillRect(dc, &bar, accent);
    }

    FrameRect(dc, &client, border);
    flush(surface);
    for brush in [background, border, accent] {
        let _ = DeleteObject(brush);
    }
    let _ = EndPaint(hwnd, &ps);
}

unsafe extern "system" fn preview_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PreviewState;
    match msg {
        WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT if !state.is_null() => {
            paint_preview(hwnd, &*state);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn button_rect(index: usize, scale: f32) -> RECT {
    let after: f32 = BUTTONS[index..].iter().map(|button| button.1).sum();
    let left = PANEL_WIDTH - PANEL_PAD - after;
    RECT {
        left: (left * scale).round() as i32,
        top: (PANEL_PAD * scale).round() as i32,
        right: ((left + BUTTONS[index].1) * scale).round() as i32,
        bottom: ((PANEL_HEIGHT - PANEL_PAD) * scale).round() as i32,
    }
}

unsafe fn button_at(lparam: LPARAM) -> Option<usize> {
    let scale = GetDpiForSystem() as f32 / 96.;
    let x = (lparam.0 as u16 as i16) as i32;
    let y = ((lparam.0 >> 16) as u16 as i16) as i32;
    (0..BUTTONS.len()).find(|&index| {
        let r = button_rect(index, scale);
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    })
}

unsafe fn paint_panel(hwnd: HWND, state: &PanelState) {
    let scale = GetDpiForSystem() as f32 / 96.;
    let mut ps = PAINTSTRUCT::default();
    let window_dc = BeginPaint(hwnd, &mut ps);
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let surface = buffer(window_dc, &client);
    let dc = surface.dc;
    let background = CreateSolidBrush(COLORREF(0x0031_2B2B));
    let border = CreateSolidBrush(COLORREF(0x005E_5555));
    let highlight = CreateSolidBrush(COLORREF(0x004C_4444));
    let accent = CreateSolidBrush(ACCENT);
    FillRect(dc, &client, background);
    FrameRect(dc, &client, border);
    let mut face = LOGFONTW {
        lfHeight: -((13. * scale).round() as i32),
        lfWeight: 400,
        ..Default::default()
    };
    for (slot, unit) in face
        .lfFaceName
        .iter_mut()
        .zip("Microsoft YaHei UI".encode_utf16())
    {
        *slot = unit;
    }
    let font = CreateFontIndirectW(&face);
    let old = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, COLORREF(0x00F0_EEEE));
    let auto = state.auto.get();
    let status = match (state.hover.get(), state.rows.get()) {
        (Some(0), _) if auto => "暂停自动滚动".to_string(),
        (Some(index), _) => BUTTONS[index].3.to_string(),
        (None, 0) => "准备中...".to_string(),
        _ if state.stuck.get() => "对不上画面 · 请慢点滚或滚回去一点".to_string(),
        (None, rows) if auto => format!("自动滚动中 · {rows} px"),
        (None, rows) if state.at_bottom.get() => format!("已滚到底 · {rows} px"),
        (None, rows) => format!("请滚动鼠标 · {rows} px"),
    };
    let mut text: Vec<u16> = status.encode_utf16().collect();
    let mut label_area = RECT {
        left: ((PANEL_PAD + 6.) * scale).round() as i32,
        top: 0,
        right: button_rect(0, scale).left - (6. * scale).round() as i32,
        bottom: client.bottom,
    };
    DrawTextW(
        dc,
        &mut text,
        &mut label_area,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    let mut icon_face = LOGFONTW {
        lfHeight: -((16. * scale).round() as i32),
        lfWeight: 400,
        ..Default::default()
    };
    for (slot, unit) in icon_face
        .lfFaceName
        .iter_mut()
        .zip("Segoe MDL2 Assets".encode_utf16())
    {
        *slot = unit;
    }
    let icon_font = CreateFontIndirectW(&icon_face);
    SelectObject(dc, icon_font);
    for (index, (label, _, _, _)) in BUTTONS.iter().enumerate() {
        let mut cell = button_rect(index, scale);
        if state.hover.get() == Some(index) || (index == 0 && auto) {
            FillRect(dc, &cell, highlight);
        } else if index == 1 {
            FillRect(dc, &cell, accent);
        }
        // The first button shows pause while it is scrolling.
        let glyph = if index == 0 && auto {
            "\u{E769}"
        } else {
            label
        };
        let mut text: Vec<u16> = glyph.encode_utf16().collect();
        DrawTextW(
            dc,
            &mut text,
            &mut cell,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
    SelectObject(dc, old);
    let _ = DeleteObject(font);
    let _ = DeleteObject(icon_font);
    flush(surface);
    for brush in [background, border, highlight, accent] {
        let _ = DeleteObject(brush);
    }
    let _ = EndPaint(hwnd, &ps);
}

unsafe extern "system" fn panel_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PanelState;
    match msg {
        // The strip never takes the focus away from the app being scrolled.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT if !state.is_null() => {
            paint_panel(hwnd, &*state);
            return LRESULT(0);
        }
        WM_MOUSEMOVE if !state.is_null() => {
            let state = &*state;
            let hover = button_at(lparam);
            if hover != state.hover.get() {
                state.hover.set(hover);
                let _ = InvalidateRect(hwnd, None, false);
            }
            if !state.tracking.get() {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    ..Default::default()
                };
                state.tracking.set(TrackMouseEvent(&mut track).is_ok());
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE_MESSAGE if !state.is_null() => {
            (*state).hover.set(None);
            (*state).tracking.set(false);
            let _ = InvalidateRect(hwnd, None, false);
            return LRESULT(0);
        }
        WM_LBUTTONUP if !state.is_null() => {
            let Some(index) = button_at(lparam) else {
                return LRESULT(0);
            };
            let message = BUTTONS[index].2;
            let _ = PostMessageW((*state).owner, message, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
