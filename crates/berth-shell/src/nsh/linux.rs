//! Linux：`term.surface` 容器是一个 `gtk::Box`；画布控件以 hexpand / vexpand 铺满它。
//!
//! 未在 Linux 上运行，以 CI 与虚拟机为准。

use std::process::ExitCode;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use nsh_platform_linux::gtk4 as gtk;
use nsh_platform_linux::{
    AppOptions, AppSource, ComponentContext, Components, NativeComponent, Root, run_app,
    set_components,
};

use super::{BerthRoot, SURFACE_COMPONENT};
use crate::registry::{ContainerId, SlotContainer};
use crate::types::{NativeView, WindowSpec};

pub(super) fn run(spec: &WindowSpec) -> ExitCode {
    set_components(register);
    let code = run_app(
        AppSource::Rust(Root::of::<BerthRoot>()),
        AppOptions {
            title: spec.title.clone(),
            app_id: "dev.berth.spike".into(),
            size: (spec.size_pt.0 as i32, spec.size_pt.1 as i32),
            ..Default::default()
        },
    );
    if code == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub(super) fn post_ui(f: Box<dyn FnOnce() + Send>) {
    // 不用 `MainContext::invoke`：在主线程上调用时它当场执行 `f`，而调用方可能正借着注册表
    // （例如画帧时 post 出来的闭包），必须推迟到下一轮事件循环。
    glib::timeout_add_once(std::time::Duration::ZERO, f);
}

fn register(components: &Components) {
    components.register(
        SURFACE_COMPONENT,
        Rc::new(|_cx: ComponentContext| -> Box<dyn NativeComponent> {
            let container = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let id = super::next_container_id();
            super::container_created(
                id,
                Container {
                    container: container.clone(),
                },
            );
            Box::new(SlotComponent { id, container })
        }),
    );
    super::components_ready();
}

pub(crate) struct Container {
    container: gtk::Box,
}

fn child_widget(view: NativeView) -> Option<gtk::Widget> {
    match view {
        // SAFETY: 指针来自 `CanvasHost::native_view`，画布存活期间有效；from_glib_none 增加一次引用。
        NativeView::Gtk(ptr) => Some(unsafe {
            glib::translate::from_glib_none(ptr.as_ptr() as *mut gtk::ffi::GtkWidget)
        }),
        _ => None,
    }
}

impl SlotContainer for Container {
    fn attach(&mut self, view: NativeView) {
        let Some(child) = child_widget(view) else {
            return;
        };
        let ours = self.container.clone().upcast::<gtk::Widget>();
        if let Some(parent) = child.parent() {
            if parent == ours {
                return;
            }
            child.unparent();
        }
        child.set_hexpand(true);
        child.set_vexpand(true);
        self.container.append(&child);
    }

    fn detach(&mut self, view: NativeView) {
        let Some(child) = child_widget(view) else {
            return;
        };
        let ours = self.container.clone().upcast::<gtk::Widget>();
        if child.parent().as_ref() == Some(&ours) {
            self.container.remove(&child);
        }
    }
}

struct SlotComponent {
    id: ContainerId,
    container: gtk::Box,
}

impl NativeComponent for SlotComponent {
    fn widget(&self) -> gtk::Widget {
        self.container.clone().upcast()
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
