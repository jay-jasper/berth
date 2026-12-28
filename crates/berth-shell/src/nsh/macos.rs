//! macOS：`term.surface` 容器是一个普通的 NSView；画布视图靠 autoresizing 铺满容器
//! （nsh 用 `setFrame:` 调容器尺寸，不设 autoresizing）。

use std::process::ExitCode;
use std::rc::Rc;

use nsh_platform_macos::objc2::rc::Retained;
use nsh_platform_macos::objc2::{MainThreadMarker, MainThreadOnly};
use nsh_platform_macos::objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use nsh_platform_macos::objc2_foundation::NSRect;
use nsh_platform_macos::{
    AppOptions, AppSource, ComponentContext, Components, NativeComponent, Root, run_app,
    set_components,
};

use super::{BerthRoot, SURFACE_COMPONENT};
use crate::registry::{ContainerId, SlotContainer};
use crate::types::{NativeView, WindowSpec};

/// 主 run loop 上的高优先级队列（S1b 规格 5.5）：`post_ui` 的主路径。
static MAIN_QUEUE: std::sync::OnceLock<super::uiqueue::UiQueue> = std::sync::OnceLock::new();

pub(super) fn run(spec: &WindowSpec) -> ExitCode {
    MAIN_QUEUE.get_or_init(|| super::uiqueue::UiQueue::new(super::uiqueue::RunLoop::main()));
    set_components(register);
    run_app(
        AppSource::Rust(Root::of::<BerthRoot>()),
        AppOptions {
            title: spec.title.clone(),
            app_id: "dev.berth.spike".into(),
            size: (spec.size_pt.0 as i32, spec.size_pt.1 as i32),
            ..Default::default()
        },
    )
}

/// 回主线程：走主 run loop 上的高优先级 source（`run` 之前没有它时退回主派发队列）。
/// 主派发队列在 run loop 的一轮里排在输入事件之后处理，按键回显的尾部延迟就在这里。
pub(super) fn post_ui(f: Box<dyn FnOnce() + Send>) {
    match MAIN_QUEUE.get() {
        Some(q) => q.post(f),
        None => dispatch2::DispatchQueue::main().exec_async(f),
    }
}

fn register(components: &Components) {
    components.register(
        SURFACE_COMPONENT,
        Rc::new(|_cx: ComponentContext| -> Box<dyn NativeComponent> {
            let mtm = MainThreadMarker::new().expect("components are made on the main thread");
            let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
            let id = super::next_container_id();
            super::container_created(id, Container { view: view.clone() });
            Box::new(SlotComponent { id, view })
        }),
    );
    super::native_controls::register(components);
    super::components_ready();
}

pub(crate) struct Container {
    view: Retained<NSView>,
}

/// 画布的原生视图。借用的寿命跟着画布：只在画布存活、注册表持有它的期间用（调用方不存下这个引用）。
fn child_view<'a>(view: NativeView) -> Option<&'a NSView> {
    match view {
        // SAFETY: AppKit 视图指针来自 `CanvasHost::native_view`，在画布存活期间有效；
        // 注册表只在画布存活期间调用 attach / detach。
        NativeView::AppKit(ptr) => Some(unsafe { ptr.cast::<NSView>().as_ref() }),
        _ => None,
    }
}

impl SlotContainer for Container {
    fn attach(&mut self, view: NativeView) {
        let Some(child) = child_view(view) else {
            return;
        };
        child.setFrame(self.view.bounds());
        child.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        self.view.addSubview(child);
    }

    fn detach(&mut self, view: NativeView) {
        let Some(child) = child_view(view) else {
            return;
        };
        // SAFETY: 在主线程上读取视图层级。
        let parent = unsafe { child.superview() };
        if parent.as_deref() == Some(&*self.view) {
            child.removeFromSuperview();
        }
    }
}

struct SlotComponent {
    id: ContainerId,
    view: Retained<NSView>,
}

impl NativeComponent for SlotComponent {
    fn view(&self) -> Retained<NSView> {
        self.view.clone()
    }

    fn set_prop(&mut self, name: &str, value: Option<&serde_json::Value>) {
        if name == "slot" {
            super::container_slot(self.id, value);
        }
    }
}

impl Drop for SlotComponent {
    fn drop(&mut self) {
        super::container_dropped(self.id);
    }
}
