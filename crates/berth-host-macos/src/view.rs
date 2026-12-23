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
use berth_shell::host::{CanvasHost, InputHandler, Preedit, ShortcutFallback};
use berth_shell::keys::{
    ImeRoute, KeyInput, MouseButton, MouseInput, MouseKind, PressedKeys, WheelAcc, ime_route,
};
use berth_shell::types::{AccessibleSnapshot, NativeView, RectPx};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, class, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAccessibilityAnnouncementKey, NSAccessibilityAnnouncementRequestedNotification,
    NSAccessibilityPostNotification, NSAccessibilityPostNotificationWithUserInfo,
    NSAccessibilityPriorityKey, NSAccessibilityPriorityLevel, NSAccessibilityTextAreaRole,
    NSAccessibilityValueChangedNotification, NSApplication,
    NSApplicationDidBecomeActiveNotification, NSApplicationDidResignActiveNotification, NSCursor,
    NSEvent, NSEventModifierFlags, NSEventType, NSPasteboard, NSPasteboardTypeString,
    NSTextInputClient, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSWindowDidBecomeKeyNotification, NSWindowDidChangeOcclusionStateNotification,
    NSWindowDidResignKeyNotification, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSDictionary, NSNotification, NSNotificationCenter, NSNumber,
    NSPoint, NSRange, NSRect, NSSize, NSString, NSURL,
};
use objc2_quartz_core::{CALayer, CAMetalLayer};

use crate::focus::FocusState;
use crate::keymap::{map_key, mods_of};

/// 窗口还不可见时取帧会被跳过（`Occluded`）；补画的间隔与上限（之后靠遮挡状态通知）。
const RETRY_DELAY_S: f64 = 0.1;
const MAX_RETRIES: u32 = 20;

#[derive(Default)]
struct CanvasShared {
    handler: Option<Box<dyn InputHandler>>,
    fallback: Option<ShortcutFallback>,
    /// 鼠标底下是链接。
    link: bool,
    /// 输入法的预编辑串与光标（char 下标）；Some 表示组合中。
    marked: Option<(String, usize)>,
    /// 光标格的像素矩形（左上原点），候选窗定位用。
    ime_rect: RectPx,
    /// 交给输入法的那个按键：输入法没消费、回调 doCommandBySelector 时按它编码。
    current_key: Option<KeyInput>,
    /// 这个按键的 handleEvent 期间输入法已经上屏过文字。
    inserted: bool,
    /// 无障碍：窗口给的快照（不含播报）与拼好的文字。
    accessible: AccessibleSnapshot,
    text: crate::a11y::Text,
    /// 按下交出去了的键（只有它们的松开才送）。
    pressed: PressedKeys,
}

pub struct Ivars {
    shared: Rc<RefCell<CanvasShared>>,
    sink: RefCell<Option<Rc<RefCell<SurfaceSink>>>>,
    retry_pending: Cell<bool>,
    retries: Cell<u32>,
    observing: Cell<bool>,
    focus: Cell<FocusState>,
    /// 滚轮攒着的零头：(竖直, 水平)。
    wheel: Cell<(WheelAcc, WheelAcc)>,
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
            let layer = CAMetalLayer::new();
            // 窗口半透明时终端底色带透明度：层不能当成不透明的（不透明度 1 时画出来一样）。
            layer.setOpaque(false);
            Retained::into_super(layer)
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
            self.track_mouse();
            self.ivars().retries.set(0);
            self.redraw();
        }

        #[unsafe(method(berthRetryRedraw))]
        fn retry_redraw(&self) {
            self.ivars().retry_pending.set(false);
            self.redraw();
        }

        /// 窗口成为 / 不再是 key window，应用激活 / 失活：重新合成焦点。
        #[unsafe(method(berthFocusContext:))]
        fn focus_context(&self, _note: &NSNotification) {
            self.refresh_focus(None);
        }

        #[unsafe(method(berthOcclusionChanged:))]
        fn occlusion_changed(&self, _note: &NSNotification) {
            self.ivars().retries.set(0);
            self.redraw();
        }

        /// 终端区域用文本指针。只靠 cursor rect 不够：nsh 的分隔条紧挨着画布，离开分隔条时
        /// AppKit 不一定判定为进入了画布的 rect，左右箭头会留着。所以鼠标在画布上移动时也设一次。
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &self.pointer());
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, event: &NSEvent) {
            self.ibeam_if_inside(event);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.ibeam_if_inside(event);
        }

        /// 窗口开了鼠标移动事件时，`mouseMoved:` 发给第一响应者（有焦点的画布），不论鼠标在哪：
        /// 必须核对位置，否则在 nsh 分隔条上也会把左右箭头改成文本指针。
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            if self.ibeam_if_inside(event) {
                self.deliver_mouse(event, MouseKind::Move, None);
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window() {
                window.makeFirstResponder(Some(self));
            }
            self.deliver_mouse(event, MouseKind::Press, Some(MouseButton::Left));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.deliver_mouse(event, MouseKind::Release, Some(MouseButton::Left));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.deliver_mouse(event, MouseKind::Move, Some(MouseButton::Left));
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.deliver_mouse(event, MouseKind::Press, Some(MouseButton::Right));
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.deliver_mouse(event, MouseKind::Release, Some(MouseButton::Right));
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            self.deliver_mouse(event, MouseKind::Move, Some(MouseButton::Right));
        }

        // 「其他」键里只认中键（2 号）。
        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            if event.buttonNumber() == 2 {
                self.deliver_mouse(event, MouseKind::Press, Some(MouseButton::Middle));
            }
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            if event.buttonNumber() == 2 {
                self.deliver_mouse(event, MouseKind::Release, Some(MouseButton::Middle));
            }
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            if event.buttonNumber() == 2 {
                self.deliver_mouse(event, MouseKind::Move, Some(MouseButton::Middle));
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            self.handle_scroll(event);
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if ok {
                self.refresh_focus(Some(true));
            }
            ok
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if ok {
                self.refresh_focus(Some(false));
            }
            ok
        }

        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn accessibility_role(&self) -> Option<Retained<NSString>> {
            // SAFETY: AppKit 导出的常量字符串。
            Some(unsafe { NSAccessibilityTextAreaRole }.retain())
        }

        #[unsafe(method_id(accessibilityValue))]
        fn accessibility_value(&self) -> Option<Retained<NSString>> {
            Some(NSString::from_str(&self.ivars().shared.borrow().text.value))
        }

        #[unsafe(method(accessibilityNumberOfCharacters))]
        fn accessibility_number_of_characters(&self) -> isize {
            self.ivars().shared.borrow().text.len() as isize
        }

        #[unsafe(method(accessibilityVisibleCharacterRange))]
        fn accessibility_visible_character_range(&self) -> NSRange {
            NSRange::new(0, self.ivars().shared.borrow().text.len())
        }

        #[unsafe(method_id(accessibilitySelectedText))]
        fn accessibility_selected_text(&self) -> Option<Retained<NSString>> {
            Some(NSString::from_str(&self.ivars().shared.borrow().accessible.selection))
        }

        /// 读屏只看插入点：选区在画面上的位置不报，选中的文字由上一个方法给。
        #[unsafe(method(accessibilitySelectedTextRange))]
        fn accessibility_selected_text_range(&self) -> NSRange {
            NSRange::new(self.insertion_point(), 0)
        }

        #[unsafe(method(accessibilityInsertionPointLineNumber))]
        fn accessibility_insertion_point_line_number(&self) -> isize {
            let shared = self.ivars().shared.borrow();
            shared.text.line_for_index(self.insertion_point()) as isize
        }

        #[unsafe(method(accessibilityLineForIndex:))]
        fn accessibility_line_for_index(&self, index: isize) -> isize {
            let shared = self.ivars().shared.borrow();
            shared.text.line_for_index(index.max(0) as usize) as isize
        }

        #[unsafe(method(accessibilityRangeForLine:))]
        fn accessibility_range_for_line(&self, line: isize) -> NSRange {
            let shared = self.ivars().shared.borrow();
            let (start, len) = usize::try_from(line)
                .ok()
                .and_then(|l| shared.text.range_for_line(l))
                .unwrap_or((shared.text.len(), 0));
            NSRange::new(start, len)
        }

        #[unsafe(method_id(accessibilityStringForRange:))]
        fn accessibility_string_for_range(&self, range: NSRange) -> Option<Retained<NSString>> {
            let shared = self.ivars().shared.borrow();
            Some(NSString::from_str(&shared.text.slice(range.location, range.length)))
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            // 外壳快捷键可能卸下这个画布（释放 MacCanvas）；处理期间自己保活。
            let _keep = self.retain();
            self.handle_key(event);
        }

        /// 按下、松开了 Cmd 之类：鼠标没动，也让它底下的链接亮起来、暗下去。
        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            let Some(window) = self.window() else { return };
            let at = window.mouseLocationOutsideOfEventStream();
            let p = self.convertPoint_fromView(at, None);
            let b = self.bounds();
            let inside = p.x >= b.origin.x
                && p.y >= b.origin.y
                && p.x < b.origin.x + b.size.width
                && p.y < b.origin.y + b.size.height;
            if inside && NSEvent::pressedMouseButtons() == 0 {
                self.deliver_mouse_at(event, at, MouseKind::Move, None);
            }
        }

        /// 松开：不经过输入法、不触发快捷键。组合中的松开属于输入法，不送。
        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &NSEvent) {
            if self.ivars().shared.borrow().marked.is_some() {
                return;
            }
            if let Some(mut key) = Self::key_of(event)
                && self.ivars().shared.borrow_mut().pressed.release(key.code)
            {
                key.release = true;
                self.deliver_key(&key);
            }
        }
    }

    // SAFETY: 选择子与参数类型照 NSTextInputClient 协议声明。
    unsafe impl NSTextInputClient for CanvasView {
        #[unsafe(method(insertText:replacementRange:))]
        unsafe fn insert_text(&self, text: &AnyObject, _range: NSRange) {
            let s = text_of(text);
            {
                let mut shared = self.ivars().shared.borrow_mut();
                shared.marked = None;
                // 不清 current_key：有的输入法（如韩文）上屏后紧接着用 doCommandBySelector
                // 转发同一个回车 / 方向键，那时仍要送出这个键。
                shared.inserted = true;
            }
            let a = self.with_handler(|h| h.preedit(None));
            let b = self.with_handler(|h| h.text(&s));
            if a || b {
                self.redraw();
            }
        }

        #[unsafe(method(doCommandBySelector:))]
        unsafe fn do_command(&self, _selector: Sel) {
            let key = self.ivars().shared.borrow_mut().current_key.take();
            if let Some(key) = key {
                self.deliver_key(&key);
            }
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        unsafe fn set_marked_text(&self, text: &AnyObject, selected: NSRange, _range: NSRange) {
            let s = text_of(text);
            let preedit = if s.is_empty() {
                None
            } else {
                let cursor = char_index(&s, selected.location);
                Some(Preedit { text: s.clone(), cursor })
            };
            self.ivars().shared.borrow_mut().marked = preedit.as_ref().map(|p| (p.text.clone(), p.cursor));
            if self.with_handler(|h| h.preedit(preedit)) {
                self.redraw();
            }
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            self.ivars().shared.borrow_mut().marked = None;
            if self.with_handler(|h| h.preedit(None)) {
                self.redraw();
            }
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            match &self.ivars().shared.borrow().marked {
                Some((s, cursor)) => NSRange::new(utf16_len(s, *cursor), 0),
                None => NSRange::new(0, 0),
            }
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            match &self.ivars().shared.borrow().marked {
                Some((s, _)) => NSRange::new(0, s.encode_utf16().count()),
                None => NSRange::new(isize::MAX as usize, 0),
            }
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            self.ivars().shared.borrow().marked.is_some()
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        unsafe fn attributed_substring(
            &self,
            _range: NSRange,
            _actual: *mut NSRange,
        ) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSString>> {
            NSArray::new()
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        unsafe fn first_rect(&self, _range: NSRange, _actual: *mut NSRange) -> NSRect {
            self.ime_screen_rect()
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _point: NSPoint) -> usize {
            0
        }
    }
);

impl CanvasView {
    /// 光标在读屏文字里的下标；没有光标时在末尾。
    fn insertion_point(&self) -> usize {
        let shared = self.ivars().shared.borrow();
        match shared.accessible.cursor {
            Some(at) => shared.text.index_of(at),
            None => shared.text.len(),
        }
    }

    fn new(mtm: MainThreadMarker, shared: Rc<RefCell<CanvasShared>>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            shared,
            sink: RefCell::new(None),
            retry_pending: Cell::new(false),
            retries: Cell::new(0),
            observing: Cell::new(false),
            focus: Cell::new(FocusState::default()),
            wheel: Cell::new(Default::default()),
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
            // 焦点只靠第一响应者不够：切应用、切窗口、最小化时它不会辞职（S2a 计划 3 审查 C1）。
            for name in [
                NSWindowDidBecomeKeyNotification,
                NSWindowDidResignKeyNotification,
            ] {
                center.addObserver_selector_name_object(
                    self,
                    sel!(berthFocusContext:),
                    Some(name),
                    Some(&window),
                );
            }
            for name in [
                NSApplicationDidBecomeActiveNotification,
                NSApplicationDidResignActiveNotification,
            ] {
                center.addObserver_selector_name_object(
                    self,
                    sel!(berthFocusContext:),
                    Some(name),
                    None,
                );
            }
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

    /// 合成「第一响应者 + key window + 应用活动」，变了才通知。
    fn refresh_focus(&self, responder: Option<bool>) {
        let key = self.window().is_some_and(|w| w.isKeyWindow());
        let active = NSApplication::sharedApplication(self.mtm()).isActive();
        let mut f = self.ivars().focus.get();
        let changed = f.update(responder, Some(key), Some(active));
        self.ivars().focus.set(f);
        if let Some(now) = changed {
            self.focus_changed(now);
        }
    }

    fn focus_changed(&self, focused: bool) {
        if !focused {
            self.ivars().shared.borrow_mut().pressed.clear();
        }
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

    fn key_of(event: &NSEvent) -> Option<KeyInput> {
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
        map_key(
            event.keyCode(),
            &ignoring,
            &chars,
            event.modifierFlags().0 as u64,
        )
    }

    fn handle_key(&self, event: &NSEvent) {
        let Some(mut key) = Self::key_of(event) else {
            return;
        };
        key.repeat = event.isARepeat();
        let composing = self.ivars().shared.borrow().marked.is_some();
        // 组合中外壳快捷键不触发（docs/07 第 1 节规则 5）。
        if !composing {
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
        }
        // 这次按下会交出去（直接编码，或经输入法变成文字）：它的松开也送。组合中的按下归输入法。
        if !composing {
            self.ivars().shared.borrow_mut().pressed.press(key.code);
        }
        match ime_route(&key, composing, true) {
            ImeRoute::Raw => self.deliver_key(&key),
            ImeRoute::Ime => {
                {
                    let mut shared = self.ivars().shared.borrow_mut();
                    shared.current_key = Some(key);
                    shared.inserted = false;
                }
                // 输入法会同步回调 setMarkedText / insertText / doCommandBySelector；调用期间不持有借用。
                let handled = self
                    .inputContext()
                    .is_some_and(|context| context.handleEvent(event));
                let (leftover, inserted) = {
                    let mut shared = self.ivars().shared.borrow_mut();
                    (shared.current_key.take(), shared.inserted)
                };
                // 输入法没处理、也没上屏：按原样编码。上屏了却没转发：这个键用于上屏，不再送。
                if !handled
                    && !inserted
                    && let Some(key) = leftover
                {
                    self.deliver_key(&key);
                }
            }
        }
    }

    /// 取出输入处理器调用、放回；返回它的「要重画」。
    /// 鼠标在画布内、且不在左右两侧 `SPLITTER_MARGIN` 以内时设文本指针。nsh 的分隔条
    /// （9pt 宽）有一部分盖在画布上、由 nsh 先处理鼠标；那一段留给它的左右箭头。
    fn ibeam_if_inside(&self, event: &NSEvent) -> bool {
        const SPLITTER_MARGIN: f64 = 6.0;
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        let b = self.bounds();
        let inside = p.x >= b.origin.x + SPLITTER_MARGIN
            && p.y >= b.origin.y
            && p.x < b.origin.x + b.size.width - SPLITTER_MARGIN
            && p.y < b.origin.y + b.size.height;
        if inside {
            self.pointer().set();
        }
        inside
    }

    fn pointer(&self) -> Retained<NSCursor> {
        if self.ivars().shared.borrow().link {
            NSCursor::pointingHandCursor()
        } else {
            NSCursor::IBeamCursor()
        }
    }

    /// 鼠标事件交给输入处理器：坐标换成画布的物理像素、左上原点。
    fn deliver_mouse(&self, event: &NSEvent, kind: MouseKind, button: Option<MouseButton>) {
        self.deliver_mouse_at(event, event.locationInWindow(), kind, button);
    }

    /// `at`：窗口坐标。键盘事件自己的位置不可靠，所以由调用方给。
    fn deliver_mouse_at(
        &self,
        event: &NSEvent,
        at: NSPoint,
        kind: MouseKind,
        button: Option<MouseButton>,
    ) {
        let p = self.convertPoint_fromView(at, None);
        let scale = self.window().map_or(1.0, |w| w.backingScaleFactor());
        let b = self.bounds();
        let ev = MouseInput {
            kind,
            button,
            x: (p.x - b.origin.x) * scale,
            y: (b.origin.y + b.size.height - p.y) * scale,
            mods: mods_of(event.modifierFlags().0 as u64),
            precise: event.r#type() == NSEventType::ScrollWheel
                && event.hasPreciseScrollingDeltas(),
        };
        if self.with_handler(|h| h.mouse(&ev)) {
            self.redraw();
        }
    }

    /// 滚轮：触控板给的是点（攒够 `POINTS_PER_STEP` 算一格），鼠标滚轮给的是行（每次至少一格）。
    fn handle_scroll(&self, event: &NSEvent) {
        const POINTS_PER_STEP: f64 = 12.0;
        let precise = event.hasPreciseScrollingDeltas();
        let (mut vertical, mut horizontal) = self.ivars().wheel.get();
        let steps = |acc: &mut WheelAcc, delta: f64| {
            if precise {
                acc.steps(delta, POINTS_PER_STEP)
            } else if delta == 0.0 {
                0
            } else {
                acc.steps(delta.signum() * delta.abs().round().max(1.0), 1.0)
            }
        };
        let dy = steps(&mut vertical, event.scrollingDeltaY());
        let dx = steps(&mut horizontal, event.scrollingDeltaX());
        self.ivars().wheel.set((vertical, horizontal));
        // 正的位移 = 内容往下 / 往右走 = 向上 / 向左滚。
        for (n, positive, negative) in [
            (dy, MouseButton::WheelUp, MouseButton::WheelDown),
            (dx, MouseButton::WheelLeft, MouseButton::WheelRight),
        ] {
            let button = if n > 0 { positive } else { negative };
            for _ in 0..n.abs() {
                self.deliver_mouse(event, MouseKind::Press, Some(button));
            }
        }
    }

    /// 跟踪鼠标进入与移动（随可见区域自动调整，只加一次）。
    fn track_mouse(&self) {
        if self.trackingAreas().count() > 0 {
            return;
        }
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::CursorUpdate
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: owner 是视图自己（跟踪区域不持有它）；没有 userInfo。
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                self.mtm().alloc::<NSTrackingArea>(),
                NSRect::ZERO,
                options,
                Some(self),
                None,
            )
        };
        self.addTrackingArea(&area);
    }

    fn with_handler(&self, f: impl FnOnce(&mut dyn InputHandler) -> bool) -> bool {
        let handler = self.ivars().shared.borrow_mut().handler.take();
        let Some(mut handler) = handler else {
            return false;
        };
        let redraw = f(handler.as_mut());
        self.ivars()
            .shared
            .borrow_mut()
            .handler
            .get_or_insert(handler);
        redraw
    }

    fn deliver_key(&self, key: &KeyInput) {
        if self.with_handler(|h| h.key(key)) {
            self.redraw();
        }
    }

    /// 光标格的屏幕矩形（候选窗定位）：像素、左上原点 → 视图点坐标（左下原点）→ 屏幕。
    fn ime_screen_rect(&self) -> NSRect {
        let r = self.ivars().shared.borrow().ime_rect;
        let Some(window) = self.window() else {
            return NSRect::ZERO;
        };
        let scale = window.backingScaleFactor();
        let height = self.bounds().size.height;
        let local = NSRect::new(
            NSPoint::new(
                f64::from(r.x) / scale,
                height - (f64::from(r.y) + f64::from(r.h)) / scale,
            ),
            NSSize::new(f64::from(r.w) / scale, f64::from(r.h) / scale),
        );
        window.convertRectToScreen(self.convertRect_toView(local, None))
    }
}

/// 输入法给的文字：NSString 或 NSAttributedString。
fn text_of(obj: &AnyObject) -> String {
    if let Some(a) = obj.downcast_ref::<NSAttributedString>() {
        a.string().to_string()
    } else if let Some(s) = obj.downcast_ref::<NSString>() {
        s.to_string()
    } else {
        String::new()
    }
}

/// UTF-16 下标 → char 下标（超出时取末尾）。
fn char_index(s: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, c) in s.chars().enumerate() {
        if units >= utf16 {
            return i;
        }
        units += c.len_utf16();
    }
    s.chars().count()
}

/// char 下标 → UTF-16 长度。
fn utf16_len(s: &str, chars: usize) -> usize {
    s.chars().take(chars).map(char::len_utf16).sum()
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

    fn set_ime_cursor_rect(&mut self, rect: RectPx) {
        self.shared.borrow_mut().ime_rect = rect;
    }

    fn set_accessible_text(&mut self, text: AccessibleSnapshot) {
        let announce = text.new_output.join("\n");
        let changed = {
            let mut shared = self.shared.borrow_mut();
            let rows = shared.accessible.rows != text.rows;
            if rows {
                shared.text = crate::a11y::Text::new(&text.rows);
            }
            let changed = rows || shared.accessible.cursor != text.cursor;
            shared.accessible = AccessibleSnapshot {
                new_output: Vec::new(),
                ..text
            };
            changed
        };
        let element: &AnyObject = &self.view;
        if changed {
            // SAFETY: 画布是 NSView，AppKit 导出的常量。
            unsafe {
                NSAccessibilityPostNotification(element, NSAccessibilityValueChangedNotification)
            };
        }
        if !announce.is_empty() {
            let text = NSString::from_str(&announce);
            let priority = NSNumber::new_isize(NSAccessibilityPriorityLevel::Medium.0);
            // SAFETY: 同上；键是 AppKit 导出的常量，值是 NSString / NSNumber。
            unsafe {
                let info = NSDictionary::<NSString, AnyObject>::from_slices(
                    &[NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey],
                    &[&**text as &AnyObject, &**priority as &AnyObject],
                );
                NSAccessibilityPostNotificationWithUserInfo(
                    element,
                    NSAccessibilityAnnouncementRequestedNotification,
                    Some(&info),
                );
            }
        }
    }

    fn request_focus(&mut self) {
        if let Some(window) = self.view.window() {
            window.makeFirstResponder(Some(&self.view));
        }
    }

    fn raise(&mut self) {
        let app = NSApplication::sharedApplication(self.view.mtm());
        #[allow(deprecated)] // `activate`（macOS 14+）不在支持的最低版本里。
        app.activateIgnoringOtherApps(true);
        if let Some(window) = self.view.window() {
            if window.isMiniaturized() {
                window.deminiaturize(None);
            }
            window.makeKeyAndOrderFront(None);
            window.makeFirstResponder(Some(&self.view));
        }
    }

    fn read_clipboard(&self, done: Box<dyn FnOnce(String)>) {
        // SAFETY: 系统给的常量字符串。
        let kind = unsafe { NSPasteboardTypeString };
        if let Some(text) = NSPasteboard::generalPasteboard().stringForType(kind) {
            done(text.to_string());
        }
    }

    fn write_clipboard(&self, text: &str) {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        // SAFETY: 系统给的常量字符串。
        let kind = unsafe { NSPasteboardTypeString };
        if !board.setString_forType(&NSString::from_str(text), kind) {
            log::warn!("cannot write the clipboard");
        }
    }

    fn set_link_pointer(&mut self, on: bool) {
        self.shared.borrow_mut().link = on;
        self.view.pointer().set();
        if let Some(window) = self.view.window() {
            window.invalidateCursorRectsForView(&self.view);
        }
    }

    fn open_url(&self, uri: &str) {
        let opened = NSURL::URLWithString(&NSString::from_str(uri))
            .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url));
        if !opened {
            log::warn!("cannot open the link");
        }
    }

    fn reveal(&self, path: &str) {
        NSWorkspace::sharedWorkspace().selectFile_inFileViewerRootedAtPath(
            Some(&NSString::from_str(path)),
            &NSString::from_str(""),
        );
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
