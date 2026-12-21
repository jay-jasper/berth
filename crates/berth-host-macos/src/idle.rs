//! 人在不在：键盘、鼠标多久没动过。

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
}

/// 整台机器上次有键盘、鼠标、触控板动静到现在多久。不要任何权限，只有时长、没有内容。
pub fn idle() -> std::time::Duration {
    // kCGEventSourceStateHIDSystemState、kCGAnyInputEventType。
    const HID: i32 = 1;
    const ANY: u32 = u32::MAX;
    // SAFETY: 两个参数都是值，函数没有别的前提。
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(HID, ANY) };
    std::time::Duration::try_from_secs_f64(secs).unwrap_or_default()
}
