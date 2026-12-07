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

pub(super) fn run(spec: &WindowSpec) -> ExitCode {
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

pub(super) fn post_ui(f: Box<dyn FnOnce() + Send>) {
    dispatch2::DispatchQueue::main().exec_async(f);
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
    super::components_ready();
}

pub(crate) struct Container {
    view: Retained<NSView>,
}

fn child_view(view: NativeView) -> Option<&'static NSView> {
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
