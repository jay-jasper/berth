//! 程序坞里的图标：换成另一套配色（`[app] icon`）。只在运行时有效，不动安装好的 App（改了会弄坏签名）。

use objc2::AllocAnyThread;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::NSString;

/// 用 `png` 这张图当程序坞图标；读不了返回 false。要在主线程上调用。
pub fn set_dock_icon(png: &std::path::Path) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let path = NSString::from_str(&png.to_string_lossy());
    let Some(image) = NSImage::initWithContentsOfFile(NSImage::alloc(), &path) else {
        return false;
    };
    // SAFETY: 主线程上设置共享应用的图标。
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
    true
}
