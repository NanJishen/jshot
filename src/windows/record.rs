//! Screen recording of the chosen region to an H.264 MP4 in the Downloads folder.
//!
//! The overlay closes, a thin red ring marks the region (a region-shaped window, so the region
//! stays click-through and never shows up in the video), and a small control strip with
//! **停止** and **放弃** sits next to it (excluded from capture). Frames are grabbed with GDI on
//! a timer, the mouse pointer is drawn into them, and Media Foundation's sink writer encodes
//! them (hardware encoder when there is one). Stopping is also possible from the tray menu or
//! by pressing the capture hotkey again.
use super::capture::Surface;
use ::windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        Media::MediaFoundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForSystem,
            Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
            WindowsAndMessaging::*,
        },
    },
};
use std::{cell::Cell, path::PathBuf, time::Instant};

/// Posted to the app window by the control strip's buttons.
pub const STOP: u32 = WM_APP + 48;
pub const CANCEL: u32 = WM_APP + 49;
pub const TIMER: usize = 5;

const FRAME_CLASS: PCWSTR = w!("JShot.Native.RecFrame");
const PANEL_CLASS: PCWSTR = w!("JShot.Native.RecPanel");
const TICK_MS: u32 = 33;
const FPS: u64 = 30;
const BORDER: i32 = 3;
const RED: COLORREF = COLORREF(0x0044_44E0); // BGR: #E04444
const WM_MOUSELEAVE_MESSAGE: u32 = 0x02A3;
const PANEL_WIDTH: f32 = 250.;
const PANEL_HEIGHT: f32 = 40.;
const PANEL_PAD: f32 = 5.;
/// Smallest region that can be recorded, in pixels.
pub const MIN_SIZE: i32 = 64;

type Button = (&'static str, f32, u32);
const BUTTONS: [Button; 2] = [("停止", 56., STOP), ("放弃", 56., CANCEL)];

struct PanelState {
    owner: HWND,
    seconds: Cell<u64>,
    hover: Cell<Option<usize>>,
    tracking: Cell<bool>,
}

pub struct Session {
    owner: HWND,
    region: RECT,
    frame: HWND,
    panel: HWND,
    state: *mut PanelState,
    surface: Surface,
    writer: Option<IMFSinkWriter>,
    stream: u32,
    path: PathBuf,
    started: Instant,
    last_time: i64,
    frames: u64,
}

/// Begin recording a screen region (the capture overlay must already be hidden).
pub unsafe fn start(owner: HWND, region: RECT) -> Result<Session> {
    // H.264 needs even dimensions.
    let width = (region.right - region.left) & !1;
    let height = (region.bottom - region.top) & !1;
    if width < MIN_SIZE || height < MIN_SIZE {
        return Err(Error::new(E_INVALIDARG, "录屏区域太小"));
    }
    let region = RECT {
        right: region.left + width,
        bottom: region.top + height,
        ..region
    };
    let path = super::local_save::recording_path().map_err(|e| Error::new(E_FAIL, e.as_str()))?;
    let surface = Surface::new(width, height)?;
    let (writer, stream) = create_writer(&path, width as u32, height as u32)?;

    let instance = GetModuleHandleW(None)?;
    let frame_class = WNDCLASSW {
        lpfnWndProc: Some(frame_proc),
        hInstance: instance.into(),
        lpszClassName: FRAME_CLASS,
        hbrBackground: CreateSolidBrush(RED),
        ..Default::default()
    };
    let panel_class = WNDCLASSW {
        lpfnWndProc: Some(panel_proc),
        hInstance: instance.into(),
        lpszClassName: PANEL_CLASS,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    };
    // Registering again fails harmlessly once a class exists.
    RegisterClassW(&frame_class);
    RegisterClassW(&panel_class);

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
        seconds: Cell::new(0),
        hover: Cell::new(None),
        tracking: Cell::new(false),
    }));
    SetWindowLongPtrW(panel, GWLP_USERDATA, state as isize);
    // Keep the control strip out of the video when a tall region forces it inside.
    let _ = SetWindowDisplayAffinity(panel, WDA_EXCLUDEFROMCAPTURE);
    let _ = ShowWindow(frame, SW_SHOWNOACTIVATE);
    let _ = ShowWindow(panel, SW_SHOWNOACTIVATE);

    SetTimer(owner, TIMER, TICK_MS, None);
    Ok(Session {
        owner,
        region,
        frame,
        panel,
        state,
        surface,
        writer: Some(writer),
        stream,
        path,
        started: Instant::now(),
        last_time: -1,
        frames: 0,
    })
}

/// An H.264 MP4 sink writer taking top-left-origin RGB32 frames.
unsafe fn create_writer(
    path: &std::path::Path,
    width: u32,
    height: u32,
) -> Result<(IMFSinkWriter, u32)> {
    MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
    let result = (|| -> Result<(IMFSinkWriter, u32)> {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or_else(|| Error::from(E_FAIL))?;
        attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        let url: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let writer = MFCreateSinkWriterFromURL(
            PCWSTR(url.as_ptr()),
            None::<&IMFByteStream>,
            Some(&attributes),
        )?;
        let size = (u64::from(width) << 32) | u64::from(height);
        let rate = (FPS << 32) | 1;
        let square = (1u64 << 32) | 1;
        let bitrate = (width * height * 4).clamp(2_000_000, 16_000_000);

        let output = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        output.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        output.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        output.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
        output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, square)?;
        let stream = writer.AddStream(&output)?;

        // Frames are written bottom-up, the default for RGB32, so no stride is declared.
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        input.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
        input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, square)?;
        writer.SetInputMediaType(stream, &input, None::<&IMFAttributes>)?;
        writer.BeginWriting()?;
        Ok((writer, stream))
    })();
    if result.is_err() {
        let _ = MFShutdown();
        let _ = std::fs::remove_file(path);
    }
    result
}

impl Session {
    /// Grab one frame (with the mouse pointer) and hand it to the encoder.
    pub unsafe fn tick(&mut self) {
        let Some(writer) = self.writer.clone() else {
            return;
        };
        // Whole 100 ns units since the start; skip ticks that would not advance the clock.
        let time = (self.started.elapsed().as_micros() * 10) as i64;
        if time <= self.last_time + 100_000 {
            return;
        }
        if self.grab().is_err() {
            return;
        }
        if self.write(&writer, time).is_ok() {
            self.last_time = time;
            self.frames += 1;
        }
        let seconds = self.started.elapsed().as_secs();
        if seconds != (*self.state).seconds.get() {
            (*self.state).seconds.set(seconds);
            let _ = InvalidateRect(self.panel, None, false);
        }
    }

    unsafe fn grab(&self) -> Result<()> {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(Error::from_win32());
        }
        let result = BitBlt(
            self.surface.dc,
            0,
            0,
            self.surface.width,
            self.surface.height,
            screen,
            self.region.left,
            self.region.top,
            SRCCOPY | CAPTUREBLT,
        );
        ReleaseDC(None, screen);
        result?;
        self.draw_cursor();
        GdiFlush().ok()
    }

    unsafe fn draw_cursor(&self) {
        let mut cursor = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut cursor).is_err() || cursor.flags != CURSOR_SHOWING {
            return;
        }
        let mut icon = ICONINFO::default();
        let (mut hot_x, mut hot_y) = (0, 0);
        if GetIconInfo(HICON(cursor.hCursor.0), &mut icon).is_ok() {
            hot_x = icon.xHotspot as i32;
            hot_y = icon.yHotspot as i32;
            if !icon.hbmMask.is_invalid() {
                let _ = DeleteObject(icon.hbmMask);
            }
            if !icon.hbmColor.is_invalid() {
                let _ = DeleteObject(icon.hbmColor);
            }
        }
        let _ = DrawIconEx(
            self.surface.dc,
            cursor.ptScreenPos.x - self.region.left - hot_x,
            cursor.ptScreenPos.y - self.region.top - hot_y,
            HICON(cursor.hCursor.0),
            0,
            0,
            0,
            HBRUSH::default(),
            DI_NORMAL,
        );
    }

    unsafe fn write(&self, writer: &IMFSinkWriter, time: i64) -> Result<()> {
        let (width, height) = (self.surface.width as usize, self.surface.height as usize);
        let row = width * 4;
        let buffer = MFCreateMemoryBuffer((row * height) as u32)?;
        let mut data = std::ptr::null_mut::<u8>();
        buffer.Lock(&mut data, None, None)?;
        // The DIB is top-down and RGB32 frames are expected bottom-up: copy the rows flipped.
        let pixels = self.surface.pixels();
        for y in 0..height {
            std::ptr::copy_nonoverlapping(
                pixels.as_ptr().add(y * row),
                data.add((height - 1 - y) * row),
                row,
            );
        }
        buffer.Unlock()?;
        buffer.SetCurrentLength((row * height) as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(10_000_000 / FPS as i64)?;
        writer.WriteSample(self.stream, &sample)
    }

    /// Flush the encoder and close the file.
    unsafe fn close_writer(&mut self) -> bool {
        let Some(writer) = self.writer.take() else {
            return false;
        };
        let ok = self.frames > 0 && writer.Finalize().is_ok();
        drop(writer);
        let _ = MFShutdown();
        ok
    }

    /// Stop recording. With `keep` the file is finished and its path returned; otherwise (or when
    /// nothing could be written) it is deleted.
    pub unsafe fn finish(mut self, keep: bool) -> Option<PathBuf> {
        let _ = KillTimer(self.owner, TIMER);
        let finished = self.close_writer();
        if keep && finished {
            Some(self.path.clone())
        } else {
            let _ = std::fs::remove_file(&self.path);
            None
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(self.owner, TIMER);
            // Dropped without `finish` (e.g. the app quits): still leave a playable file.
            if self.writer.is_some() && !self.close_writer() {
                let _ = std::fs::remove_file(&self.path);
            }
            let _ = DestroyWindow(self.panel);
            let _ = DestroyWindow(self.frame);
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
    let accent = CreateSolidBrush(RED);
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
    let seconds = state.seconds.get();
    let status = format!(
        "● 录屏中 {:02}:{:02}",
        seconds / 60,
        seconds % 60
    );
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
        // The strip never takes the focus away from the app being recorded.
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
