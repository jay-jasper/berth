//! 画布视图：`makeBackingLayer` 返回 `CAMetalLayer`，wgpu 经 `CoreAnimationLayer` 在上面建 surface。
//!
//! 所有权：`MacCanvas`（实现 `CanvasHost`）持有视图、`CanvasShared` 与 `SharedSink`；视图的 ivars 持有同一份
//! `CanvasShared` 与 sink。事件回调里先把处理器从 `CanvasShared` 里取出、调用、再放回，避免处理器里的代码
//! （例如外壳快捷键移动焦点）重入同一个 `RefCell`。

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use berth_render::gpu::{GpuContext, GpuError};
use berth_render::sink::{FrameSink, SharedSink};
use berth_render::surface::SurfaceSink;
use berth_shell::host::{CanvasHost, InputHandler, ShortcutFallback};
use berth_shell::types::{AccessibleSnapshot, NativeView, RectPx};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, class, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSEvent, NSEventModifierFlags, NSView, NSWindowDidChangeOcclusionStateNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSRect, NSSize};
use objc2_quartz_core::{CALayer, CAMetalLayer};

use crate::keymap::map_key;

/// 窗口还不可见时取帧会被跳过（`Occluded`）；补画的间隔与上限（之后靠遮挡状态通知）。
const RETRY_DELAY_S: f64 = 0.1;
const MAX_RETRIES: u32 = 20;

#[derive(Default)]
struct CanvasShared {
    handler: Option<Box<dyn InputHandler>>,
    fallback: Option<ShortcutFallback>,
}

pub struct Ivars {
    shared: Rc<RefCell<CanvasShared>>,
    sink: RefCell<Option<Rc<RefCell<SurfaceSink>>>>,
    retry_pending: Cell<bool>,
    retries: Cell<u32>,
    observing: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BerthCanvasView"]
    #[ivars = Ivars]
    pub struct CanvasView;

    impl CanvasView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method_id(makeBackingLayer))]
        fn make_backing_layer(&self) -> Retained<CALayer> {
            Retained::into_super(CAMetalLayer::new())
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.redraw();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn did_change_backing(&self) {
            self.redraw();
        }

        #[unsafe(method(viewDidMoveToWindow))]
        fn did_move_to_window(&self) {
            self.observe_occlusion();
            self.ivars().retries.set(0);
            self.redraw();
        }

        #[unsafe(method(berthRetryRedraw))]
        fn retry_redraw(&self) {
            self.ivars().retry_pending.set(false);
            self.redraw();
        }

        #[unsafe(method(berthOcclusionChanged:))]
        fn occlusion_changed(&self, _note: &NSNotification) {
            self.ivars().retries.set(0);
            self.redraw();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if let Some(window) = self.window() {
                window.makeFirstResponder(Some(self));
            }
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if ok {
                self.focus_changed(true);
            }
            ok
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if ok {
                self.focus_changed(false);
            }
            ok
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            // 外壳快捷键可能卸下这个画布（释放 MacCanvas）；处理期间自己保活。
            let _keep = self.retain();
            self.handle_key(event);
        }
    }
);

impl CanvasView {
    fn new(mtm: MainThreadMarker, shared: Rc<RefCell<CanvasShared>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            shared,
            sink: RefCell::new(None),
            retry_pending: Cell::new(false),
            retries: Cell::new(0),
            observing: Cell::new(false),
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        view.setWantsLayer(true);
        view
    }

    /// 按当前尺寸与缩放要一帧；没画成（窗口还不可见）就稍后补画。
    fn redraw(&self) {
        let (Some(window), Some(layer)) = (self.window(), self.layer()) else {
            return;
        };
        let Some(sink) = self.ivars().sink.borrow().clone() else {
            return;
        };
        let scale = window.backingScaleFactor();
        layer.setContentsScale(scale);
        let size = self.bounds().size;
        let px = (
            (size.width * scale).round().max(0.0) as u32,
            (size.height * scale).round().max(0.0) as u32,
        );
        let drew = {
            let mut sink = sink.borrow_mut();
            sink.set_target_size(px, scale);
            let before = sink.presented();
            sink.fire_redraw();
            sink.presented() > before
        };
        if drew {
            self.ivars().retries.set(0);
        } else if px.0 > 0 && px.1 > 0 {
            self.schedule_retry();
        }
    }

    fn schedule_retry(&self) {
        let ivars = self.ivars();
        if ivars.retry_pending.get() || ivars.retries.get() >= MAX_RETRIES {
            return;
        }
        ivars.retry_pending.set(true);
        ivars.retries.set(ivars.retries.get() + 1);
        let selector: Sel = sel!(berthRetryRedraw);
        let _: () = unsafe {
            msg_send![
                self,
                performSelector: selector,
                withObject: std::ptr::null::<AnyObject>(),
                afterDelay: RETRY_DELAY_S
            ]
        };
    }

    /// 订阅所在窗口的遮挡状态变化：窗口重新可见时立即补画。
    fn observe_occlusion(&self) {
        let center = NSNotificationCenter::defaultCenter();
        if self.ivars().observing.replace(false) {
            // SAFETY: self 是有效的观察者对象。
            unsafe { center.removeObserver(self) };
        }
        let Some(window) = self.window() else {
            return;
        };
        // SAFETY: 选择子 `berthOcclusionChanged:` 由本类定义，参数是 NSNotification；
        // 观察者在 `stop_observing` / 换窗口时移除。
        unsafe {
            center.addObserver_selector_name_object(
                self,
                sel!(berthOcclusionChanged:),
                Some(NSWindowDidChangeOcclusionStateNotification),
                Some(&window),
            );
        }
        self.ivars().observing.set(true);
    }

    fn stop_observing(&self) {
        if self.ivars().observing.replace(false) {
            // SAFETY: self 是有效的观察者对象。
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(self) };
        }
        let _: () =
            unsafe { msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: self] };
    }

    fn focus_changed(&self, focused: bool) {
        let handler = self.ivars().shared.borrow_mut().handler.take();
        let Some(mut handler) = handler else {
            return;
        };
        let redraw = handler.focus(focused);
        self.ivars()
            .shared
            .borrow_mut()
            .handler
            .get_or_insert(handler);
        if redraw {
            self.redraw();
        }
    }

    fn handle_key(&self, event: &NSEvent) {
        // 键位用不带任何修饰键的字符（`charactersIgnoringModifiers` 仍受 Shift 影响，Cmd+Shift+] 会变成 `}`）。
        let ignoring = event
            .charactersByApplyingModifiers(NSEventModifierFlags::empty())
            .or_else(|| event.charactersIgnoringModifiers())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let chars = event
            .characters()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let Some(mut key) = map_key(
            event.keyCode(),
            &ignoring,
            &chars,
            event.modifierFlags().0 as u64,
        ) else {
            return;
        };
        key.repeat = event.isARepeat();
        let fallback = self.ivars().shared.borrow_mut().fallback.take();
        if let Some(mut fallback) = fallback {
            let consumed = fallback(&key);
            self.ivars()
                .shared
                .borrow_mut()
                .fallback
                .get_or_insert(fallback);
            if consumed {
                return;
            }
        }
        let handler = self.ivars().shared.borrow_mut().handler.take();
        let Some(mut handler) = handler else {
            return;
        };
        let redraw = handler.key(&key);
        self.ivars()
            .shared
            .borrow_mut()
            .handler
            .get_or_insert(handler);
        if redraw {
            self.redraw();
        }
    }
}

pub struct MacCanvas {
    view: Retained<CanvasView>,
    shared: Rc<RefCell<CanvasShared>>,
    sink: SharedSink<SurfaceSink>,
    size: ((u32, u32), f64),
}

/// 创建一个画布。必须在主线程调用。
pub fn new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError> {
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| GpuError::Surface("canvas must be created on the main thread".into()))?;
    let shared = Rc::new(RefCell::new(CanvasShared::default()));
    let view = CanvasView::new(mtm, shared.clone());
    let layer = view
        .layer()
        .ok_or_else(|| GpuError::Surface("view has no layer".into()))?;
    let ptr = Retained::as_ptr(&layer) as *mut c_void;
    // SAFETY: wgpu-hal 的 Metal 后端在建 surface 时 retain 这个 CAMetalLayer（`from_layer`），
    // 所以无论视图与 sink 谁先释放，图层都活到 surface 释放之后。
    let sink =
        unsafe { SurfaceSink::new(gpu, wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(ptr))? };
    let sink = Rc::new(RefCell::new(sink));
    *view.ivars().sink.borrow_mut() = Some(sink.clone());
    Ok(Box::new(MacCanvas {
        view,
        shared,
        sink: SharedSink(sink),
        size: ((0, 0), 1.0),
    }))
}

impl Drop for MacCanvas {
    fn drop(&mut self) {
        self.view.stop_observing();
        self.view.ivars().sink.borrow_mut().take();
        self.view.removeFromSuperview();
    }
}

impl CanvasHost for MacCanvas {
    fn set_size(&mut self, size_px: (u32, u32), scale: f64) {
        self.size = (size_px, scale);
    }

    fn frame_sink(&mut self) -> &mut dyn FrameSink {
        &mut self.sink
    }

    fn set_input_handler(&mut self, h: Box<dyn InputHandler>) {
        self.shared.borrow_mut().handler = Some(h);
    }

    fn set_ime_cursor_rect(&mut self, _rect: RectPx) {}

    fn set_accessible_text(&mut self, _text: AccessibleSnapshot) {}

    fn request_focus(&mut self) {
        if let Some(window) = self.view.window() {
            window.makeFirstResponder(Some(&self.view));
        }
    }

    fn raw_shortcut_fallback(&mut self, cb: ShortcutFallback) {
        self.shared.borrow_mut().fallback = Some(cb);
    }

    fn has_focus(&self) -> bool {
        self.view.window().is_some_and(|w| {
            w.firstResponder().is_some_and(|r| {
                std::ptr::eq(
                    Retained::as_ptr(&r).cast(),
                    Retained::as_ptr(&self.view).cast::<()>(),
                )
            })
        })
    }

    fn native_view(&self) -> NativeView {
        NativeView::AppKit(NonNull::from(&*self.view).cast())
    }
}
