//! Windows：`term.surface` 容器是一个 Berth 自己的窗口（隐藏的 `WS_POPUP` 创建，nsh 改成子窗口并按布局
//! 摆放）；画布窗口再作为容器的子窗口铺满它。`NativeComponent::window()` 只在创建后被问一次，所以容器在
//! 工厂里就要有 HWND。
//!
//! 未在 Windows 上运行，以 CI 与虚拟机为准。

use std::cell::Cell;
use std::num::NonZeroIsize;
use std::process::ExitCode;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering};

use nsh_platform_windows::windows::Win32::Foundation::HWND as NshHwnd;
use nsh_platform_windows::{
    AppOptions, AppSource, ComponentContext, Components, NativeComponent, Root, run_app,
    set_components,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_STYLE, GWLP_USERDATA, GetClientRect,
    GetParent, GetWindowLongPtrW, HWND_MESSAGE, PostMessageW, RegisterClassExW, SW_HIDE,
    SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetParent, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WM_APP, WM_ERASEBKGND, WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_POPUP,
    WS_VISIBLE,
};

use super::{BerthRoot, SURFACE_COMPONENT};
use crate::registry::{ContainerId, SlotContainer};
use crate::types::{NativeView, WindowSpec};

const SLOT_CLASS: &str = "BerthSlot";
const POST_CLASS: &str = "BerthPost";
const WM_BERTH_POST: u32 = WM_APP + 1;

static POST_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static PARKING: Cell<isize> = const { Cell::new(0) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn register_classes() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        for (name, proc_) in [
            (
                SLOT_CLASS,
                slot_proc as unsafe extern "system" fn(_, _, _, _) -> _,
            ),
            (POST_CLASS, post_proc),
        ] {
            let name = wide(name);
            // SAFETY: 标准的窗口类注册；不设背景刷（避免 GDI 擦除闪烁）。
            unsafe {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(proc_),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(null()),
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: name.as_ptr(),
                    hIconSm: null_mut(),
                };
                RegisterClassExW(&class);
            }
        }
    });
}

fn create(class: &str, parent: HWND) -> HWND {
    let class = wide(class);
    // SAFETY: 创建本线程的窗口；不带 WS_VISIBLE。
    unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            parent,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    }
}

/// 卸下的画布窗口暂放在这里：子窗口必须一直有父窗口才能保留 `WS_CHILD`。
fn parking() -> HWND {
    PARKING.with(|p| {
        if p.get() == 0 {
            p.set(create(SLOT_CLASS, null_mut()) as isize);
        }
        p.get() as HWND
    })
}

fn fill(child: HWND, parent: HWND) {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 两个窗口都属于本线程。
    unsafe {
        GetClientRect(parent, &mut rect);
        SetWindowPos(
            child,
            null_mut(),
            0,
            0,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

unsafe extern "system" fn slot_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            // SAFETY: GWLP_USERDATA 存的是当前挂着的画布 HWND（或 0）。
            let child = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as HWND;
            if !child.is_null() {
                fill(child, hwnd);
            }
            0
        }
        // SAFETY: 标准的默认处理。
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn post_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_BERTH_POST {
        // SAFETY: lparam 是 post_ui 里 Box::into_raw 得到的指针，只被消费一次。
        let f = unsafe { Box::from_raw(lparam as *mut Box<dyn FnOnce() + Send>) };
        f();
        return 0;
    }
    // SAFETY: 标准的默认处理。
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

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
    let hwnd = POST_HWND.load(Ordering::Acquire);
    if hwnd == 0 {
        log::error!("post_ui before the UI thread started; dropped");
        return;
    }
    let ptr = Box::into_raw(Box::new(f));
    // SAFETY: 投递给 UI 线程的 message-only 窗口；失败时收回指针。
    if unsafe { PostMessageW(hwnd as HWND, WM_BERTH_POST, 0, ptr as LPARAM) } == 0 {
        // SAFETY: 消息没进队列，指针仍归我们。
        drop(unsafe { Box::from_raw(ptr) });
    }
}

/// nsh 在 UI 线程（`nsh-ui`）、加载应用之前调用。
fn register(components: &Components) {
    register_classes();
    if POST_HWND.load(Ordering::Acquire) == 0 {
        POST_HWND.store(create(POST_CLASS, HWND_MESSAGE) as isize, Ordering::Release);
    }
    components.register(
        SURFACE_COMPONENT,
        Rc::new(|_cx: ComponentContext| -> Box<dyn NativeComponent> {
            let hwnd = create(SLOT_CLASS, null_mut());
            let id = super::next_container_id();
            super::container_created(id, Container { hwnd });
            Box::new(SlotComponent { id, hwnd })
        }),
    );
    super::components_ready();
}

pub(crate) struct Container {
    hwnd: HWND,
}

fn child_hwnd(view: NativeView) -> Option<HWND> {
    match view {
        NativeView::Win32(h) => Some(NonZeroIsize::get(h) as HWND),
        _ => None,
    }
}

impl SlotContainer for Container {
    fn attach(&mut self, view: NativeView) {
        let Some(child) = child_hwnd(view) else {
            return;
        };
        // SAFETY: 画布窗口与容器都属于本线程。
        unsafe {
            let style = GetWindowLongPtrW(child, GWL_STYLE) as u32;
            let style = (style & !WS_POPUP) | WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE;
            SetWindowLongPtrW(child, GWL_STYLE, style as isize);
            SetParent(child, self.hwnd);
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, child as isize);
        }
        fill(child, self.hwnd);
    }

    fn detach(&mut self, view: NativeView) {
        let Some(child) = child_hwnd(view) else {
            return;
        };
        // SAFETY: 同上。
        unsafe {
            if GetParent(child) == self.hwnd {
                ShowWindow(child, SW_HIDE);
                SetParent(child, parking());
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            }
        }
    }
}

struct SlotComponent {
    id: ContainerId,
    hwnd: HWND,
}

impl NativeComponent for SlotComponent {
    fn window(&self) -> Option<NshHwnd> {
        Some(NshHwnd(self.hwnd))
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
        // SAFETY: nsh 只隐藏、从不销毁组件的窗口。
        unsafe { DestroyWindow(self.hwnd) };
    }
}
