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
                RegisterHotKey, TrackMouseEvent, UnregisterHotKey, MOD_NOREPEAT, TME_LEAVE,
                TRACKMOUSEEVENT,
            },
            WindowsAndMessaging::*,
        },
    },
};
use std::cell::Cell;

/// Posted to the app window by the control strip's buttons.
pub const CANCEL: u32 = WM_APP + 42;
pub const COPY: u32 = WM_APP + 46;
pub const SAVE: u32 = WM_APP + 47;
pub const TIMER: usize = 4;
pub const HOTKEY_DONE: i32 = 0x4A01;
pub const HOTKEY_CANCEL: i32 = 0x4A02;

const FRAME_CLASS: PCWSTR = w!("JShot.Native.LongFrame");
const PANEL_CLASS: PCWSTR = w!("JShot.Native.LongPanel");
const PREVIEW_CLASS: PCWSTR = w!("JShot.Native.LongPreview");
const TICK_MS: u32 = 80;
const BORDER: i32 = 3;
const ACCENT: COLORREF = COLORREF(0x00D8_6558);
const WM_MOUSELEAVE_MESSAGE: u32 = 0x02A3;
const PANEL_WIDTH: f32 = 360.;
const PANEL_HEIGHT: f32 = 40.;
const PANEL_PAD: f32 = 5.;

/// The strip's buttons as (label, width, message).
type Button = (&'static str, f32, u32);
const BUTTONS: [Button; 3] = [
    ("复制", 56., COPY),
    ("保存", 56., SAVE),
    ("放弃", 56., CANCEL),
];

/// What the control strip shows and reacts to; owned by the session, read by the strip's window.
struct PanelState {
    owner: HWND,
    rows: Cell<usize>,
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
    last_preview_key: (usize, usize),
    last_preview_rect: RECT,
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
        let (width, height) = self.size();
        let Ok(frame) = Surface::capture(self.region.left, self.region.top, width, height) else {
            return;
        };
        self.ticks += 1;
        let stable = frame == self.previous;
        self.previous = frame;

        let Some(stitcher) = self.stitcher.as_mut() else {
            // Wait briefly for the overlay to hide, but don't stall on animated pages or
            // immediate manual scrolling.
            if self.ticks < 2 || (!stable && self.ticks < 3) {
                return;
            }
            self.stitcher = Some(Stitcher::new(
                width as usize,
                height as usize,
                self.previous.clone(),
            ));
            self.sync_ui();
            return;
        };

        if self.previous != stitcher.last_frame()
            && stitcher.push_manual(self.previous.clone()).is_some()
        {
            self.sync_ui();
        }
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

unsafe fn paint_preview(hwnd: HWND, state: &PreviewState) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut ps);
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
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
            let visible = ((inner_h as f64 * width as f64 / inner_w as f64).floor() as usize)
                .clamp(1, rows);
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
    let dc = BeginPaint(hwnd, &mut ps);
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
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
    let status = match state.rows.get() {
        0 => "长截图 · 准备中...".to_string(),
        rows => format!("长截图 · 请滚动鼠标 · {rows} px"),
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
    for (index, (label, _, _)) in BUTTONS.iter().enumerate() {
        let mut cell = button_rect(index, scale);
        if state.hover.get() == Some(index) {
            FillRect(dc, &cell, highlight);
        } else if index == 0 {
            FillRect(dc, &cell, accent);
        }
        let mut text: Vec<u16> = label.encode_utf16().collect();
        DrawTextW(
            dc,
            &mut text,
            &mut cell,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
    SelectObject(dc, old);
    let _ = DeleteObject(font);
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
