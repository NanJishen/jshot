//! Pinned screenshots: borderless always-on-top windows you can drag and zoom with the wheel.
//! Right-click or Space asks the app to reopen the capture editor on the pinned image.
use super::capture::Surface;
use ::windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
};

const CLASS: PCWSTR = w!("JShot.Native.Pin");
const MIN_EDGE: f32 = 48.;
const MAX_SCALE: f32 = 8.;
const MAX_EDGE: f32 = 8192.;
/// Posted to the app window; lparam carries the pin's window handle.
pub const EDIT: u32 = WM_APP + 40;

struct Pin {
    surface: Surface,
    // The app window, which reopens the editor.
    owner: HWND,
    // Current window size divided by the image's own size.
    scale: f32,
    // Exact top-left on screen. Zooming computes from this rather than the rounded window
    // rectangle, so repeated wheel steps do not drift or jitter.
    left: f32,
    top: f32,
    // Cursor and window origin (screen coordinates) at the start of a drag.
    drag: Option<(POINT, POINT)>,
    // The drag started from the editor: reopen it when the button is released.
    reedit: bool,
}

/// Show `surface` in a new pinned window with its top-left corner at screen (x, y).
/// The window owns the surface and frees it when closed (Esc or double-click).
pub unsafe fn create(surface: Surface, x: i32, y: i32, owner: HWND) -> Result<()> {
    let instance = GetModuleHandleW(None)?;
    let class = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: CLASS,
        hCursor: LoadCursorW(None, IDC_SIZEALL)?,
        ..Default::default()
    };
    // Registering again fails harmlessly once the class exists.
    RegisterClassW(&class);
    let (width, height) = (surface.width, surface.height);
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        CLASS,
        w!("极限截图"),
        WS_POPUP,
        x,
        y,
        width,
        height,
        None,
        None,
        instance,
        None,
    )?;
    let pin = Box::new(Pin {
        surface,
        owner,
        scale: 1.,
        left: x as f32,
        top: y as f32,
        drag: None,
        reedit: false,
    });
    let pin = Box::into_raw(pin);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, pin as isize);
    present(hwnd, &*pin, x, y, width, height);
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    Ok(())
}

/// Redraw the pin at the given screen rectangle in one step. A layered window takes its
/// position, size and pixels together, so zooming never shows a half-updated frame.
unsafe fn present(hwnd: HWND, pin: &Pin, x: i32, y: i32, width: i32, height: i32) {
    let Ok(view) = Surface::new(width, height) else {
        return;
    };
    SetStretchBltMode(view.dc, HALFTONE);
    let _ = SetBrushOrgEx(view.dc, 0, 0, None);
    let _ = StretchBlt(
        view.dc,
        0,
        0,
        width,
        height,
        pin.surface.dc,
        0,
        0,
        pin.surface.width,
        pin.surface.height,
        SRCCOPY,
    );
    let _ = GdiFlush();
    view.make_opaque();
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        HDC::default(),
        Some(&POINT { x, y }),
        Some(&SIZE {
            cx: width,
            cy: height,
        }),
        view.dc,
        Some(&POINT { x: 0, y: 0 }),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
}

/// Replace the pinned image (for example with one carrying new annotations) and show it with
/// its top-left corner at screen (x, y), at the new image's own size.
pub unsafe fn replace_image(hwnd: HWND, surface: Surface, x: i32, y: i32) {
    if !IsWindow(hwnd).as_bool() {
        return;
    }
    let pin = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Pin;
    if pin.is_null() {
        return;
    }
    let (width, height) = (surface.width, surface.height);
    let pin = &mut *pin;
    pin.surface = surface;
    pin.scale = 1.;
    pin.left = x as f32;
    pin.top = y as f32;
    present(hwnd, pin, x, y, width, height);
}

/// Start dragging a pin with the mouse button that is already down, and reopen the editor when
/// the button is released.
pub unsafe fn begin_drag(hwnd: HWND) {
    if !IsWindow(hwnd).as_bool() {
        return;
    }
    let pin = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Pin;
    if pin.is_null() {
        return;
    }
    let mut cursor = POINT::default();
    let mut rect = RECT::default();
    if GetCursorPos(&mut cursor).is_ok() && GetWindowRect(hwnd, &mut rect).is_ok() {
        (*pin).drag = Some((
            cursor,
            POINT {
                x: rect.left,
                y: rect.top,
            },
        ));
        (*pin).reedit = true;
        SetCapture(hwnd);
    }
}

/// Draw the pinned image, at its current on-screen size, into a captured BGRA screen buffer
/// (`width` x `height` pixels whose top-left is the screen point `origin`). Returns the pin's
/// screen rectangle, or None if it no longer exists.
pub unsafe fn draw_into(
    hwnd: HWND,
    pixels: &mut [u8],
    width: i32,
    height: i32,
    origin: POINT,
) -> Option<RECT> {
    if !IsWindow(hwnd).as_bool() {
        return None;
    }
    let pin = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Pin;
    if pin.is_null() {
        return None;
    }
    let mut rect = RECT::default();
    GetWindowRect(hwnd, &mut rect).ok()?;
    let pin = &*pin;
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    // Scale the image to its on-screen size in a scratch surface (same top-down layout).
    let scaled = Surface::new(w, h).ok()?;
    SetStretchBltMode(scaled.dc, HALFTONE);
    let _ = SetBrushOrgEx(scaled.dc, 0, 0, None);
    let _ = StretchBlt(
        scaled.dc,
        0,
        0,
        w,
        h,
        pin.surface.dc,
        0,
        0,
        pin.surface.width,
        pin.surface.height,
        SRCCOPY,
    );
    let _ = GdiFlush();
    let source = scaled.pixels();
    // Copy the part that lies on the captured screen over the frozen pixels.
    let (left, top) = (rect.left - origin.x, rect.top - origin.y);
    let (x0, x1) = (left.max(0), (left + w).min(width));
    if x0 < x1 {
        for row in 0..h {
            let y = top + row;
            if y < 0 || y >= height {
                continue;
            }
            let from = ((row * w + (x0 - left)) * 4) as usize;
            let to = ((y * width + x0) * 4) as usize;
            let len = ((x1 - x0) * 4) as usize;
            let line = &mut pixels[to..to + len];
            line.copy_from_slice(&source[from..from + len]);
            for pixel in line.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
    }
    Some(rect)
}

unsafe fn zoom(hwnd: HWND, pin: &mut Pin, wparam: WPARAM, lparam: LPARAM) {
    let notches = ((wparam.0 >> 16) as u16 as i16) as f32 / 120.;
    let cursor = POINT {
        x: (lparam.0 as u16 as i16) as i32,
        y: ((lparam.0 >> 16) as u16 as i16) as i32,
    };
    let (image_width, image_height) = (pin.surface.width as f32, pin.surface.height as f32);
    let min_scale = (MIN_EDGE / image_width.min(image_height)).min(1.);
    let max_scale = MAX_SCALE
        .min(MAX_EDGE / image_width.max(image_height))
        .max(min_scale);
    let scale = (pin.scale * 1.1f32.powf(notches)).clamp(min_scale, max_scale);
    if (scale - pin.scale).abs() < 1e-4 {
        return;
    }
    // Keep the image point under the cursor fixed, working in exact (float) coordinates.
    let fraction_x = (cursor.x as f32 - pin.left) / (image_width * pin.scale);
    let fraction_y = (cursor.y as f32 - pin.top) / (image_height * pin.scale);
    let (width, height) = (image_width * scale, image_height * scale);
    pin.left = cursor.x as f32 - fraction_x * width;
    pin.top = cursor.y as f32 - fraction_y * height;
    pin.scale = scale;
    present(
        hwnd,
        pin,
        pin.left.round() as i32,
        pin.top.round() as i32,
        width.round().max(1.) as i32,
        height.round().max(1.) as i32,
    );
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pin = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Pin;
    match msg {
        WM_SETCURSOR => {
            if let Ok(cursor) = LoadCursorW(None, IDC_SIZEALL) {
                SetCursor(cursor);
            }
            return LRESULT(1);
        }
        WM_ERASEBKGND => return LRESULT(1),
        // Dragging is handled here instead of through a caption hit-test: Windows keeps a
        // caption's top edge on screen, which made pins snap back when dragged upward.
        WM_LBUTTONDOWN if !pin.is_null() => {
            let pin = &mut *pin;
            let mut cursor = POINT::default();
            let mut rect = RECT::default();
            if GetCursorPos(&mut cursor).is_ok() && GetWindowRect(hwnd, &mut rect).is_ok() {
                pin.drag = Some((
                    cursor,
                    POINT {
                        x: rect.left,
                        y: rect.top,
                    },
                ));
                SetCapture(hwnd);
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE if !pin.is_null() => {
            if let Some((start, origin)) = (*pin).drag {
                let mut cursor = POINT::default();
                if GetCursorPos(&mut cursor).is_ok() {
                    let (x, y) = (origin.x + cursor.x - start.x, origin.y + cursor.y - start.y);
                    (*pin).left = x as f32;
                    (*pin).top = y as f32;
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP if !pin.is_null() => {
            (*pin).drag = None;
            let _ = ReleaseCapture();
            if std::mem::take(&mut (*pin).reedit) {
                let _ = PostMessageW((*pin).owner, EDIT, WPARAM(0), LPARAM(hwnd.0 as isize));
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED if !pin.is_null() => {
            (*pin).drag = None;
            (*pin).reedit = false;
        }
        WM_MOUSEWHEEL if !pin.is_null() => {
            zoom(hwnd, &mut *pin, wparam, lparam);
            return LRESULT(0);
        }
        // Right-click or Space reopens the capture toolbar on this image to keep annotating.
        WM_RBUTTONUP if !pin.is_null() => {
            let _ = PostMessageW((*pin).owner, EDIT, WPARAM(0), LPARAM(hwnd.0 as isize));
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == 0x20 && !pin.is_null() => {
            // Ignore auto-repeat so holding Space does not reopen the editor twice.
            if lparam.0 & (1 << 30) == 0 {
                let _ = PostMessageW((*pin).owner, EDIT, WPARAM(0), LPARAM(hwnd.0 as isize));
            }
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == 0x1b => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_NCDESTROY if !pin.is_null() => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(pin));
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
