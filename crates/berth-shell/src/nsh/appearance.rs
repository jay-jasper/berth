//! 界面的外观（主题令牌与造型）：app 下发（`set_appearance`），nsh 的视图用 `tok` 取颜色。
//! 取色时读一个信号：用到它的视图在换主题时自动重建。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use nsh_core::color::Rgba;
use nsh_core::prelude::*;

/// 一个窗口的外观（spec §5）：界面令牌（0xRRGGBBAA）、造型、窗口背景、深浅。
#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    pub ui: BTreeMap<&'static str, u32>,
    pub form: berth_theme::Form,
    pub backdrop: berth_theme::Backdrop,
    pub dark: bool,
    /// 用的是「系统」主题：侧栏透出系统材质（原生的样子）；别的主题各块面板用主题自己的颜色。
    pub system: bool,
    /// 终端的背景色（0xRRGGBB，含 `[colors]` 改过的）：画布四周留白用它，看起来是一块。
    pub term_bg: u32,
    /// 平铺背景图的原尺寸（像素）；读不出来是 `None`（按原尺寸居中画一张）。由界面读好填上。
    pub tile: Option<(u32, u32)>,
}

impl Appearance {
    /// 从推导好的主题来。
    pub fn of(r: &berth_theme::Resolved) -> Appearance {
        // 窗口半透明：面板、侧栏的底色乘上不透明度，窗口底色不画（只一层透明，不叠几层）；弹层、按钮的不变。
        let op = r.form.window_opacity.clamp(0.0, 1.0);
        // 风格的透明面（水墨）：侧栏、内容区乘上它，底下的背景层透上来。
        let surface = r.form.surface_opacity.clamp(0.0, 1.0);
        let mut ui: BTreeMap<&'static str, u32> = r
            .tokens
            .ui
            .iter()
            .map(|(k, c)| {
                let a = match *k {
                    "bg.window" if op < 1.0 => 0,
                    "bg.panel" | "bg.sidebar" if op < 1.0 || surface < 1.0 => {
                        (f32::from(c.a) * op * surface).round() as u32
                    }
                    _ => u32::from(c.a),
                };
                (*k, (c.u32() << 8) | a)
            })
            .collect();
        // 侧栏任务行的六种颜色（界面重做 spec §5.1）：取终端的蓝、品红、绿、青、黄、红，跟着配色走。
        for (key, i) in ROW_COLORS.iter().zip([4usize, 5, 2, 6, 3, 1]) {
            ui.insert(key, (r.tokens.term.ansi[i].u32() << 8) | 0xff);
        }
        Appearance {
            ui,
            form: r.form.clone(),
            backdrop: r.theme.backdrop.clone(),
            dark: r.tokens.appearance == berth_theme::Appearance::Dark,
            system: r.theme.name == berth_theme::SYSTEM_THEME.0,
            term_bg: r.tokens.term.background.u32(),
            tile: None,
        }
    }
}

/// 侧栏任务行颜色的令牌名。
pub(super) const ROW_COLORS: [&str; 6] = ["row.0", "row.1", "row.2", "row.3", "row.4", "row.5"];

static APPEARANCE: Mutex<Option<Arc<Appearance>>> = Mutex::new(None);

thread_local! {
    static SIGNAL: RefCell<Option<Signal<Arc<Appearance>>>> = const { RefCell::new(None) };
}

/// 任意线程调用：换外观并重画。
pub fn set_appearance(a: Appearance) {
    let next = Arc::new(a);
    let mut cur = APPEARANCE.lock().expect("appearance lock");
    if cur.as_deref() == Some(&*next) {
        return;
    }
    *cur = Some(next);
    drop(cur);
    super::wake_engine();
}

/// 现在的外观；app 还没下发时用默认主题（暮色 × 平铺）。
pub(super) fn current() -> Arc<Appearance> {
    if let Some(a) = APPEARANCE.lock().expect("appearance lock").clone() {
        return a;
    }
    let (r, _) = berth_theme::resolve(
        &berth_theme::AppearanceConfig::default(),
        None,
        berth_theme::Os::current(),
    );
    Arc::new(Appearance::of(&r))
}

/// engine 线程上：根视图建好信号后交给这里。
pub(super) fn install(s: Signal<Arc<Appearance>>) {
    SIGNAL.with(|c| *c.borrow_mut() = Some(s));
}

/// 读外观（在 dynamic 里读会订阅它）。
pub(super) fn look() -> Arc<Appearance> {
    SIGNAL
        .with(|c| c.borrow().as_ref().map(|s| s.get()))
        .unwrap_or_else(current)
}

fn packed(name: &str) -> u32 {
    let a = look();
    match a.ui.get(name) {
        Some(v) => *v,
        None => {
            debug_assert!(false, "unknown token {name}");
            a.ui.get("fg.primary").copied().unwrap_or(0x000000ff)
        }
    }
}

/// 动不动：外观里开着动效，并且系统没开「减少动态效果」（原生风格 spec §2）。
pub(super) fn motion_on() -> bool {
    motion(
        look().form.motion,
        super::REDUCE_MOTION.load(std::sync::atomic::Ordering::Relaxed),
    )
}

fn motion(enabled: bool, reduce: bool) -> bool {
    enabled && !reduce
}

#[cfg(test)]
mod motion_tests {
    /// 外观开关与系统的「减少动态效果」：两边都同意才动。
    #[test]
    fn motion_needs_both() {
        assert!(super::motion(true, false));
        assert!(!super::motion(true, true));
        assert!(!super::motion(false, false));
        assert!(!super::motion(false, true));
    }
}

/// 这个平台的界面数值（原生风格 spec §1）。
pub(super) fn metrics() -> berth_theme::Metrics {
    berth_theme::metrics::for_form(berth_theme::Os::current(), &look().form)
}

/// 正文字号：外观里的界面字号（默认是平台的正文字号）。
pub(super) fn fs_body() -> f32 {
    look().form.ui_font_size
}

/// 小字：比正文小平台规定的那么多。
pub(super) fn fs_small() -> f32 {
    let m = metrics();
    (fs_body() - (m.body - m.small)).max(9.0)
}

/// 说明（最小的一级）。
pub(super) fn fs_caption() -> f32 {
    let m = metrics();
    (fs_body() - (m.body - m.caption)).max(9.0)
}

/// 一个令牌的颜色。
pub(super) fn tok(name: &str) -> Rgba {
    rgba(packed(name))
}

/// 一个令牌的颜色，透明度乘上 `k`（侧栏透出系统材质）。
pub(super) fn tok_alpha(name: &str, k: f32) -> Rgba {
    let p = packed(name);
    let a = ((p & 0xff) as f32 * k.clamp(0.0, 1.0)).round() as u32;
    rgba((p & !0xff) | a)
}

/// 用不用系统材质（界面重做 spec §5.8）：风格要（玻璃）、平铺的造型、平台有（macOS 毛玻璃、Windows 11 Mica；
/// Linux 上 nsh 没有）。任何配色都行：侧栏在毛玻璃上盖一层配色自己的侧栏色（`tint_alpha`），
/// 所以是「那个配色的毛玻璃」，不会一块灰的挨着一块米色。
pub(super) fn material() -> bool {
    material_for(&look().form, platform_material())
}

/// 平台有没有窗口材质：macOS 毛玻璃；Windows 11（build 22000 起）才有 Mica，Windows 10 上没有，
/// 侧栏照半透明画会盖在普通的窗口底色上，所以当没有。
fn platform_material() -> bool {
    #[cfg(windows)]
    {
        windows_build() >= 22000
    }
    #[cfg(not(windows))]
    {
        cfg!(target_os = "macos")
    }
}

/// Windows 的 build 号（读注册表的 CurrentBuildNumber；读不到是 0）。只读一次。
#[cfg(windows)]
fn windows_build() -> u32 {
    use std::sync::OnceLock;
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        use windows_sys::Win32::System::Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
        };
        let key: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0"
            .encode_utf16()
            .collect();
        let name: Vec<u16> = "CurrentBuildNumber\0".encode_utf16().collect();
        let mut buf = [0u16; 32];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: 两个名字以 0 结尾；缓冲区与长度对得上。
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if rc != 0 {
            return 0;
        }
        let n = (len as usize / 2).min(buf.len());
        String::from_utf16_lossy(&buf[..n])
            .trim_matches('\0')
            .trim()
            .parse()
            .unwrap_or(0)
    })
}

pub(super) fn material_for(form: &berth_theme::Form, platform_has_it: bool) -> bool {
    platform_has_it && form.material && form.panels == berth_theme::form::Panels::Flat
}

/// 毛玻璃上盖的配色那一层有多不透明：深色盖得多一点（深色的毛玻璃本来就灰）。
pub(super) fn tint_alpha(dark: bool) -> f32 {
    if dark { 0.72 } else { 0.6 }
}

/// 终端背景色。
pub(super) fn term_bg() -> Rgba {
    // 窗口半透明时终端（与四周留白）不垫底色，透出下面半透明的面板。
    let a = look();
    let alpha = match (a.form.window_opacity < 1.0, a.form.surface_opacity < 1.0) {
        (true, _) => 0,
        // 透明面：终端也透一点，和内容区一样深浅。
        (false, true) => (a.form.surface_opacity.clamp(0.0, 1.0) * 255.0).round() as u32,
        (false, false) => 0xff,
    };
    rgba((a.term_bg << 8) | alpha)
}

/// 一个令牌的颜色写成类名里用的 `#rrggbb`。
pub(super) fn hex(name: &str) -> String {
    format!("#{:06x}", packed(name) >> 8)
}

#[cfg(test)]
mod tests {
    /// 界面重做：毛玻璃跟着风格走，不再只限「系统」配色（配色在上面染一层）。
    #[test]
    fn material_follows_the_style() {
        let glass = berth_theme::form::glass();
        assert!(super::material_for(&glass, true));
        assert!(!super::material_for(&glass, false));
        let mut sharp = glass.clone();
        sharp.material = false;
        assert!(!super::material_for(&sharp, true));
        let mut floating = glass;
        floating.panels = berth_theme::form::Panels::Floating;
        assert!(!super::material_for(&floating, true));
        assert!(super::tint_alpha(true) > super::tint_alpha(false));
    }

    #[test]
    fn every_token_used_in_nsh_exists() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/nsh");
        let mut used = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let text = std::fs::read_to_string(e.path()).unwrap();
            for call in ["tok(\"", "hex(\""] {
                for (i, _) in text.match_indices(call) {
                    let rest = &text[i + call.len()..];
                    let name = &rest[..rest.find('"').unwrap()];
                    assert!(
                        berth_theme::UI_TOKENS.contains(&name),
                        "{name} in {:?}",
                        e.path()
                    );
                    used += 1;
                }
            }
        }
        assert!(used > 30, "{used}");
    }
}
