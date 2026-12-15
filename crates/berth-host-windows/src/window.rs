//! 画布窗口：先以隐藏的顶层 `WS_POPUP` 创建，再由外壳的容器改成子窗口（docs/06 第 2.1 节）。
//! 状态放在 `GWLP_USERDATA` 指向的 `WindowState` 里；所有消息都在创建它的线程（nsh 的 `nsh-ui`）上处理。
//!
//! 未在 Windows 上运行，以 CI 与虚拟机为准。

use std::cell::RefCell;
use std::num::NonZeroIsize;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::Once;

use berth_render::gpu::{GpuContext, GpuError};
use berth_render::sink::{FrameSink, SharedSink};
use berth_render::surface::SurfaceSink;
use berth_shell::host::{CanvasHost, InputHandler, Preedit, ShortcutFallback};
use berth_shell::keys::{
    ImeRoute, Mods, MouseButton, MouseInput, MouseKind, PressedKeys, WheelAcc, ime_route,
};
use berth_shell::types::{AccessibleSnapshot, NativeView, RectPx};
use wgpu::rwh::{RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};
use windows_sys::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT, ScreenToClient};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_CURSORPOS,
    GCS_RESULTSTR, IME_COMPOSITION_STRING, ImmGetCompositionStringW, ImmGetContext,
    ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_F4, VK_LWIN,
    VK_MENU, VK_PROCESSKEY, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_OWNDC, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, HTCLIENT, IDC_ARROW, IDC_HAND, LoadCursorW, MSG, PM_NOREMOVE, PM_REMOVE,
    PeekMessageW, RegisterClassExW, SW_SHOWNORMAL, SetCursor, SetWindowLongPtrW, WM_CAPTURECHANGED,
    WM_CHAR, WM_DEADCHAR, WM_DPICHANGED_AFTERPARENT, WM_ERASEBKGND, WM_IME_CHAR,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS,
    WM_SIZE, WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW, WS_POPUP,
};

use crate::keymap::map_vk;

const CLASS_NAME: &str = "BerthCanvas";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[derive(Default)]
struct CanvasShared {
    handler: Option<Box<dyn InputHandler>>,
    fallback: Option<ShortcutFallback>,
    /// 鼠标底下是链接。
    link: bool,
    /// 输入法组合中（WM_IME_STARTCOMPOSITION 到 WM_IME_ENDCOMPOSITION）。
    composing: bool,
    /// 光标格的客户区像素矩形，组合窗与候选窗定位用。
    ime_rect: RectPx,
    /// WM_CHAR 拆开送来的代理对的前半。
    high_surrogate: Option<u16>,
    /// 滚轮攒着的零头：(竖直, 水平)。
    wheel: (WheelAcc, WheelAcc),
    /// 按下交出去了的键（只有它们的松开才送）。
    pressed: PressedKeys,
    /// 按着的鼠标键（按下送出去了、松开还没送）与鼠标最近的位置：捕获被别人拿走时替它们补上松开。
    held: Vec<MouseButton>,
    pointer: (i32, i32),
}

struct WindowState {
    shared: Rc<RefCell<CanvasShared>>,
    sink: RefCell<Option<Rc<RefCell<SurfaceSink>>>>,
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let name = wide(CLASS_NAME);
        // SAFETY: 标准的窗口类注册；类名缓冲在调用期间有效（系统会复制它）。
        unsafe {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_OWNDC,
                lpfnWndProc: Some(window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(null()),
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: name.as_ptr(),
                hIconSm: null_mut(),
            };
            RegisterClassExW(&class);
        }
    });
}

/// 取出窗口状态的一份强引用，在整条消息处理期间持有：处理器里的外壳快捷键可能卸下这个画布
/// （`WinCanvas::drop` 释放它那一份），状态仍活到消息处理结束。
fn state(hwnd: HWND) -> Option<Rc<WindowState>> {
    // SAFETY: GWLP_USERDATA 要么是 0，要么是 new_canvas 里 Rc::into_raw 得到的指针，
    // 那一份引用由 WinCanvas 持有，WinCanvas::drop 先清零再释放它。
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState;
        if ptr.is_null() {
            return None;
        }
        Rc::increment_strong_count(ptr);
        Some(Rc::from_raw(ptr))
    }
}

fn mods() -> Mods {
    // SAFETY: GetKeyState 读当前线程的键盘状态。
    let down = |vk: u16| unsafe { GetKeyState(i32::from(vk)) } < 0;
    Mods {
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        logo: down(VK_LWIN) || down(VK_RWIN),
    }
}

/// `WM_CHAR` 的一个 UTF-16 单元是不是文字。代理对的任一半算文字（返回占位的 U+FFFD）：
/// 按键据此走文字路径，两半由 `handle_char` 拼起来。控制字符不是文字（已作为按键处理）。
fn char_message_text(unit: u32) -> Option<String> {
    if (0xD800..=0xDFFF).contains(&unit) {
        return Some(char::REPLACEMENT_CHARACTER.to_string());
    }
    char::from_u32(unit)
        .filter(|c| !c.is_control())
        .map(String::from)
}

/// 紧随按键的是 `WM_DEADCHAR` / `WM_SYSDEADCHAR`：这是死键（如法语键盘的 `^`），
/// 它要和下一个键组合成一个字符，由随后的 `WM_CHAR` 送出；按键本身不能编码成键位字符。
fn dead_key_pending(hwnd: HWND) -> bool {
    [WM_DEADCHAR, WM_SYSDEADCHAR].into_iter().any(|kind| {
        // SAFETY: MSG 是纯数据；PeekMessageW 只写它，不移除消息。
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        unsafe { PeekMessageW(&mut msg, hwnd, kind, kind, PM_NOREMOVE) != 0 }
    })
}

/// 看一眼紧随按键的 `WM_CHAR` / `WM_SYSCHAR`（nsh 的消息循环已经 `TranslateMessage` 过）。
fn peek_text(hwnd: HWND, remove: bool) -> Option<String> {
    let flag = if remove { PM_REMOVE } else { PM_NOREMOVE };
    for kind in [WM_CHAR, WM_SYSCHAR] {
        // SAFETY: MSG 是纯数据；PeekMessageW 只写它。
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        if unsafe { PeekMessageW(&mut msg, hwnd, kind, kind, flag) } != 0 {
            return char_message_text(msg.wParam as u32);
        }
    }
    None
}

fn redraw(hwnd: HWND, st: &WindowState) {
    let Some(sink) = st.sink.borrow().clone() else {
        return;
    };
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: hwnd 是本线程的有效窗口。
    unsafe { GetClientRect(hwnd, &mut rect) };
    let size = (
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    );
    // SAFETY: 同上。
    let scale = f64::from(unsafe { GetDpiForWindow(hwnd) }.max(96)) / 96.0;
    let mut sink = sink.borrow_mut();
    sink.set_target_size(size, scale);
    sink.fire_redraw();
}

fn focus_changed(hwnd: HWND, st: &WindowState, focused: bool) {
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
        redraw(hwnd, st);
    }
}

/// 取出输入处理器调用、放回；返回它的「要重画」。
fn with_handler(st: &WindowState, f: impl FnOnce(&mut dyn InputHandler) -> bool) -> bool {
    let handler = st.shared.borrow_mut().handler.take();
    let Some(mut handler) = handler else {
        return false;
    };
    let again = f(handler.as_mut());
    st.shared.borrow_mut().handler.get_or_insert(handler);
    again
}

fn handle_key(hwnd: HWND, st: &WindowState, vk: u16, lparam: LPARAM) {
    if dead_key_pending(hwnd) {
        return;
    }
    let text = peek_text(hwnd, false);
    let Some(mut key) = map_vk(vk, mods(), text) else {
        return;
    };
    key.repeat = lparam & (1 << 30) != 0;
    let composing = st.shared.borrow().composing;
    if !composing {
        let fallback = st.shared.borrow_mut().fallback.take();
        if let Some(mut fallback) = fallback {
            let consumed = fallback(&key);
            st.shared.borrow_mut().fallback.get_or_insert(fallback);
            if consumed {
                let _ = peek_text(hwnd, true);
                return;
            }
        }
    }
    // 这次按下会交出去（直接编码，或随后的 WM_CHAR）：它的松开也送。组合中的按下归输入法。
    if !composing {
        st.shared.borrow_mut().pressed.press(key.code);
    }
    // 产生文字的普通按键交给随后的 WM_CHAR（输入法在那之前已有机会处理）；其余直接编码，
    // 并取走紧随的字符消息，免得再按文字送一次。
    // Windows 的 Alt 总是 Alt（AltGr 报成 Ctrl+Alt，走直接编码）：Alt 组合不当打字。
    if ime_route(&key, composing, true) == ImeRoute::Ime {
        return;
    }
    let _ = peek_text(hwnd, true);
    if with_handler(st, |h| h.key(&key)) {
        redraw(hwnd, st);
    }
}

/// 松开：不经过输入法、不触发快捷键。组合中的松开属于输入法，不送。
fn handle_key_up(hwnd: HWND, st: &WindowState, vk: u16) {
    if vk == VK_PROCESSKEY || st.shared.borrow().composing {
        return;
    }
    let Some(mut key) = map_vk(vk, mods(), None) else {
        return;
    };
    if !st.shared.borrow_mut().pressed.release(key.code) {
        return;
    }
    key.release = true;
    if with_handler(st, |h| h.key(&key)) {
        redraw(hwnd, st);
    }
}

/// 鼠标消息的 `lparam`：低 16 位 x、高 16 位 y，带符号（拖出窗口时是负的）。
fn point_of(lparam: LPARAM) -> (i32, i32) {
    (
        i32::from(lparam as u16 as i16),
        i32::from((lparam >> 16) as u16 as i16),
    )
}

/// 鼠标事件交给输入处理器。`at` 是客户区的物理像素。
fn deliver_mouse(
    hwnd: HWND,
    st: &WindowState,
    kind: MouseKind,
    button: Option<MouseButton>,
    at: (i32, i32),
) {
    let ev = MouseInput {
        kind,
        button,
        x: f64::from(at.0),
        y: f64::from(at.1),
        mods: mods(),
        precise: false,
    };
    if with_handler(st, |h| h.mouse(&ev)) {
        redraw(hwnd, st);
    }
}

/// 按下、松开了 Ctrl：鼠标没动，也让它底下的链接亮起来、暗下去。
fn control_changed(hwnd: HWND, st: &WindowState, vk: u16) {
    let at = {
        let shared = st.shared.borrow();
        (vk == VK_CONTROL && shared.held.is_empty()).then_some(shared.pointer)
    };
    if let Some(at) = at {
        deliver_mouse(hwnd, st, MouseKind::Move, None, at);
    }
}

/// 移动时按着的键：`wparam` 的 MK_LBUTTON (1) / MK_RBUTTON (2) / MK_MBUTTON (0x10)。
fn held_button(wparam: WPARAM) -> Option<MouseButton> {
    if wparam & 0x01 != 0 {
        Some(MouseButton::Left)
    } else if wparam & 0x10 != 0 {
        Some(MouseButton::Middle)
    } else if wparam & 0x02 != 0 {
        Some(MouseButton::Right)
    } else {
        None
    }
}

/// 滚轮：`wparam` 的高 16 位是位移（120 = 一格，精细滚轮给得更小），`lparam` 是屏幕坐标。
fn handle_wheel(hwnd: HWND, st: &WindowState, wparam: WPARAM, lparam: LPARAM, horizontal: bool) {
    const WHEEL_DELTA: f64 = 120.0;
    let delta = f64::from((wparam >> 16) as u16 as i16);
    let steps = {
        let mut shared = st.shared.borrow_mut();
        let acc = if horizontal {
            &mut shared.wheel.1
        } else {
            &mut shared.wheel.0
        };
        acc.steps(delta, WHEEL_DELTA)
    };
    let (x, y) = point_of(lparam);
    let mut p = POINT { x, y };
    // SAFETY: 本线程的窗口；POINT 是纯数据。
    unsafe { ScreenToClient(hwnd, &mut p) };
    // 竖直：正 = 向上；水平：正 = 向右。
    let button = match (horizontal, steps > 0) {
        (false, true) => MouseButton::WheelUp,
        (false, false) => MouseButton::WheelDown,
        (true, true) => MouseButton::WheelRight,
        (true, false) => MouseButton::WheelLeft,
    };
    for _ in 0..steps.abs() {
        deliver_mouse(hwnd, st, MouseKind::Press, Some(button), (p.x, p.y));
    }
}

/// WM_CHAR：UTF-16 单元，代理对分两条送来；控制字符已作为按键处理过。
fn handle_char(hwnd: HWND, st: &WindowState, unit: u16) {
    let c = {
        let mut shared = st.shared.borrow_mut();
        match unit {
            0xD800..=0xDBFF => {
                shared.high_surrogate = Some(unit);
                return;
            }
            0xDC00..=0xDFFF => {
                let Some(high) = shared.high_surrogate.take() else {
                    return;
                };
                char::decode_utf16([high, unit]).next().and_then(Result::ok)
            }
            _ => {
                shared.high_surrogate = None;
                char::from_u32(u32::from(unit))
            }
        }
    };
    let Some(c) = c.filter(|c| !c.is_control()) else {
        return;
    };
    if with_handler(st, |h| h.text(c.encode_utf8(&mut [0; 4]))) {
        redraw(hwnd, st);
    }
}

/// 把组合窗与候选窗移到光标格（客户区坐标）。
fn place_ime_windows(hwnd: HWND, st: &WindowState) {
    let r = st.shared.borrow().ime_rect;
    // SAFETY: 本线程窗口的输入法上下文，用完释放；结构体是纯数据。
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            return;
        }
        let comp = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: POINT { x: r.x, y: r.y },
            rcArea: std::mem::zeroed(),
        };
        ImmSetCompositionWindow(himc, &comp);
        let cand = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_CANDIDATEPOS,
            ptCurrentPos: POINT {
                x: r.x,
                y: r.y + r.h as i32,
            },
            rcArea: std::mem::zeroed(),
        };
        ImmSetCandidateWindow(himc, &cand);
        ImmReleaseContext(hwnd, himc);
    }
}

/// 读组合串（GCS_RESULTSTR / GCS_COMPSTR）。
fn composition_string(hwnd: HWND, which: IME_COMPOSITION_STRING) -> Option<(String, usize)> {
    // SAFETY: 先查长度（字节）再读进足够大的缓冲；上下文用完释放。
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            return None;
        }
        let bytes = ImmGetCompositionStringW(himc, which, null_mut(), 0);
        let mut out = None;
        if bytes >= 0 {
            let mut buf = vec![0u16; bytes as usize / 2];
            let read = ImmGetCompositionStringW(himc, which, buf.as_mut_ptr().cast(), bytes as u32);
            if read >= 0 {
                buf.truncate(read as usize / 2);
                let cursor16 =
                    ImmGetCompositionStringW(himc, GCS_CURSORPOS, null_mut(), 0).max(0) as usize;
                let text = String::from_utf16_lossy(&buf);
                let cursor = char::decode_utf16(buf.iter().copied().take(cursor16)).count();
                out = Some((text, cursor));
            }
        }
        ImmReleaseContext(hwnd, himc);
        out
    }
}

fn handle_composition(hwnd: HWND, st: &WindowState, flags: u32) {
    let mut again = false;
    if flags & GCS_RESULTSTR != 0
        && let Some((text, _)) = composition_string(hwnd, GCS_RESULTSTR)
    {
        again |= with_handler(st, |h| h.preedit(None));
        if !text.is_empty() {
            again |= with_handler(st, |h| h.text(&text));
        }
    }
    if flags & GCS_COMPSTR != 0
        && let Some((text, cursor)) = composition_string(hwnd, GCS_COMPSTR)
    {
        let preedit = (!text.is_empty()).then_some(Preedit { text, cursor });
        again |= with_handler(st, |h| h.preedit(preedit));
    }
    if again {
        redraw(hwnd, st);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(st) = state(hwnd) else {
        // SAFETY: 标准的默认处理。
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let st = &*st;
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            // SAFETY: PAINTSTRUCT 是纯数据；BeginPaint / EndPaint 成对调用。
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
            }
            redraw(hwnd, st);
            0
        }
        WM_SIZE | WM_DPICHANGED_AFTERPARENT => {
            redraw(hwnd, st);
            0
        }
        WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN => {
            // 按住时抓住鼠标：拖出窗口也收得到移动与松开。
            // SAFETY: 本线程的窗口。
            unsafe {
                if msg == WM_LBUTTONDOWN {
                    SetFocus(hwnd);
                }
                SetCapture(hwnd);
            }
            let button = match msg {
                WM_LBUTTONDOWN => MouseButton::Left,
                WM_MBUTTONDOWN => MouseButton::Middle,
                _ => MouseButton::Right,
            };
            {
                let mut shared = st.shared.borrow_mut();
                shared.held.retain(|b| *b != button);
                shared.held.push(button);
                shared.pointer = point_of(lparam);
            }
            deliver_mouse(hwnd, st, MouseKind::Press, Some(button), point_of(lparam));
            0
        }
        WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => {
            let button = match msg {
                WM_LBUTTONUP => MouseButton::Left,
                WM_MBUTTONUP => MouseButton::Middle,
                _ => MouseButton::Right,
            };
            // 先从「按着的」里去掉：下面放掉捕获会立刻收到 WM_CAPTURECHANGED，不能再补一次松开。
            let known = {
                let mut shared = st.shared.borrow_mut();
                let before = shared.held.len();
                shared.held.retain(|b| *b != button);
                shared.pointer = point_of(lparam);
                shared.held.len() != before
            };
            // 还有别的键按着时不放（`wparam` 是松开之后仍按着的键）。
            if held_button(wparam).is_none() {
                // SAFETY: 放掉本线程的鼠标捕获。
                unsafe { ReleaseCapture() };
            }
            // 捕获被拿走时已经替它补过松开的，不再送一次。
            if known {
                deliver_mouse(hwnd, st, MouseKind::Release, Some(button), point_of(lparam));
            }
            0
        }
        // 捕获被别人拿走（Alt+Tab、弹出的窗口）：之后的松开收不到了，现在替按着的键补上，
        // 否则程序以为键一直按着。
        WM_CAPTURECHANGED => {
            if lparam as HWND != hwnd {
                let (held, at) = {
                    let mut shared = st.shared.borrow_mut();
                    (std::mem::take(&mut shared.held), shared.pointer)
                };
                for button in held {
                    deliver_mouse(hwnd, st, MouseKind::Release, Some(button), at);
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            st.shared.borrow_mut().pointer = point_of(lparam);
            deliver_mouse(
                hwnd,
                st,
                MouseKind::Move,
                held_button(wparam),
                point_of(lparam),
            );
            0
        }
        // 客户区里鼠标底下是链接：手形指针；其余照窗口类的。
        WM_SETCURSOR if lparam as u16 == HTCLIENT as u16 && st.shared.borrow().link => {
            // SAFETY: 系统自带的指针。
            unsafe { SetCursor(LoadCursorW(null_mut(), IDC_HAND)) };
            1
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            handle_wheel(hwnd, st, wparam, lparam, msg == WM_MOUSEHWHEEL);
            0
        }
        WM_SETFOCUS => {
            focus_changed(hwnd, st, true);
            0
        }
        WM_KILLFOCUS => {
            focus_changed(hwnd, st, false);
            0
        }
        WM_SYSKEYDOWN if wparam as u16 == VK_F4 => {
            // Alt+F4 交给系统关窗口。
            // SAFETY: 标准的默认处理。
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // 输入法正在处理这个按键。
        WM_KEYDOWN if wparam as u16 == VK_PROCESSKEY => 0,
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            control_changed(hwnd, st, wparam as u16);
            handle_key(hwnd, st, wparam as u16, lparam);
            0
        }
        // 不交给 DefWindowProcW：否则单按 Alt / F10 会激活菜单。
        WM_KEYUP | WM_SYSKEYUP => {
            handle_key_up(hwnd, st, wparam as u16);
            control_changed(hwnd, st, wparam as u16);
            0
        }
        WM_CHAR => {
            handle_char(hwnd, st, wparam as u16);
            0
        }
        WM_IME_STARTCOMPOSITION => {
            st.shared.borrow_mut().composing = true;
            place_ime_windows(hwnd, st);
            0
        }
        WM_IME_COMPOSITION => {
            handle_composition(hwnd, st, lparam as u32);
            0
        }
        WM_IME_ENDCOMPOSITION => {
            st.shared.borrow_mut().composing = false;
            if with_handler(st, |h| h.preedit(None)) {
                redraw(hwnd, st);
            }
            0
        }
        // 结果已在 WM_IME_COMPOSITION 的 GCS_RESULTSTR 里送出。
        WM_IME_CHAR => 0,
        // 不交给 DefWindowProcW：否则单按 Alt / F10 会激活菜单。
        WM_SYSCHAR => 0,
        // SAFETY: 标准的默认处理。
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub struct WinCanvas {
    hwnd: HWND,
    state: *const WindowState,
    shared: Rc<RefCell<CanvasShared>>,
    /// `Option`：drop 时必须先释放 surface（DX12 swapchain）再销毁 HWND。
    sink: Option<SharedSink<SurfaceSink>>,
    size: ((u32, u32), f64),
}

/// 创建一个画布。必须在 nsh 的 UI 线程（`nsh-ui`）上调用。
pub fn new_canvas(gpu: Rc<GpuContext>) -> Result<Box<dyn CanvasHost>, GpuError> {
    register_class();
    let class = wide(CLASS_NAME);
    // SAFETY: 隐藏的顶层 WS_POPUP；外壳的容器之后把它改成子窗口。
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    let handle = NonZeroIsize::new(hwnd as isize)
        .ok_or_else(|| GpuError::Surface("CreateWindowExW failed".into()))?;
    let shared = Rc::new(RefCell::new(CanvasShared::default()));
    let state = Rc::into_raw(Rc::new(WindowState {
        shared: shared.clone(),
        sink: RefCell::new(None),
    }));
    // SAFETY: 指针在 WinCanvas::drop 里清零后才释放。
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize) };
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        // wgpu 29 用窗口句柄建 surface 时必须给显示句柄（CI 上 None 报 “No `DisplayHandle` is available”）。
        raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
        raw_window_handle: RawWindowHandle::Win32(Win32WindowHandle::new(handle)),
    };
    // SAFETY: 窗口在 WinCanvas::drop 里先释放 sink 再销毁。
    let sink = match unsafe { SurfaceSink::new(gpu, target) } {
        Ok(sink) => Rc::new(RefCell::new(sink)),
        Err(e) => {
            // SAFETY: 清掉刚放进去的状态并销毁窗口。
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Rc::from_raw(state));
                DestroyWindow(hwnd);
            }
            return Err(e);
        }
    };
    // SAFETY: state 刚由 Rc::into_raw 得到，仍然有效。
    unsafe { &*state }.sink.replace(Some(sink.clone()));
    Ok(Box::new(WinCanvas {
        hwnd,
        state,
        shared,
        sink: Some(SharedSink(sink)),
        size: ((0, 0), 1.0),
    }))
}

impl Drop for WinCanvas {
    fn drop(&mut self) {
        // 顺序：窗口过程看不到状态 → 释放两份 sink 引用（surface 随之释放）→ 释放状态 → 销毁窗口
        // （nsh 从不销毁它）。正在处理消息的窗口过程自己还持有一份状态引用，见 `state()`。
        // SAFETY: self.state 来自 Rc::into_raw，只在这里还原一次。
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            (*self.state).sink.borrow_mut().take();
            self.sink.take();
            drop(Rc::from_raw(self.state));
            DestroyWindow(self.hwnd);
        }
    }
}

const CF_UNICODETEXT: u32 = 13;

/// 打开着的剪贴板；丢弃时关上。
struct Clipboard;

impl Clipboard {
    /// 别的程序（剪贴板管理器）常常短暂占着它：隔一会儿再试几次。
    fn open(hwnd: HWND) -> Option<Clipboard> {
        for _ in 0..5 {
            // SAFETY: 本线程的窗口。
            if unsafe { OpenClipboard(hwnd) } != 0 {
                return Some(Clipboard);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        log::warn!("clipboard is held by another program");
        None
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: `open` 成功过。
        unsafe { CloseClipboard() };
    }
}

fn clipboard_text(hwnd: HWND) -> Option<String> {
    let _open = Clipboard::open(hwnd)?;
    // SAFETY: 数据的句柄归剪贴板所有，只在关上之前、锁着的时候读；长度以内存块的大小为限，
    // 不依赖对方写了结尾的 0。
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return None;
        }
        let data = GlobalLock(handle).cast::<u16>();
        if data.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(data, GlobalSize(handle) / 2);
        let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..end]);
        GlobalUnlock(handle);
        Some(text)
    }
}

/// 换行写成 CRLF（Windows 程序的约定）。
fn set_clipboard_text(hwnd: HWND, text: &str) {
    let units: Vec<u16> = text
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain([0])
        .collect();
    let Some(_open) = Clipboard::open(hwnd) else {
        return;
    };
    // SAFETY: 内存块正好这么大，锁着的时候写满；交给剪贴板成功后归它所有，失败时自己释放。
    unsafe {
        let handle = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
        if handle.is_null() {
            return;
        }
        let data = GlobalLock(handle).cast::<u16>();
        if data.is_null() {
            GlobalFree(handle);
            return;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
        GlobalUnlock(handle);
        if EmptyClipboard() == 0 || SetClipboardData(CF_UNICODETEXT, handle).is_null() {
            GlobalFree(handle);
            log::warn!("cannot write the clipboard");
        }
    }
}

impl CanvasHost for WinCanvas {
    fn set_size(&mut self, size_px: (u32, u32), scale: f64) {
        self.size = (size_px, scale);
    }

    fn frame_sink(&mut self) -> &mut dyn FrameSink {
        self.sink.as_mut().expect("sink lives until drop")
    }

    fn set_input_handler(&mut self, h: Box<dyn InputHandler>) {
        self.shared.borrow_mut().handler = Some(h);
    }

    fn set_ime_cursor_rect(&mut self, rect: RectPx) {
        self.shared.borrow_mut().ime_rect = rect;
    }

    fn set_accessible_text(&mut self, _text: AccessibleSnapshot) {}

    fn request_focus(&mut self) {
        // SAFETY: 本线程的窗口。
        unsafe { SetFocus(self.hwnd) };
    }

    fn read_clipboard(&self, done: Box<dyn FnOnce(String)>) {
        if let Some(text) = clipboard_text(self.hwnd) {
            done(text);
        }
    }

    fn write_clipboard(&self, text: &str) {
        set_clipboard_text(self.hwnd, text);
    }

    fn set_link_pointer(&mut self, on: bool) {
        self.shared.borrow_mut().link = on;
        // SAFETY: 系统自带的指针。
        unsafe {
            SetCursor(LoadCursorW(
                null_mut(),
                if on { IDC_HAND } else { IDC_ARROW },
            ))
        };
    }

    /// 在另一个线程上：`ShellExecuteW` 可能弹出系统对话框、自己跑消息循环，这时外壳的画布表还借着，
    /// 再进来一条重画消息就会重复借用。
    fn open_url(&self, uri: &str) {
        let (verb, uri) = (wide("open"), wide(uri));
        std::thread::spawn(move || {
            // SAFETY: 这个线程只用来打开一次；两个字符串都以 0 结尾、活到调用结束。
            unsafe {
                CoInitializeEx(
                    null(),
                    (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
                );
                let mut info = SHELLEXECUTEINFOW {
                    cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                    // 等它真的交出去再返回：这个线程马上就结束了，也不替它跑消息循环。
                    fMask: SEE_MASK_NOASYNC,
                    lpVerb: verb.as_ptr(),
                    lpFile: uri.as_ptr(),
                    nShow: SW_SHOWNORMAL,
                    ..Default::default()
                };
                if ShellExecuteExW(&mut info) == 0 {
                    log::warn!("cannot open the link: {}", std::io::Error::last_os_error());
                }
                CoUninitialize();
            }
        });
    }

    /// `path` 是 `/C:/…` 的样子。不是盘符开头的不理。
    fn reveal(&self, path: &str) {
        use std::os::windows::process::CommandExt;
        let path = path.trim_start_matches('/').replace('/', "\\");
        let drive = path.as_bytes().get(1) == Some(&b':');
        if !drive || path.contains('"') {
            return;
        }
        let arg = format!("/select,\"{path}\"");
        if let Err(e) = std::process::Command::new("explorer.exe")
            .raw_arg(arg)
            .spawn()
        {
            log::warn!("cannot show the file: {e}");
        }
    }

    fn raw_shortcut_fallback(&mut self, cb: ShortcutFallback) {
        self.shared.borrow_mut().fallback = Some(cb);
    }

    fn has_focus(&self) -> bool {
        // SAFETY: 读本线程的焦点窗口。
        unsafe { GetFocus() == self.hwnd }
    }

    fn native_view(&self) -> NativeView {
        NativeView::Win32(NonZeroIsize::new(self.hwnd as isize).expect("live window"))
    }
}

#[cfg(test)]
mod tests {
    use super::char_message_text;

    #[test]
    fn printable_units_are_text_and_controls_are_not() {
        assert_eq!(char_message_text(u32::from('a')).as_deref(), Some("a"));
        assert_eq!(char_message_text(0x4E2D).as_deref(), Some("中"));
        assert_eq!(char_message_text(0x0D), None);
        assert_eq!(char_message_text(0x03), None);
    }

    #[test]
    fn a_surrogate_half_counts_as_text() {
        // emoji 等 BMP 之外的字符分两条 WM_CHAR 送来：前半也要让按键走文字路径，
        // 由 handle_char 把两半拼起来，而不是被当成「没有文字」丢掉。
        assert!(char_message_text(0xD83D).is_some());
        assert!(char_message_text(0xDE00).is_some());
    }
}
