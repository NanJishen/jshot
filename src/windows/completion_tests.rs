use super::*;

fn click(input: Input, age_ms: u64) -> Click {
    Click {
        point: Point::new(20., 20.),
        since: Instant::now() - Duration::from_millis(age_ms),
        input,
    }
}
fn app() -> App {
    App {
        hwnd: HWND::default(),
        previous: HWND::default(),
        doc: Document::default(),
        renderer: None,
        theme: Theme::Dark,
        save_to_local: SaveToLocal::default(),
        rounded: RoundedCorners::default(),
        saves: local_save::Saves::default(),
        bindings: Bindings::default(),
        input_hints: InputHints::new(&Bindings::default()),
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
        tray: NOTIFYICONDATAW::default(),
        tray_icon: TrayIcon::default(),
        taskbar_created: 0,
        schema_reopen: false,
        ime_on: false,
        high_surrogate: 0,
        editing_pin: None,
        longshot: None,
        recorder: None,
        ocr_engine: OcrEngine::default(),
        ocr_busy: false,
        ocr_slot: Default::default(),
        text_layer: None,
        translate_target: Default::default(),
        translate_busy: false,
        translate_slot: Default::default(),
        translate_epoch: 0,
        translate_after_ocr: false,
        windows: Vec::new(),
        hover_window: None,
    }
}

#[test]
fn failed_tray_refresh_preserves_the_existing_owned_icon() {
    unsafe {
        let mut app = app();
        app.tray_icon = TrayIcon::small().unwrap();
        app.tray.hIcon = app.tray_icon.0;
        let original = app.tray_icon.0;
        // No tray entry is registered by this fixture; NIM_MODIFY must fail without adding one.
        app.refresh_tray_icon(NIM_MODIFY);
        assert_eq!(app.tray.hIcon, original);
        assert_eq!(app.tray_icon.0, original);
        let mut info = ICONINFO::default();
        GetIconInfo(original, &mut info).unwrap();
        let _ = DeleteObject(info.hbmColor);
        let _ = DeleteObject(info.hbmMask);
        drop(app);
        assert!(GetIconInfo(original, &mut ICONINFO::default()).is_err());
    }
}

#[test]
fn configured_tool_keys_and_guidance_use_the_same_bindings() {
    let mut app = app();
    app.bindings.set(Action::Arrow, b'W' as u16).unwrap();
    app.input_hints = InputHints::new(&app.bindings);
    unsafe {
        app.key(b'W' as usize, false);
        assert_eq!(app.doc.tool, Tool::Arrow);
        app.key(0x31, false);
        assert_eq!(app.doc.tool, Tool::Pen);
        app.key(0x32, false);
        assert_eq!(
            app.doc.tool,
            Tool::Pen,
            "old binding must no longer select Arrow"
        );
    }
    assert!(app.input_hints.toolbar[1].contains("W"));
    assert!(app.input_hints.selection.is_empty());
    assert!(app.input_hints.workflow.contains("Esc 取消"));
    assert!(app.input_hints.workflow.ends_with("Shift 锁定"));
}

#[test]
fn local_save_does_not_start_for_unselected_or_canceled_captures() {
    let mut app = app();
    app.save_to_local = SaveToLocal(true);
    unsafe {
        app.copy();
        assert!(app.saves.is_empty());
        app.doc
            .select(Rect::between(Point::default(), Point::new(100., 100.)));
        app.close_overlay();
        assert!(app.saves.is_empty());
        assert!(app.doc.selection.is_none());
    }
}

#[test]
fn recognition_uses_app_time_distance_and_separate_input_sources() {
    let first = click(Input::Mouse, 100);
    assert!(first.matches(Point::new(22., 21.), Input::Mouse, 1.));
    assert!(!first.matches(first.point, Input::Space, 1.));
    assert!(!first.matches(Point::new(26., 20.), Input::Mouse, 1.));
    assert!(first.matches(Point::new(26., 20.), Input::Mouse, 2.));
    assert!(!click(Input::Mouse, 251).matches(first.point, Input::Mouse, 1.));
    assert!(click(Input::Space, 100).matches(first.point, Input::Space, 1.));
}

#[test]
fn completion_discards_only_the_visible_uncommitted_click_and_preserves_redo() {
    let mut app = app();
    app.doc
        .select(Rect::between(Point::default(), Point::new(100., 100.)));
    app.doc.begin(Point::new(10., 10.), 1.);
    app.doc.finish();
    app.doc.undo();
    app.doc.tool = Tool::Number;
    app.doc.drawing = true;
    app.doc.begin(Point::new(20., 20.), 1.);
    app.pending_click = Some(click(Input::Mouse, 0));
    assert!(app.doc.active.is_some());
    app.discard_click();
    assert!(app.doc.active.is_none());
    assert!(app.doc.annotations.is_empty());
    app.doc.redo();
    assert_eq!(app.doc.annotations.len(), 1);
    assert_eq!(app.doc.annotations[0].tool, Tool::Pen);
}

#[test]
fn ordinary_click_commits_once_and_keeps_numbering_sequential() {
    let mut app = app();
    app.doc
        .select(Rect::between(Point::default(), Point::new(100., 100.)));
    app.doc.tool = Tool::Number;
    app.doc.drawing = true;
    for _ in 0..2 {
        app.doc.begin(Point::new(20., 20.), 1.);
        app.pending_click = Some(click(Input::Space, 0));
        app.flush_click();
        app.flush_click();
    }
    assert_eq!(app.doc.annotations.len(), 2);
    assert_eq!(app.doc.annotations[1].number, 2);
}

#[test]
fn selection_and_outside_click_completion_preserve_document() {
    let mut app = app();
    let selection = Rect::between(Point::default(), Point::new(100., 100.));
    app.doc.select(selection);
    app.pending_click = Some(click(Input::Mouse, 0));
    app.discard_click();
    assert_eq!(app.doc.selection, Some(selection));
    assert!(app.doc.annotations.is_empty());
    assert!(app.doc.active.is_none());
}

#[test]
fn lock_toggle_ignores_repeat_commits_pending_ink_and_preserves_history() {
    let mut app = app();
    app.doc
        .select(Rect::between(Point::default(), Point::new(100., 100.)));
    app.doc.tool = Tool::Number;
    app.doc.drawing = true;
    app.doc.begin(Point::new(20., 20.), 1.);
    app.pending_click = Some(click(Input::Pen, 0));
    unsafe {
        app.key(0x10, false);
        assert!(app.locked);
        assert!(app.pending_click.is_none());
        assert_eq!(app.doc.annotations.len(), 1);
        app.key(0x10, true);
        assert!(app.locked);
        app.key(b'Z' as usize, false);
        assert!(app.doc.annotations.is_empty());
        app.key(b'Y' as usize, false);
        assert_eq!(app.doc.annotations.len(), 1);
        app.key(0x10, false);
        assert!(!app.locked);
        app.key(0x10, false);
        app.reset_lock();
        assert!(!app.locked);
        assert_eq!(app.lock_fade.sample(Instant::now()), [0.]);
    }
}

#[test]
fn locked_mouse_pen_and_space_taps_draw_without_completion_or_pending_clicks() {
    unsafe {
        for input in [Input::Mouse, Input::Pen, Input::Space] {
            let mut app = app();
            app.visible = true;
            app.doc
                .select(Rect::between(Point::default(), Point::new(100., 100.)));
            app.doc.tool = Tool::Number;
            app.doc.drawing = true;
            app.toggle_lock();
            for time in [0, 40] {
                let p = Point::new(20., 20.);
                app.down_sample(input, p, None, time);
                assert!(app.doc.active.is_some());
                app.up_sample(input, p, None, time + 10);
                assert!(app.visible);
                assert!(app.pending_click.is_none());
            }
            assert_eq!(app.doc.annotations.len(), 2);
            assert_eq!(app.doc.annotations[1].number, 2);
        }
    }
}

#[test]
fn locked_keyboard_copy_and_cancel_are_suppressed_including_rebound_keys() {
    unsafe {
        let mut app = app();
        app.visible = true;
        app.doc
            .select(Rect::between(Point::default(), Point::new(100., 100.)));
        app.toggle_lock();
        // Copy would require a renderer and touch the clipboard if these gates failed.
        for key in [0x0d, 0x11, 0x1b] {
            app.key(key, false);
            assert!(app.visible);
            assert!(app.locked);
        }
        app.bindings.set(Action::Copy, b'C' as u16).unwrap();
        for key in *b"C" {
            app.key(key as usize, false);
            assert!(app.visible);
            assert!(app.locked);
        }
        assert!(app.copy_failure_hint("test").contains("点击复制按钮重试"));
        app.key(0x10, false);
        assert!(app.copy_failure_hint("test").contains("按 Enter 重试"));
        app.key(0x1b, false);
        assert!(!app.visible);
    }
}

#[test]
fn toggling_during_a_stroke_keeps_it_active_and_prevents_tap_completion() {
    unsafe {
        let mut app = app();
        app.visible = true;
        app.doc
            .select(Rect::between(Point::default(), Point::new(100., 100.)));
        app.down_sample(Input::Space, Point::new(20., 20.), None, 0);
        let id = app.doc.active.as_ref().unwrap().id;
        app.key(0x10, false);
        assert!(app.space);
        assert!(app.gesture.is_some());
        assert_eq!(app.doc.active.as_ref().unwrap().id, id);
        app.moved_sample(Point::new(30., 30.), None, 20);
        app.up_sample(Input::Space, Point::new(40., 40.), None, 30);
        assert_eq!(app.doc.annotations.len(), 1);
        assert!(app.pending_click.is_none());
        assert!(app.visible);
    }
}

#[test]
fn locked_toolbar_cancel_still_closes_and_resets_lock() {
    unsafe {
        let mut app = app();
        app.visible = true;
        app.doc
            .select(Rect::between(Point::default(), Point::new(100., 100.)));
        app.toggle_lock();
        let bar = app.toolbar().unwrap();
        let p = Point::new(
            bar.left + (render::TOOLBAR_BUTTONS as f32 - 0.5) * render::TOOLBAR_CELL * app.scale,
            (bar.top + bar.bottom) / 2.,
        );
        app.down_sample(Input::Mouse, p, None, 0);
        assert!(!app.visible);
        assert!(!app.locked);
    }
}
