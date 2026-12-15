//! 画布控件：wgpu 离屏渲染，回读成 `GdkMemoryTexture` 在 `snapshot` 里画（docs/05 第 6 节的 P0–P1 方案）。
//!
//! 未在 Linux 上运行，以 CI 与虚拟机为准。

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use berth_render::gpu::{GpuContext, GpuError};
use berth_render::readback::ReadbackSink;
use berth_render::sink::{FrameSink, SharedSink};
use berth_shell::host::{CanvasHost, InputHandler, Preedit, ShortcutFallback};
use berth_shell::keys::{Mods, MouseButton, MouseInput, MouseKind, PressedKeys, WheelAcc};
use berth_shell::types::{AccessibleSnapshot, NativeView, RectPx};
use gtk::glib::object::ObjectType;
use gtk::glib::translate::IntoGlib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use nsh_platform_linux::gtk4 as gtk;

use crate::keymap::map_keyval;

#[derive(Default)]
struct CanvasShared {
    handler: Option<Box<dyn InputHandler>>,
    fallback: Option<ShortcutFallback>,
    /// 输入法组合中（有非空预编辑串）。
    composing: bool,
    /// 鼠标最近的位置（控件坐标）：滚轮事件自己不带位置。
    pointer: (f64, f64),
    /// 滚轮攒着的零头：(竖直, 水平)。
    wheel: (WheelAcc, WheelAcc),
    /// 按下交出去了的键（只有它们的松开才送）。
    pressed: PressedKeys,
    /// 按着的鼠标键（按下送出去了、松开还没送）：点击手势中途被取消时，由移动事件替它补上松开。
    held: Option<MouseButton>,
}

/// 回读耗时统计：每 60 帧打印一次（docs/06 第 9 节第 4 题）。
#[derive(Default)]
struct ReadbackStats {
    frames: u32,
    total: Duration,
    max: Duration,
}

struct State {
    shared: Rc<RefCell<CanvasShared>>,
    sink: Rc<RefCell<ReadbackSink>>,
    ticking: Cell<bool>,
    stats: RefCell<ReadbackStats>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CanvasWidget {
        pub(super) texture: RefCell<Option<gdk::MemoryTexture>>,
        pub(super) state: RefCell<Option<Rc<State>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CanvasWidget {
        const NAME: &'static str = "BerthCanvasWidget";
        type Type = super::CanvasWidget;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for CanvasWidget {}

    impl WidgetImpl for CanvasWidget {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            // nsh 忽略最小尺寸，最小值必须是 0。
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            super::redraw(&self.obj());
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            if let Some(texture) = self.texture.borrow().as_ref() {
                let rect =
                    graphene::Rect::new(0.0, 0.0, widget.width() as f32, widget.height() as f32);
                snapshot.append_texture(texture, &rect);
            }
        }

        fn realize(&self) {
            self.parent_realize();
            let widget = self.obj();
            if let Some(surface) = widget.native().and_then(|n| n.surface()) {
                let weak = widget.downgrade();
                surface.connect_scale_notify(move |_| {
                    if let Some(w) = weak.upgrade() {
                        super::redraw(&w);
                    }
                });
            }
        }
    }
}

glib::wrapper! {
    pub struct CanvasWidget(ObjectSubclass<imp::CanvasWidget>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn state_of(widget: &CanvasWidget) -> Option<Rc<State>> {
    widget.imp().state.borrow().clone()
}

/// 控件坐标 → 物理像素的倍数（分数缩放时取 surface 的）。
fn scale_of(widget: &CanvasWidget) -> f64 {
    widget
        .native()
        .and_then(|n| n.surface())
        .map_or(f64::from(widget.scale_factor()), |s| s.scale())
}

fn redraw(widget: &CanvasWidget) {
    let Some(st) = state_of(widget) else {
        return;
    };
    let scale = scale_of(widget);
    let size = (
        (f64::from(widget.width()) * scale).round().max(0.0) as u32,
        (f64::from(widget.height()) * scale).round().max(0.0) as u32,
    );
    let pending = {
        let mut sink = st.sink.borrow_mut();
        sink.set_target_size(size, scale);
        sink.fire_redraw();
        sink.pending()
    };
    if pending {
        ensure_tick(widget, &st);
    }
}

/// 有待交出的帧时每个显示帧取一次；没有就停（空闲 0 帧）。
fn ensure_tick(widget: &CanvasWidget, st: &Rc<State>) {
    if st.ticking.replace(true) {
        return;
    }
    let st = st.clone();
    widget.add_tick_callback(move |w, _clock| {
        let start = Instant::now();
        let frame = st.sink.borrow_mut().take_frame();
        if let Some(frame) = frame {
            let bytes = glib::Bytes::from_owned(frame.pixels);
            let texture = gdk::MemoryTexture::new(
                frame.width as i32,
                frame.height as i32,
                gdk::MemoryFormat::R8g8b8a8Premultiplied,
                &bytes,
                frame.stride as usize,
            );
            w.imp().texture.replace(Some(texture));
            w.queue_draw();
            record(&st, start.elapsed(), (frame.width, frame.height));
        }
        if st.sink.borrow().needs_redraw() {
            // 上一帧因两个回读缓冲都忙被丢掉了：缓冲空出来后补画。
            st.ticking.set(false);
            redraw(w);
            return glib::ControlFlow::Break;
        }
        if st.sink.borrow().pending() {
            glib::ControlFlow::Continue
        } else {
            st.ticking.set(false);
            glib::ControlFlow::Break
        }
    });
}

fn record(st: &State, took: Duration, size: (u32, u32)) {
    let mut stats = st.stats.borrow_mut();
    stats.frames += 1;
    stats.total += took;
    stats.max = stats.max.max(took);
    if stats.frames == 60 {
        println!(
            "berth: readback {}x{} avg={:.2}ms max={:.2}ms",
            size.0,
            size.1,
            stats.total.as_secs_f64() * 1000.0 / 60.0,
            stats.max.as_secs_f64() * 1000.0
        );
        *stats = ReadbackStats::default();
    }
}

fn mods(state: gdk::ModifierType) -> Mods {
    Mods {
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
        alt: state.contains(gdk::ModifierType::ALT_MASK),
        logo: state.intersects(gdk::ModifierType::SUPER_MASK | gdk::ModifierType::META_MASK),
    }
}

fn focus_changed(widget: &CanvasWidget, focused: bool) {
    let Some(st) = state_of(widget) else {
        return;
    };
    if !focused {
        st.shared.borrow_mut().pressed.clear();
    }
    let handler = st.shared.borrow_mut().handler.take();
    let Some(mut handler) = handler else {
        return;
    };
    let again = handler.focus(focused);
    st.shared.borrow_mut().handler.get_or_insert(handler);
    if again {
        redraw(widget);
    }
}

/// 键位用不带修饰键时的 keysym（GTK 报的是 Shift 之后的，Shift+] 会是 `braceright`）。
fn base_keyval(widget: &CanvasWidget, keyval: gdk::Key, keycode: u32, layout: u32) -> gdk::Key {
    widget
        .display()
        .translate_key(keycode, gdk::ModifierType::empty(), layout as i32)
        .map_or(keyval, |(base, ..)| base)
}

/// 取出输入处理器调用、放回；返回它的「要重画」。
fn with_handler(widget: &CanvasWidget, f: impl FnOnce(&mut dyn InputHandler) -> bool) {
    let Some(st) = state_of(widget) else {
        return;
    };
    let handler = st.shared.borrow_mut().handler.take();
    let Some(mut handler) = handler else {
        return;
    };
    let again = f(handler.as_mut());
    st.shared.borrow_mut().handler.get_or_insert(handler);
    if again {
        redraw(widget);
    }
}

fn preedit_changed(widget: &CanvasWidget, preedit: Option<Preedit>) {
    if let Some(st) = state_of(widget) {
        st.shared.borrow_mut().composing = preedit.is_some();
    }
    with_handler(widget, |h| h.preedit(preedit));
}

/// 输入法过滤之后剩下的按键（EventControllerKey 先把按键交给 `set_im_context` 的输入法，
/// 它消费了的不会到这里），所以这里照常编码；组合中外壳快捷键不触发。
fn key_pressed(
    widget: &CanvasWidget,
    keyval: gdk::Key,
    base: gdk::Key,
    state: gdk::ModifierType,
) -> glib::Propagation {
    let Some(st) = state_of(widget) else {
        return glib::Propagation::Proceed;
    };
    let text = keyval
        .to_unicode()
        .filter(|c| !c.is_control())
        .map(String::from);
    let Some(key) = map_keyval(base.into_glib(), mods(state), text) else {
        return glib::Propagation::Proceed;
    };
    let composing = st.shared.borrow().composing;
    if composing {
        return glib::Propagation::Proceed;
    }
    let fallback = st.shared.borrow_mut().fallback.take();
    if let Some(mut fallback) = fallback {
        let consumed = fallback(&key);
        st.shared.borrow_mut().fallback.get_or_insert(fallback);
        if consumed {
            return glib::Propagation::Stop;
        }
    }
    // 这次按下交出去了：它的松开也送。
    st.shared.borrow_mut().pressed.press(key.code);
    with_handler(widget, |h| h.key(&key));
    glib::Propagation::Stop
}

/// 松开：不触发快捷键；组合中的松开属于输入法，不送。
fn key_released(widget: &CanvasWidget, keyval: gdk::Key, base: gdk::Key, state: gdk::ModifierType) {
    let Some(st) = state_of(widget) else {
        return;
    };
    if st.shared.borrow().composing {
        return;
    }
    let text = keyval
        .to_unicode()
        .filter(|c| !c.is_control())
        .map(String::from);
    let Some(mut key) = map_keyval(base.into_glib(), mods(state), text) else {
        return;
    };
    if !st.shared.borrow_mut().pressed.release(key.code) {
        return;
    }
    key.release = true;
    with_handler(widget, |h| h.key(&key));
}

/// 鼠标事件交给输入处理器。`at` 是控件坐标；换成物理像素。
fn deliver_mouse(
    widget: &CanvasWidget,
    kind: MouseKind,
    button: Option<MouseButton>,
    at: (f64, f64),
    state: gdk::ModifierType,
) {
    let scale = scale_of(widget);
    let ev = MouseInput {
        kind,
        button,
        x: at.0 * scale,
        y: at.1 * scale,
        mods: mods(state),
        precise: false,
    };
    with_handler(widget, |h| h.mouse(&ev));
}

/// 按下、松开了 Ctrl：鼠标没动，也让它底下的链接亮起来、暗下去。`state` 是这个键生效之后的状态
///（事件自己带的是之前的）。
fn control_changed(widget: &CanvasWidget, keyval: gdk::Key, state: gdk::ModifierType) {
    if !matches!(keyval, gdk::Key::Control_L | gdk::Key::Control_R) {
        return;
    }
    let at = state_of(widget).and_then(|st| {
        let shared = st.shared.borrow();
        shared.held.is_none().then_some(shared.pointer)
    });
    if let Some(at) = at {
        deliver_mouse(widget, MouseKind::Move, None, at, state);
    }
}

/// GDK 的键号：1 左、2 中、3 右；其余不认。
fn button_of(n: u32) -> Option<MouseButton> {
    match n {
        1 => Some(MouseButton::Left),
        2 => Some(MouseButton::Middle),
        3 => Some(MouseButton::Right),
        _ => None,
    }
}

/// 移动时按着的键。
fn held_button(state: gdk::ModifierType) -> Option<MouseButton> {
    if state.contains(gdk::ModifierType::BUTTON1_MASK) {
        Some(MouseButton::Left)
    } else if state.contains(gdk::ModifierType::BUTTON2_MASK) {
        Some(MouseButton::Middle)
    } else if state.contains(gdk::ModifierType::BUTTON3_MASK) {
        Some(MouseButton::Right)
    } else {
        None
    }
}

/// 滚轮：位移的单位是「格」（鼠标滚轮）或像素（触控板，攒够 `PIXELS_PER_STEP` 算一格）。
/// 正的 dy = 向下，正的 dx = 向右。
fn scrolled(widget: &CanvasWidget, dx: f64, dy: f64, pixels: bool, state: gdk::ModifierType) {
    const PIXELS_PER_STEP: f64 = 16.0;
    let Some(st) = state_of(widget) else {
        return;
    };
    let unit = if pixels { PIXELS_PER_STEP } else { 1.0 };
    let (at, vertical, horizontal) = {
        let mut shared = st.shared.borrow_mut();
        let vertical = shared.wheel.0.steps(dy, unit);
        let horizontal = shared.wheel.1.steps(dx, unit);
        (shared.pointer, vertical, horizontal)
    };
    for (n, positive, negative) in [
        (vertical, MouseButton::WheelDown, MouseButton::WheelUp),
        (horizontal, MouseButton::WheelRight, MouseButton::WheelLeft),
    ] {
        let button = if n > 0 { positive } else { negative };
        for _ in 0..n.abs() {
            let scale = scale_of(widget);
            let ev = MouseInput {
                kind: MouseKind::Press,
                button: Some(button),
                x: at.0 * scale,
                y: at.1 * scale,
                mods: mods(state),
                precise: pixels,
            };
            with_handler(widget, |h| h.mouse(&ev));
        }
    }
}

pub struct LinuxCanvas {
    widget: CanvasWidget,
    im: gtk::IMMulticontext,
    shared: Rc<RefCell<CanvasShared>>,
    sink: SharedSink<ReadbackSink>,
    size: ((u32, u32), f64),
}

/// 创建一个画布。必须在主线程调用。
pub fn new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError> {
    let widget: CanvasWidget = glib::Object::new();
    widget.set_focusable(true);
    widget.set_can_focus(true);
    let shared = Rc::new(RefCell::new(CanvasShared::default()));
    let sink = Rc::new(RefCell::new(ReadbackSink::new(gpu)));
    widget.imp().state.replace(Some(Rc::new(State {
        shared: shared.clone(),
        sink: sink.clone(),
        ticking: Cell::new(false),
        stats: RefCell::new(ReadbackStats::default()),
    })));

    let click = gtk::GestureClick::new();
    // 0 = 所有的键（默认只有左键）。
    click.set_button(0);
    let weak = widget.downgrade();
    click.connect_pressed(move |gesture, _n, x, y| {
        let Some(w) = weak.upgrade() else { return };
        w.grab_focus();
        if let Some(button) = button_of(gesture.current_button()) {
            if let Some(st) = state_of(&w) {
                let mut shared = st.shared.borrow_mut();
                shared.held = Some(button);
                shared.pointer = (x, y);
            }
            let state = gesture.current_event_state();
            deliver_mouse(&w, MouseKind::Press, Some(button), (x, y), state);
        }
    });
    let weak = widget.downgrade();
    click.connect_released(move |gesture, _n, x, y| {
        let Some(w) = weak.upgrade() else { return };
        let Some(button) = button_of(gesture.current_button()) else {
            return;
        };
        // 已经由移动事件补过松开的（手势中途被取消过），不再送一次。
        let known = state_of(&w).is_some_and(|st| {
            let mut shared = st.shared.borrow_mut();
            let known = shared.held == Some(button);
            if known {
                shared.held = None;
            }
            known
        });
        if known {
            let state = gesture.current_event_state();
            deliver_mouse(&w, MouseKind::Release, Some(button), (x, y), state);
        }
    });
    widget.add_controller(click);

    let motion = gtk::EventControllerMotion::new();
    let weak = widget.downgrade();
    let shared_motion = shared.clone();
    motion.connect_motion(move |ctrl, x, y| {
        let state = ctrl.current_event_state();
        let now = held_button(state);
        // 我们以为还按着、其实已经没有键按着了：点击手势没给松开（拖得太远、被别的手势抢走），补上。
        let lost = {
            let mut shared = shared_motion.borrow_mut();
            shared.pointer = (x, y);
            if now.is_none() {
                shared.held.take()
            } else {
                None
            }
        };
        if let Some(w) = weak.upgrade() {
            if let Some(button) = lost {
                deliver_mouse(&w, MouseKind::Release, Some(button), (x, y), state);
            }
            deliver_mouse(&w, MouseKind::Move, now, (x, y), state);
        }
    });
    // 鼠标进来时就记下位置：滚轮事件自己不带位置，可能比第一次移动先到。
    let shared_enter = shared.clone();
    motion.connect_enter(move |_, x, y| {
        shared_enter.borrow_mut().pointer = (x, y);
    });
    widget.add_controller(motion);

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    let weak = widget.downgrade();
    scroll.connect_scroll(move |ctrl, dx, dy| match weak.upgrade() {
        Some(w) => {
            let pixels = ctrl.unit() == gdk::ScrollUnit::Surface;
            scrolled(&w, dx, dy, pixels, ctrl.current_event_state());
            glib::Propagation::Stop
        }
        None => glib::Propagation::Proceed,
    });
    widget.add_controller(scroll);

    let im = gtk::IMMulticontext::new();
    im.set_client_widget(Some(&widget));
    let weak = widget.downgrade();
    im.connect_preedit_changed(move |im| {
        if let Some(w) = weak.upgrade() {
            let (text, _attrs, cursor) = im.preedit_string();
            let preedit = (!text.is_empty()).then(|| Preedit {
                text: text.to_string(),
                cursor: cursor.max(0) as usize,
            });
            preedit_changed(&w, preedit);
        }
    });
    let weak = widget.downgrade();
    im.connect_preedit_end(move |_| {
        if let Some(w) = weak.upgrade() {
            preedit_changed(&w, None);
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_im_context(Some(&im));
    let weak = widget.downgrade();
    let keys_weak = keys.downgrade();
    im.connect_commit(move |_, text| {
        if let Some(w) = weak.upgrade() {
            // 输入法吃掉的按下不会走到 `key_pressed`（普通的字母键也是这样变成文字的），只能在这里记：
            // 这次提交是正在处理的那个按键直接打出来的字（没经过组合）时，它的按下算交出去了，
            // 松开也要送——开了 Kitty「上报事件类型」的程序等着它。组合提交用的那个键不记。
            if let Some(st) = state_of(&w) {
                // 借用各自在一条语句里结束：不跨着别的调用拿着 RefCell。
                let composing = st.shared.borrow().composing;
                let pressed = keys_weak
                    .upgrade()
                    .and_then(|k| k.current_event())
                    .filter(|e| !composing && e.event_type() == gdk::EventType::KeyPress)
                    .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
                    .and_then(|key| {
                        let base = base_keyval(&w, key.keyval(), key.keycode(), key.layout());
                        map_keyval(base.into_glib(), Mods::default(), None)
                    });
                if let Some(input) = pressed {
                    st.shared.borrow_mut().pressed.press(input.code);
                }
            }
            with_handler(&w, |h| h.text(text));
        }
    });

    let focus = gtk::EventControllerFocus::new();
    let weak = widget.downgrade();
    let im_in = im.clone();
    focus.connect_enter(move |_| {
        im_in.focus_in();
        if let Some(w) = weak.upgrade() {
            focus_changed(&w, true);
        }
    });
    let weak = widget.downgrade();
    let im_out = im.clone();
    focus.connect_leave(move |_| {
        im_out.focus_out();
        if let Some(w) = weak.upgrade() {
            focus_changed(&w, false);
        }
    });
    widget.add_controller(focus);

    let weak = widget.downgrade();
    keys.connect_key_pressed(move |ctrl, keyval, keycode, state| match weak.upgrade() {
        Some(w) => {
            control_changed(&w, keyval, state | gdk::ModifierType::CONTROL_MASK);
            let layout = ctrl
                .current_event()
                .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
                .map_or(0, |e| e.layout());
            let base = base_keyval(&w, keyval, keycode, layout);
            key_pressed(&w, keyval, base, state)
        }
        None => glib::Propagation::Proceed,
    });
    let weak = widget.downgrade();
    keys.connect_key_released(move |ctrl, keyval, keycode, state| {
        if let Some(w) = weak.upgrade() {
            let layout = ctrl
                .current_event()
                .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
                .map_or(0, |e| e.layout());
            let base = base_keyval(&w, keyval, keycode, layout);
            key_released(&w, keyval, base, state);
            control_changed(&w, keyval, state - gdk::ModifierType::CONTROL_MASK);
        }
    });
    widget.add_controller(keys);

    Ok(Box::new(LinuxCanvas {
        widget,
        im,
        shared,
        sink: SharedSink(sink),
        size: ((0, 0), 1.0),
    }))
}

impl Drop for LinuxCanvas {
    fn drop(&mut self) {
        self.widget.imp().state.replace(None);
        if self.widget.parent().is_some() {
            self.widget.unparent();
        }
    }
}

fn launch(uri: &str) {
    let context = None::<&gtk::gio::AppLaunchContext>;
    if let Err(e) = gtk::gio::AppInfo::launch_default_for_uri(uri, context) {
        eprintln!("berth: cannot open the link: {e}");
    }
}

fn read_text(clipboard: &gdk::Clipboard, done: Box<dyn FnOnce(String)>) {
    clipboard.read_text_async(None::<&gtk::gio::Cancellable>, move |text| {
        if let Ok(Some(text)) = text {
            done(text.to_string());
        }
    });
}

impl CanvasHost for LinuxCanvas {
    fn set_size(&mut self, size_px: (u32, u32), scale: f64) {
        self.size = (size_px, scale);
    }

    fn frame_sink(&mut self) -> &mut dyn FrameSink {
        &mut self.sink
    }

    fn set_input_handler(&mut self, h: Box<dyn InputHandler>) {
        self.shared.borrow_mut().handler = Some(h);
    }

    fn set_ime_cursor_rect(&mut self, rect: RectPx) {
        // 设备像素 → 控件的逻辑坐标。
        let scale = self.widget.scale_factor().max(1);
        self.im.set_cursor_location(&gdk::Rectangle::new(
            rect.x / scale,
            rect.y / scale,
            rect.w as i32 / scale,
            rect.h as i32 / scale,
        ));
    }

    fn set_accessible_text(&mut self, _text: AccessibleSnapshot) {}

    fn request_focus(&mut self) {
        self.widget.grab_focus();
    }

    fn read_clipboard(&self, done: Box<dyn FnOnce(String)>) {
        read_text(&self.widget.clipboard(), done);
    }

    fn write_clipboard(&self, text: &str) {
        self.widget.clipboard().set_text(text);
    }

    fn read_primary(&self, done: Box<dyn FnOnce(String)>) {
        read_text(&self.widget.primary_clipboard(), done);
    }

    fn write_primary(&self, text: &str) {
        self.widget.primary_clipboard().set_text(text);
    }

    fn set_link_pointer(&mut self, on: bool) {
        self.widget
            .set_cursor_from_name(if on { Some("pointer") } else { None });
    }

    fn open_url(&self, uri: &str) {
        launch(uri);
    }

    /// 打开它所在的目录（不同的文件管理器选中文件的办法不一样）。
    fn reveal(&self, path: &str) {
        // 父路径得真的是目录：`x.jar/y` 的「父目录」是个文件，交出去就成了打开它。
        let dir = std::path::Path::new(path).parent();
        if let Some(dir) = dir.filter(|d| d.is_dir()) {
            launch(&gtk::gio::File::for_path(dir).uri());
        }
    }

    fn raw_shortcut_fallback(&mut self, cb: ShortcutFallback) {
        self.shared.borrow_mut().fallback = Some(cb);
    }

    fn has_focus(&self) -> bool {
        self.widget.has_focus()
    }

    fn native_view(&self) -> NativeView {
        let ptr = self.widget.as_ptr() as *mut c_void;
        NativeView::Gtk(NonNull::new(ptr).expect("live widget"))
    }
}
