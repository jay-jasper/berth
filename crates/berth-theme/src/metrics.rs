//! 各平台的界面数值（原生风格 spec §1）：字号、控件的高度与圆角、侧栏行、图标线宽、标题区。
//! 自己画的界面只从这里取数；平台差异只在这一张表里。

use crate::Os;

/// 输入框聚焦时的样子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusLook {
    /// 外面一圈强调色（macOS、GNOME）。
    Ring,
    /// 底边一道强调色（Windows 11）。
    Underline,
}

/// 选中的样子：分段控件里选中的一段、侧栏里选中的一行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectLook {
    /// 强调色底、白字（macOS 侧栏）。
    Accent,
    /// 浮起的一块（macOS 分段控件）。
    Raised,
    /// 一道强调色条（Windows：侧栏在左边、分段在下面）。
    Bar,
    /// 浅灰底（GNOME）。
    Tint,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// 正文、小字、说明的字号（pt）。
    pub body: f32,
    pub small: f32,
    pub caption: f32,
    pub button_height: f32,
    pub button_radius: f32,
    pub button_pad_x: f32,
    pub input_height: f32,
    pub input_radius: f32,
    pub focus: FocusLook,
    /// 聚焦外圈 / 底边的粗细。
    pub focus_width: f32,
    pub switch_w: f32,
    pub switch_h: f32,
    pub segmented_height: f32,
    pub segmented_radius: f32,
    pub segmented_select: SelectLook,
    /// 侧栏一行（标准疏密）。
    pub sidebar_row: f32,
    pub sidebar_radius: f32,
    pub sidebar_select: SelectLook,
    /// 图标描边的粗细（pt，按画出来的大小算）：macOS 照 SF Symbols 常规字重、Windows 照 Fluent 的细线、GNOME 照 symbolic 图标。
    pub icon_stroke: f32,
    pub icon_size: f32,
    /// 窗口顶上标题区（标签行）的高度。
    pub title_area: f32,
    /// 卡片、分组框、弹出框的圆角。
    pub card_radius: f32,
    /// 鼠标停多久出提示（毫秒）：macOS 约 1 秒，Windows、GNOME 半秒。
    pub tooltip_ms: f64,
    /// 按钮最小宽（0 = 不限）。
    pub button_min_w: f32,
}

/// 弹窗卡片宽（设计基础 spec §1）。
pub const DIALOG_WIDTH: f32 = 400.0;

/// 照风格调过的数值：`Tight` 收紧控件，`pills` 把按钮、输入框、行变成胶囊。其余照平台。
pub fn for_form(os: Os, form: &crate::form::Form) -> Metrics {
    let mut m = for_os(os);
    match form.controls {
        crate::form::Controls::Native => {}
        crate::form::Controls::Tight => {
            m.button_height = 24.0;
            m.button_pad_x = 12.0;
            m.button_min_w = 64.0;
            m.input_height = 28.0;
            m.sidebar_row = 26.0;
        }
        crate::form::Controls::Compact => {
            m.button_height = 22.0;
            m.button_pad_x = 10.0;
            m.button_min_w = 56.0;
            m.input_height = 24.0;
            m.sidebar_row = 22.0;
        }
    }
    // 疏密也管行高、字号：宽松（纸面）行高至少 30，紧凑小一号字。
    match form.density {
        crate::form::Density::Comfortable => m.sidebar_row = m.sidebar_row.max(30.0),
        crate::form::Density::Compact => {
            m.body -= 1.0;
            m.small -= 1.0;
        }
        crate::form::Density::Standard => {}
    }
    if form.pills {
        m.button_radius = m.button_height / 2.0;
        m.input_radius = m.input_height / 2.0;
        m.sidebar_radius = m.sidebar_row / 2.0;
        m.card_radius = 18.0;
    }
    m
}

pub fn for_os(os: Os) -> Metrics {
    match os {
        Os::MacOs => Metrics {
            body: 13.0,
            small: 11.0,
            caption: 10.0,
            button_height: 22.0,
            button_radius: 6.0,
            button_pad_x: 10.0,
            input_height: 22.0,
            input_radius: 5.0,
            focus: FocusLook::Ring,
            focus_width: 3.0,
            switch_w: 32.0,
            switch_h: 18.0,
            segmented_height: 22.0,
            segmented_radius: 6.0,
            segmented_select: SelectLook::Raised,
            sidebar_row: 28.0,
            sidebar_radius: 6.0,
            // 焦点多半在终端里：系统侧栏这时的选中就是灰底（侧栏有焦点时才是强调色）。
            sidebar_select: SelectLook::Tint,
            icon_stroke: 1.2,
            icon_size: 16.0,
            // 窗口布局改版 spec：标题行 40pt（侧栏标题行与内容区顶栏同高）。
            title_area: 40.0,
            card_radius: 10.0,
            tooltip_ms: 1000.0,
            button_min_w: 0.0,
        },
        Os::Windows => Metrics {
            body: 14.0,
            small: 12.0,
            caption: 12.0,
            button_height: 32.0,
            button_radius: 4.0,
            button_pad_x: 12.0,
            input_height: 32.0,
            input_radius: 4.0,
            focus: FocusLook::Underline,
            focus_width: 2.0,
            switch_w: 40.0,
            switch_h: 20.0,
            segmented_height: 32.0,
            segmented_radius: 4.0,
            segmented_select: SelectLook::Bar,
            sidebar_row: 36.0,
            sidebar_radius: 4.0,
            sidebar_select: SelectLook::Bar,
            icon_stroke: 1.0,
            icon_size: 16.0,
            title_area: 32.0,
            card_radius: 8.0,
            tooltip_ms: 500.0,
            button_min_w: 0.0,
        },
        Os::Linux => Metrics {
            body: 14.0,
            small: 12.0,
            caption: 12.0,
            button_height: 34.0,
            button_radius: 6.0,
            button_pad_x: 14.0,
            input_height: 34.0,
            input_radius: 6.0,
            focus: FocusLook::Ring,
            focus_width: 2.0,
            switch_w: 46.0,
            switch_h: 26.0,
            segmented_height: 34.0,
            segmented_radius: 6.0,
            segmented_select: SelectLook::Tint,
            sidebar_row: 36.0,
            sidebar_radius: 6.0,
            sidebar_select: SelectLook::Tint,
            icon_stroke: 1.5,
            icon_size: 16.0,
            title_area: 46.0,
            card_radius: 12.0,
            tooltip_ms: 500.0,
            button_min_w: 0.0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 疏密也管行高和字号：宽松（纸面）行高 30，紧凑小一号字。
    #[test]
    fn density_shapes_rows_and_type() {
        let mut f = crate::form::glass();
        f.controls = crate::form::Controls::Tight;
        f.density = crate::form::Density::Comfortable;
        assert_eq!(for_form(Os::MacOs, &f).sidebar_row, 30.0);
        let mut c = crate::form::glass();
        c.density = crate::form::Density::Compact;
        let m = for_form(Os::MacOs, &c);
        let base = for_os(Os::MacOs);
        assert_eq!((m.body, m.small), (base.body - 1.0, base.small - 1.0));
    }

    #[test]
    fn tight_pills_metrics() {
        let mut f = crate::form::glass();
        f.controls = crate::form::Controls::Tight;
        f.pills = true;
        let m = for_form(Os::MacOs, &f);
        assert_eq!(
            (
                m.button_height,
                m.button_min_w,
                m.button_pad_x,
                m.input_height,
                m.sidebar_row
            ),
            (24.0, 64.0, 12.0, 28.0, 26.0)
        );
        assert_eq!(
            (
                m.button_radius,
                m.input_radius,
                m.sidebar_radius,
                m.card_radius
            ),
            (12.0, 14.0, 13.0, 18.0)
        );
    }

    #[test]
    fn compact_metrics() {
        let mut f = crate::form::glass();
        f.controls = crate::form::Controls::Compact;
        let m = for_form(Os::MacOs, &f);
        assert_eq!(
            (
                m.button_height,
                m.sidebar_row,
                m.input_height,
                m.button_min_w
            ),
            (22.0, 22.0, 24.0, 56.0)
        );
    }

    #[test]
    fn native_form_keeps_os_metrics() {
        let f = crate::form::glass();
        assert_eq!(for_form(Os::MacOs, &f), for_os(Os::MacOs));
    }

    /// 三个平台的表齐全、在合理范围；几个关键数照各平台的规范。
    #[test]
    fn every_platform_has_sane_numbers() {
        for os in [Os::MacOs, Os::Windows, Os::Linux] {
            let m = for_os(os);
            for size in [m.body, m.small, m.caption] {
                assert!((9.0..=16.0).contains(&size), "{os:?} {size}");
            }
            assert!(m.small <= m.body && m.caption <= m.small);
            for h in [
                m.button_height,
                m.input_height,
                m.segmented_height,
                m.switch_h,
            ] {
                assert!((18.0..=40.0).contains(&h), "{os:?} {h}");
            }
            assert!(m.switch_w > m.switch_h);
            assert!(m.sidebar_row >= 24.0 && m.title_area >= m.button_height);
            assert!(m.icon_stroke > 0.0 && m.icon_stroke <= 2.0);
        }
        assert_eq!(for_os(Os::MacOs).button_height, 22.0);
        assert_eq!(for_os(Os::Windows).button_height, 32.0);
        assert_eq!(for_os(Os::Linux).button_height, 34.0);
        assert_eq!(for_os(Os::MacOs).sidebar_select, SelectLook::Tint);
        assert_eq!(for_os(Os::Windows).sidebar_select, SelectLook::Bar);
        assert_eq!(for_os(Os::Windows).focus, FocusLook::Underline);
    }
}
