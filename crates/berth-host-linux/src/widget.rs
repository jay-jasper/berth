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
use berth_shell::keys::Mods;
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

fn redraw(widget: &CanvasWidget) {
    let Some(st) = state_of(widget) else {
        return;
    };
    let scale = widget
        .native()
        .and_then(|n| n.surface())
        .map_or(f64::from(widget.scale_factor()), |s| s.scale());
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
    with_handler(widget, |h| h.key(&key));
    glib::Propagation::Stop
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
    click.connect_pressed(|gesture, _n, _x, _y| {
        if let Some(w) = gesture.widget() {
            w.grab_focus();
        }
    });
    widget.add_controller(click);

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
    let weak = widget.downgrade();
    im.connect_commit(move |_, text| {
        if let Some(w) = weak.upgrade() {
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

    let keys = gtk::EventControllerKey::new();
    keys.set_im_context(Some(&im));
    let weak = widget.downgrade();
    keys.connect_key_pressed(move |ctrl, keyval, keycode, state| match weak.upgrade() {
        Some(w) => {
            let layout = ctrl
                .current_event()
                .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
                .map_or(0, |e| e.layout());
            let base = base_keyval(&w, keyval, keycode, layout);
            key_pressed(&w, keyval, base, state)
        }
        None => glib::Propagation::Proceed,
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
