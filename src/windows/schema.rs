use super::*;
use crate::input::{self, Action, Bindings, Shortcut};
use ::windows::Win32::UI::Controls::WM_MOUSELEAVE;
pub(super) mod motion;
use motion::Tween;
const MOTION_TIMER: usize = 18;

pub(super) fn animations_enabled() -> bool {
    let mut enabled = BOOL(0);
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && enabled.as_bool()
    }
}

// Emphasis, recording, and enabled weights are shared by live and offscreen rendering.
pub fn control_states(
    bindings: &Bindings,
    focus: Option<usize>,
    listening: Option<usize>,
    hover: Option<usize>,
) -> [[f32; 3]; 17] {
    std::array::from_fn(|index| {
        let enabled = index != RESET || bindings != &Bindings::default();
        [
            f32::from(enabled && (focus == Some(index) || hover == Some(index))),
            f32::from(listening == Some(index)),
            f32::from(enabled),
        ]
    })
}

pub const APPLY: u32 = WM_APP + 2;
pub const WIDTH: f32 = 344.;
pub const HEIGHT: f32 = 294.;
const CLASS: PCWSTR = w!("JShot.Native.InputSchema");
const RESET: usize = 15;
const CLOSE: usize = 16;
thread_local! { static WINDOW: RefCell<Option<Schema>> = const { RefCell::new(None) }; }

// All rows share the same column calculation, including hit targets.
pub fn icon_rect(index: usize) -> Rect {
    // First row: the six drawing tools and pin. Second row: long screenshot, text recognition,
    // copy, save, undo, redo, clear. Both rows use seven columns.
    let column = if index == 0 {
        0
    } else if index <= 7 {
        index - 1
    } else {
        index - 8
    };
    let pitch = 312. / 7.;
    let x = 16. + pitch * column as f32 + (pitch - 34.) / 2.;
    let y = if index == 0 {
        49.
    } else if index <= 7 {
        108.
    } else {
        206.
    };
    Rect {
        left: x,
        top: y,
        right: x + 34.,
        bottom: y + 32.,
    }
}
pub fn key_rect(index: usize, text_width: f32) -> Rect {
    if index == 0 {
        let width = (text_width + 14.).clamp(27., 235.);
        return Rect {
            left: 320. - width,
            top: 53.,
            right: 320.,
            bottom: 78.,
        };
    }
    let icon = icon_rect(index);
    let width = (text_width + 14.).clamp(27., 44.);
    let center = (icon.left + icon.right) / 2.;
    Rect {
        left: center - width / 2.,
        right: center + width / 2.,
        top: icon.bottom + 10.,
        bottom: icon.bottom + 35.,
    }
}
pub fn reset_rect() -> Rect {
    Rect {
        left: 270.,
        top: 11.,
        right: 296.,
        bottom: 39.,
    }
}
pub fn close_rect() -> Rect {
    Rect {
        left: 305.,
        top: 11.,
        right: 331.,
        bottom: 39.,
    }
}
pub fn label(bindings: &Bindings, index: usize) -> String {
    if index == 0 {
        bindings.capture.label()
    } else {
        bindings.label(Action::ALL[index - 1])
    }
}
fn point_in(lparam: LPARAM, scale: f32) -> Point {
    Point::new(
        (lparam.0 as u16 as i16) as f32 / scale,
        ((lparam.0 >> 16) as u16 as i16) as f32 / scale,
    )
}

pub struct Schema {
    hwnd: HWND,
    owner: HWND,
    pub bindings: Bindings,
    pub key_rects: [Rect; 15],
    pub theme: Theme,
    pub focus: Option<usize>,
    pub listening: Option<usize>,
    pub hover: Option<usize>,
    opacity: Tween<1>,
    colors: [Tween<3>; 17],
    visible: bool,
    closing: bool,
    animations: bool,
    timer_running: bool,
    last_alpha: Option<u8>,
    renderer: render::Renderer,
    scale: f32,
    window_size: (i32, i32),
    pending: Option<Bindings>,
    // Do not accept keys that were held before recording began.
    blocked: Vec<u16>,
}
impl Schema {
    fn refresh_keys(&mut self) {
        match unsafe { self.renderer.schema_keys(&self.bindings) } {
            Ok(keys) => self.key_rects = keys,
            Err(error) => eprintln!("Could not measure shortcuts: {error}"),
        }
    }
    fn hit(&self, point: Point) -> Option<usize> {
        if close_rect().contains(point) {
            return Some(CLOSE);
        }
        if reset_rect().contains(point) {
            return Some(RESET);
        }
        (0..15).find(|&index| self.key_rects[index].contains(point))
    }
    fn drag_hit(&self, point: Point) -> u32 {
        if self.hit(point).is_some() {
            HTCLIENT
        } else {
            HTCAPTION
        }
    }
    unsafe fn repaint(&self) {
        let _ = InvalidateRect(self.hwnd, None, false);
    }
    pub fn colors(&self) -> [[f32; 3]; 17] {
        let now = Instant::now();
        self.colors.map(|color| color.sample(now))
    }
    unsafe fn sync_colors(&mut self) {
        if !self.closing {
            let now = Instant::now();
            let targets = control_states(&self.bindings, self.focus, self.listening, self.hover);
            for (color, target) in self.colors.iter_mut().zip(targets) {
                color.retarget(target, motion::COLOR, now);
                if !self.animations || !self.visible {
                    color.settle();
                }
            }
        }
        self.schedule();
    }
    unsafe fn stop_timer(&mut self) {
        if self.timer_running {
            let _ = KillTimer(self.hwnd, MOTION_TIMER);
            self.timer_running = false;
        }
    }
    unsafe fn schedule(&mut self) {
        let now = Instant::now();
        let active = self.opacity.active(now) || self.colors.iter().any(|color| color.active(now));
        if self.visible && self.animations && active {
            if self.timer_running {
                return;
            }
            if SetTimer(self.hwnd, MOTION_TIMER, 16, None) != 0 {
                self.timer_running = true;
                return;
            }
            // A failed timer must never leave a transparent or undismissable window.
            self.opacity.settle();
            self.colors.iter_mut().for_each(Tween::settle);
        }
        self.stop_timer();
        self.apply_opacity();
    }
    unsafe fn apply_opacity(&mut self) {
        let alpha = (self.opacity.sample(Instant::now())[0] * 255.).round() as u8;
        if self.last_alpha != Some(alpha) {
            let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            if style & WS_EX_LAYERED.0 != 0 {
                match SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA) {
                    Ok(()) => self.last_alpha = Some(alpha),
                    Err(error) => {
                        eprintln!("Input schema opacity failed: {error}");
                        // Fall back to an ordinary opaque window if layered rendering is unavailable.
                        SetWindowLongW(self.hwnd, GWL_EXSTYLE, (style & !WS_EX_LAYERED.0) as i32);
                        self.animations = false;
                        self.opacity.settle();
                        self.colors.iter_mut().for_each(Tween::settle);
                        self.stop_timer();
                    }
                }
            }
        }
        if self.closing && !self.opacity.active(Instant::now()) {
            self.hide();
        }
    }
    unsafe fn prepare_show(&mut self) -> bool {
        let entering = !self.visible || self.closing;
        self.animations = animations_enabled()
            && GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 != 0;
        // Hold the displayed opacity until the first visible frame has been presented.
        if entering {
            self.stop_timer();
            self.opacity = Tween::new(self.opacity.sample(Instant::now()), Instant::now());
        }
        self.visible = true;
        self.closing = false;
        self.apply_opacity();
        entering
    }
    unsafe fn finish_show(&mut self, entering: bool) -> Result<()> {
        // HWND targets present to the associated window; paint after showing it at held opacity.
        // Start the fade clock after rendering so cold-start work cannot consume its first frames.
        self.renderer.paint_schema(self)?;
        if entering {
            self.opacity.retarget([1.], motion::OPEN, Instant::now());
        }
        if !self.animations {
            self.opacity.settle();
        }
        self.sync_colors();
        self.apply_opacity();
        Ok(())
    }
    unsafe fn dismiss(&mut self) {
        if self.closing {
            return;
        }
        self.cancel();
        self.focus = None;
        self.hover = None;
        self.closing = true;
        self.opacity.retarget([0.], motion::CLOSE, Instant::now());
        if !self.animations {
            self.opacity.settle();
        }
        self.schedule();
    }
    unsafe fn cancel(&mut self) {
        self.listening = None;
        self.blocked.clear();
    }
    unsafe fn hide(&mut self) {
        self.cancel();
        self.focus = None;
        self.hover = None;
        self.visible = false;
        self.closing = false;
        self.opacity = Tween::new([0.], Instant::now());
        self.colors = control_states(&self.bindings, None, None, None)
            .map(|state| Tween::new(state, Instant::now()));
        self.stop_timer();
        let _ = ShowWindow(self.hwnd, SW_HIDE);
    }
    unsafe fn request(&mut self, bindings: Bindings) {
        self.cancel();
        self.resize();
        if self.bindings == bindings {
            self.repaint();
            return;
        }
        self.pending = Some(bindings);
        let _ = PostMessageW(self.owner, APPLY, WPARAM(0), LPARAM(0));
    }
    unsafe fn activate(&mut self, index: usize) {
        self.cancel();
        self.focus = Some(index);
        match index {
            CLOSE => self.dismiss(),
            RESET if self.bindings != Bindings::default() => self.request(Bindings::default()),
            RESET => {}
            _ => {
                self.listening = Some(index);
                self.blocked = (1..=254)
                    .filter(|&key| GetAsyncKeyState(key as i32) < 0)
                    .collect();
            }
        }
        self.resize();
        self.repaint();
    }
    unsafe fn key(&mut self, key: u16, repeat: bool) {
        if repeat {
            return;
        }
        if let Some(index) = self.listening {
            if key == 0x09 {
                self.cancel();
            } else {
                if self.blocked.contains(&key) {
                    return;
                }
                let mut bindings = self.bindings.clone();
                let result = if index == 0 {
                    if input::is_modifier(key) {
                        return;
                    }
                    let mut modifiers = 0;
                    for (vk, flag) in [
                        (0x11, input::CTRL),
                        (0x12, input::ALT),
                        (0x10, input::SHIFT),
                        (0x5b, input::WIN),
                        (0x5c, input::WIN),
                    ] {
                        if GetKeyState(vk) < 0 {
                            modifiers |= flag;
                        }
                    }
                    bindings.capture = Shortcut { key, modifiers };
                    bindings.capture.validate()
                } else if (GetKeyState(0x11) < 0 && input::normalize_key(key) != 0x11)
                    || GetKeyState(0x12) < 0
                    || GetKeyState(0x10) < 0
                    || GetKeyState(0x5b) < 0
                    || GetKeyState(0x5c) < 0
                {
                    Err("请使用不带修饰键的单个按键。".into())
                } else {
                    bindings.set(Action::ALL[index - 1], key)
                };
                match result {
                    Ok(()) => self.request(bindings),
                    Err(_) => return,
                }
                self.resize();
                self.repaint();
                return;
            }
        }
        match key {
            0x09 => {
                let backwards = GetKeyState(0x10) < 0;
                let mut index = self.focus.unwrap_or(if backwards { 0 } else { CLOSE });
                loop {
                    index = if backwards {
                        (index + 16) % 17
                    } else {
                        (index + 1) % 17
                    };
                    if index != RESET || self.bindings != Bindings::default() {
                        break;
                    }
                }
                self.cancel();
                self.resize();
                self.focus = Some(index);
            }
            0x0d | 0x20 => {
                if let Some(index) = self.focus {
                    self.activate(index)
                }
            }
            _ => {}
        }
        self.repaint();
    }
    unsafe fn resize(&mut self) {
        let height = HEIGHT;
        let size = (
            (WIDTH * self.scale).round() as i32,
            (height * self.scale).round() as i32,
        );
        if self.window_size == size {
            return;
        }
        self.window_size = size;
        let _ = SetWindowPos(
            self.hwnd,
            None,
            0,
            0,
            (WIDTH * self.scale).round() as i32,
            (height * self.scale).round() as i32,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let _ = self.renderer.target.Resize(
            &::windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
                width: (WIDTH * self.scale).round() as u32,
                height: (height * self.scale).round() as u32,
            },
        );
        let region = CreateRoundRectRgn(
            0,
            0,
            (WIDTH * self.scale).round() as i32 + 1,
            (height * self.scale).round() as i32 + 1,
            (20. * self.scale) as i32,
            (20. * self.scale) as i32,
        );
        if SetWindowRgn(self.hwnd, region, true) == 0 {
            let _ = DeleteObject(region);
        }
    }
    unsafe fn message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if self.closing
            && matches!(
                msg,
                WM_LBUTTONDOWN
                    | WM_NCLBUTTONDOWN
                    | WM_MOUSEMOVE
                    | WM_MOUSELEAVE
                    | WM_KEYDOWN
                    | WM_SYSKEYDOWN
                    | WM_KEYUP
                    | WM_SYSKEYUP
            )
        {
            return Some(LRESULT(0));
        }
        match msg {
            WM_NCHITTEST if self.closing => return Some(LRESULT(HTTRANSPARENT as isize)),
            WM_MOUSEACTIVATE if self.closing => return Some(LRESULT(MA_NOACTIVATEANDEAT as isize)),
            WM_TIMER if wparam.0 == MOTION_TIMER => {
                self.apply_opacity();
                self.repaint();
            }
            WM_SETTINGCHANGE => {
                self.animations = animations_enabled()
                    && GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 != 0;
                if !self.animations {
                    self.opacity.settle();
                    self.colors.iter_mut().for_each(Tween::settle);
                }
                self.repaint();
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(self.hwnd, &mut ps);
                let result = self.renderer.paint_schema(self);
                let _ = EndPaint(self.hwnd, &ps);
                if let Err(error) = result {
                    eprintln!("Input schema rendering failed: {error}");
                }
            }
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_NCHITTEST => {
                let mut p = POINT {
                    x: lparam.0 as u16 as i16 as i32,
                    y: (lparam.0 >> 16) as u16 as i16 as i32,
                };
                let _ = ScreenToClient(self.hwnd, &mut p);
                let point = Point::new(p.x as f32 / self.scale, p.y as f32 / self.scale);
                return Some(LRESULT(self.drag_hit(point) as isize));
            }
            WM_SETCURSOR => {
                let clickable = self
                    .hover
                    .is_some_and(|index| index != RESET || self.bindings != Bindings::default());
                if let Ok(cursor) = LoadCursorW(None, if clickable { IDC_HAND } else { IDC_ARROW })
                {
                    SetCursor(cursor);
                }
                return Some(LRESULT(1));
            }
            WM_MOUSEMOVE => {
                let point = point_in(lparam, self.scale);
                let next = self.hit(point);
                if self.hover != next {
                    self.hover = next;
                    self.repaint();
                }
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    ..Default::default()
                };
                let _ = TrackMouseEvent(&mut track);
            }
            WM_MOUSELEAVE => {
                self.hover = None;
                self.repaint();
            }
            WM_NCLBUTTONDOWN if wparam.0 == HTCAPTION as usize => {
                self.cancel();
                self.focus = None;
                self.hover = None;
                self.sync_colors();
                self.repaint();
                // Let Win32 run its native move loop after releasing WINDOW's mutable borrow.
                return None;
            }
            WM_LBUTTONDOWN => {
                let _ = SetFocus(self.hwnd);
                if let Some(index) = self.hit(point_in(lparam, self.scale)) {
                    self.activate(index);
                } else {
                    self.cancel();
                    self.focus = None;
                    self.repaint();
                }
            }
            WM_SYSKEYDOWN
                if self.listening.is_none() && wparam.0 == 0x73 && GetKeyState(0x12) < 0 =>
            {
                self.dismiss()
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.key(wparam.0 as u16, lparam.0 & (1 << 30) != 0),
            WM_KEYUP | WM_SYSKEYUP => self.blocked.retain(|&key| key != wparam.0 as u16),
            WM_KILLFOCUS => {
                // Only the close button dismisses; losing focus just stops any recording.
                self.cancel();
                self.focus = None;
                self.hover = None;
                self.repaint();
            }
            WM_CLOSE => self.dismiss(),
            WM_DPICHANGED => {
                self.scale = (wparam.0 & 0xffff) as f32 / 96.;
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    r.left,
                    r.top,
                    (WIDTH * self.scale) as i32,
                    (HEIGHT * self.scale) as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                if let Ok(renderer) = new_renderer(self.hwnd, self.scale, self.theme) {
                    self.renderer = renderer;
                }
                self.refresh_keys();
                self.resize();
                self.repaint();
            }
            _ => return None,
        }
        self.sync_colors();
        Some(LRESULT(0))
    }
}
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let result = WINDOW.with(|window| {
        window.try_borrow_mut().ok().and_then(|mut window| {
            window
                .as_mut()
                .and_then(|window| window.message(msg, wparam, lparam))
        })
    });
    result.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam))
}
unsafe fn new_renderer(hwnd: HWND, scale: f32, theme: Theme) -> Result<render::Renderer> {
    let width = (WIDTH * scale).round() as u32;
    let height = (HEIGHT * scale).round() as u32;
    render::Renderer::new(
        hwnd,
        width,
        height,
        &vec![0; (width * height * 4) as usize],
        scale,
        theme,
    )
}
unsafe fn show_window(hwnd: HWND) -> Result<()> {
    let entering = WINDOW.with(|w| w.borrow_mut().as_mut().unwrap().prepare_show());
    // ShowWindow can synchronously send WM_PAINT. Keep WINDOW available to wndproc.
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let result = WINDOW.with(|w| w.borrow_mut().as_mut().unwrap().finish_show(entering));
    if result.is_err() {
        hide();
    }
    result?;
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(hwnd);
    Ok(())
}
pub fn visible() -> bool {
    WINDOW.with(|w| w.borrow().as_ref().is_some_and(|w| w.visible))
}
pub unsafe fn open(owner: HWND, theme: Theme, bindings: &Bindings) -> Result<()> {
    let existing = WINDOW.with(|w| {
        let mut window = w.borrow_mut();
        window.as_mut().map(|window| {
            window.bindings = bindings.clone();
            window.theme = theme;
            window.renderer.theme = theme;
            window.refresh_keys();
            window.resize();
            window.hwnd
        })
    });
    if let Some(hwnd) = existing {
        return show_window(hwnd);
    }
    let instance = GetModuleHandleW(None)?;
    let _ = RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: CLASS,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hIcon: LoadIconW(instance, PCWSTR(std::ptr::without_provenance(1)))?,
        ..Default::default()
    });
    let mut pointer = POINT::default();
    let _ = GetCursorPos(&mut pointer);
    let monitor = MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return Err(Error::from_win32());
    }
    let (mut dpi, mut y) = (96, 96);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
    let scale = dpi as f32 / 96.;
    let width = (WIDTH * scale).round() as i32;
    let height = (HEIGHT * scale).round() as i32;
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        CLASS,
        w!("极限截图"),
        WS_POPUP | WS_SYSMENU,
        info.rcWork.left + (info.rcWork.right - info.rcWork.left - width) / 2,
        info.rcWork.top + (info.rcWork.bottom - info.rcWork.top - height) / 2,
        width,
        height,
        None,
        None,
        instance,
        None,
    )?;
    let setup = (|| -> Result<Schema> {
        disable_ime(hwnd)?;
        let renderer = new_renderer(hwnd, scale, theme)?;
        let key_rects = renderer.schema_keys(bindings)?;
        Ok(Schema {
            hwnd,
            owner,
            bindings: bindings.clone(),
            key_rects,
            theme,
            focus: None,
            listening: None,
            hover: None,
            opacity: Tween::new([0.], Instant::now()),
            colors: control_states(bindings, None, None, None)
                .map(|state| Tween::new(state, Instant::now())),
            visible: false,
            closing: false,
            animations: animations_enabled(),
            timer_running: false,
            last_alpha: None,
            renderer,
            scale,
            window_size: (0, 0),
            pending: None,
            blocked: Vec::new(),
        })
    })();
    let window = match setup {
        Ok(w) => w,
        Err(error) => {
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
    };
    WINDOW.with(|w| *w.borrow_mut() = Some(window));
    WINDOW.with(|w| {
        w.borrow_mut().as_mut().unwrap().resize();
    });
    show_window(hwnd)
}
pub fn recording() -> bool {
    WINDOW.with(|w| w.borrow().as_ref().is_some_and(|w| w.listening.is_some()))
}
pub unsafe fn hide() {
    WINDOW.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut() {
            w.hide();
        }
    });
}
pub unsafe fn update(theme: Theme, bindings: &Bindings) {
    WINDOW.with(|w| {
        if let Some(w) = w.borrow_mut().as_mut() {
            w.theme = theme;
            w.renderer.theme = theme;
            w.bindings = bindings.clone();
            w.refresh_keys();
            w.resize();
            w.sync_colors();
            w.repaint();
        }
    });
}
pub fn take_request() -> Option<Bindings> {
    WINDOW.with(|w| w.borrow_mut().as_mut().and_then(|w| w.pending.take()))
}
pub unsafe fn close() {
    WINDOW.with(|w| {
        if let Some(mut w) = w.borrow_mut().take() {
            w.hide();
            let _ = DestroyWindow(w.hwnd);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animated_dismissal_blocks_input_and_capture_hide_cancels_motion_offscreen() -> Result<()> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Schema motion test"),
                WS_POPUP,
                0,
                0,
                WIDTH as i32,
                HEIGHT as i32,
                None,
                None,
                None,
                None,
            )?;
            let result = (|| -> Result<()> {
                let bindings = Bindings::default();
                let renderer = new_renderer(hwnd, 1., Theme::Light)?;
                let now = Instant::now();
                let mut window = Schema {
                    hwnd,
                    owner: hwnd,
                    key_rects: renderer.schema_keys(&bindings)?,
                    renderer,
                    colors: control_states(&bindings, Some(1), Some(1), Some(1))
                        .map(|value| Tween::new(value, now)),
                    bindings,
                    theme: Theme::Light,
                    focus: Some(1),
                    listening: Some(1),
                    hover: Some(1),
                    opacity: Tween::new([1.], now),
                    visible: true,
                    closing: false,
                    animations: true,
                    timer_running: false,
                    last_alpha: None,
                    scale: 1.,
                    window_size: (0, 0),
                    pending: None,
                    blocked: vec![b'W' as u16],
                };
                // Logical visibility exercises lifecycle without ever showing the test HWND.
                assert!(!IsWindowVisible(hwnd).as_bool());
                window.renderer.paint_schema(&window)?;
                window.dismiss();
                assert!(window.closing && window.timer_running);
                assert!(
                    window.listening.is_none()
                        && window.focus.is_none()
                        && window.blocked.is_empty()
                );
                window.message(WM_KEYDOWN, WPARAM(0x09), LPARAM(0));
                window.message(WM_LBUTTONDOWN, WPARAM(0), LPARAM((160 << 16) | 40));
                assert!(window.focus.is_none() && window.listening.is_none());
                assert_eq!(
                    window.message(WM_MOUSEACTIVATE, WPARAM(0), LPARAM(0)),
                    Some(LRESULT(MA_NOACTIVATEANDEAT as isize))
                );
                assert_eq!(
                    window.message(WM_NCHITTEST, WPARAM(0), LPARAM(0)),
                    Some(LRESULT(HTTRANSPARENT as isize))
                );
                window.hide();
                assert!(!window.visible && !window.closing && !window.timer_running);
                assert_eq!(window.opacity.sample(Instant::now()), [0.]);
                assert!(!window.opacity.active(Instant::now()));
                assert!(window
                    .colors
                    .iter()
                    .all(|color| !color.active(Instant::now())));
                window.message(WM_TIMER, WPARAM(MOTION_TIMER), LPARAM(0));
                assert!(
                    !IsWindowVisible(hwnd).as_bool(),
                    "queued timer cannot revive capture-hidden schema"
                );
                let entering = window.prepare_show();
                assert!(entering);
                window.animations = true;
                assert_eq!(
                    window
                        .opacity
                        .sample(Instant::now() + Duration::from_secs(1)),
                    [0.],
                    "preparing/rendering cannot advance entrance opacity"
                );
                window.finish_show(entering)?;
                assert!(window.opacity.active(Instant::now()));
                let started = window.opacity.sample(Instant::now());
                let entering = window.prepare_show();
                assert!(
                    !entering,
                    "already visible window must not restart entrance"
                );
                assert!(window.opacity.sample(Instant::now())[0] >= started[0]);
                window.hide();
                for point in [
                    Point::new(10., 20.),
                    Point::new(150., 95.),
                    Point::new(10., 180.),
                    Point::new(330., 285.),
                ] {
                    assert_eq!(window.drag_hit(point), HTCAPTION);
                }
                for bounds in window
                    .key_rects
                    .iter()
                    .copied()
                    .chain([reset_rect(), close_rect()])
                {
                    assert_eq!(
                        window.drag_hit(Point::new(
                            (bounds.left + bounds.right) / 2.,
                            (bounds.top + bounds.bottom) / 2.
                        )),
                        HTCLIENT
                    );
                }
                window.listening = Some(1);
                window.focus = Some(1);
                window.message(WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                assert!(window.listening.is_none() && window.focus.is_none());
                window.visible = true;
                window.closing = true;
                window.opacity = Tween::new([0.], now);
                window.message(WM_TIMER, WPARAM(MOTION_TIMER), LPARAM(0));
                assert!(
                    !window.visible && !window.timer_running,
                    "completed dismissal stops its timer"
                );
                window.visible = true;
                window.opacity = Tween::new([1.], now);
                window.animations = false;
                window.dismiss();
                assert!(
                    !window.visible && !window.closing,
                    "reduced motion dismisses synchronously"
                );
                window.hide();
                Ok(())
            })();
            let _ = DestroyWindow(hwnd);
            result
        }
    }

    #[test]
    fn dismissal_clears_recording_and_focus_and_reset_requests_only_defaults() -> Result<()> {
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("JShot schema state test"),
                WS_POPUP,
                0,
                0,
                WIDTH as i32,
                HEIGHT as i32,
                None,
                None,
                None,
                None,
            )?;
            let result = (|| -> Result<()> {
                let mut bindings = Bindings::default();
                bindings.set(Action::Pen, b'Q' as u16).unwrap();
                let renderer = new_renderer(hwnd, 1., Theme::Light)?;
                let key_rects = renderer.schema_keys(&bindings)?;
                let mut window = Schema {
                    hwnd,
                    owner: hwnd,
                    renderer,
                    key_rects,
                    bindings: bindings.clone(),
                    theme: Theme::Light,
                    focus: Some(1),
                    listening: Some(1),
                    hover: Some(1),
                    opacity: Tween::new([0.], Instant::now()),
                    colors: control_states(&bindings, Some(1), Some(1), Some(1))
                        .map(|state| Tween::new(state, Instant::now())),
                    visible: false,
                    closing: false,
                    animations: false,
                    timer_running: false,
                    last_alpha: None,
                    scale: 1.,
                    window_size: (0, 0),
                    pending: None,
                    blocked: vec![b'W' as u16],
                };
                window.key(b'W' as u16, false);
                window.key(b'E' as u16, true);
                assert_eq!(window.listening, Some(1));
                assert!(window.pending.is_none());
                let original_size = window.window_size;
                window.key(0x20, false);
                assert_eq!(window.listening, Some(1));
                assert_eq!(window.bindings, bindings);
                assert!(window.pending.is_none());
                assert_eq!(window.window_size, original_size);
                assert!(IsWindow(hwnd).as_bool());
                window.key(0x1b, false);
                assert_eq!(
                    window.listening,
                    Some(1),
                    "duplicate Escape keeps recording"
                );
                assert_eq!(window.focus, Some(1));
                assert_eq!(window.hover, Some(1));
                assert!(window.pending.is_none());

                let mut expected = bindings.clone();
                expected.set(Action::Pen, b'F' as u16).unwrap();
                window.key(b'F' as u16, false);
                assert_eq!(window.listening, None);
                assert!(window.blocked.is_empty());
                assert_eq!(window.focus, Some(1), "recording a key must not hide");
                assert_eq!(window.hover, Some(1));
                assert_eq!(window.pending.take(), Some(expected));
                window.bindings = bindings.clone();
                window.focus = Some(0);
                window.hover = Some(0);
                window.blocked.push(b'W' as u16);
                window.listening = Some(0);
                window.message(WM_KILLFOCUS, WPARAM(0), LPARAM(0));
                assert_eq!(window.listening, None);
                assert_eq!(window.focus, None);
                assert_eq!(window.hover, None);
                assert!(window.blocked.is_empty());
                assert!(window.pending.is_none());
                window.focus = Some(CLOSE);
                window.hover = Some(CLOSE);
                window.key(0x0d, false);
                assert_eq!(window.focus, None);
                assert_eq!(window.hover, None);
                assert!(
                    IsWindow(hwnd).as_bool(),
                    "dismissal keeps the reusable window"
                );
                window.activate(RESET);
                assert_eq!(window.pending, Some(Bindings::default()));
                assert_eq!(
                    window.bindings, bindings,
                    "do not apply before registration and persistence succeed"
                );
                assert_eq!(window.theme, Theme::Light);
                window.pending.take();
                window.listening = Some(1);
                window.request(bindings.clone());
                assert!(window.pending.is_none());
                assert_eq!(window.listening, None);
                Ok(())
            })();
            let _ = DestroyWindow(hwnd);
            result
        }
    }

    #[test]
    fn columns_align_and_keys_have_nonoverlapping_hit_targets() {
        for index in 8..15 {
            assert_eq!(icon_rect(index).left, icon_rect(index - 7).left);
        }
        for index in 1..15 {
            let icon = icon_rect(index);
            let key = key_rect(index, 13.);
            assert_eq!(icon.left + icon.right, key.left + key.right);
            assert!(key.bottom < HEIGHT);
        }
        assert_eq!(key_rect(0, 63.).right, 320.);
        assert_eq!(HEIGHT - key_rect(8, 13.).bottom, 21.);
        assert!(reset_rect().right < close_rect().left);
    }
}
