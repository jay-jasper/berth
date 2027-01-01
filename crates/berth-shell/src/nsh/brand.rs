//! 供应商的标记：带色的圆角方块 + 字母（颜色、字母来自 `berth_client::ai` 目录）。
//! 不用各家的官方标志：2027-01-01 筛查过，几乎都要授权或条款不清（记录见 `icons/brands/SOURCES.md`）。

use nsh_core::prelude::*;

use berth_client::ai::{Class, providers};

/// 目录 id（`claude-code`）或终端里认出的 agent 名（`claude`）→ 颜色、字母。空 = 没有（不是 agent）。
pub fn tile_of(id: &str) -> Option<(u32, char)> {
    if id.is_empty() {
        return None;
    }
    let p = providers().iter().find(|p| p.id == id).or_else(|| {
        providers()
            .iter()
            .find(|p| p.class == Class::Agent && p.exe.contains(&id))
    });
    Some(match p {
        Some(p) => p.tile,
        None => {
            let h = id
                .bytes()
                .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
            const HUES: [u32; 6] = [0x7b61ff, 0xe0306f, 0x2ec4b6, 0xf59f00, 0x3a86ff, 0x8f5bd8];
            let letter = id.chars().next().unwrap_or('?').to_ascii_uppercase();
            (HUES[(h % 6) as usize], letter)
        }
    })
}

/// `size` pt 见方的标记；认不出的 id 也给一个（按名字取色）。
pub fn mark(id: &str, size: f32) -> AnyElement {
    let (color, letter) = tile_of(id).unwrap_or((0x6b7280, '?'));
    view()
        .w(px(size))
        .h(px(size))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px((size * 0.3).round()))
        .bg(rgb(color))
        .child(
            text(letter.to_string())
                .text_size(px((size * 0.55).round()))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(0xffffff)),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_provider_has_a_mark() {
        for p in providers() {
            let (color, letter) = tile_of(p.id).unwrap();
            assert!(color != 0 && letter.is_ascii_alphanumeric(), "{}", p.id);
        }
        // 终端里认出的 agent 名用同一个颜色。
        assert_eq!(tile_of("claude"), tile_of("claude-code"));
        assert_eq!(tile_of(""), None);
        assert!(tile_of("someagent").is_some());
    }

    #[test]
    fn brand_screening_is_recorded_for_every_provider() {
        let sources = include_str!("../../icons/brands/SOURCES.md");
        for p in providers() {
            assert!(
                sources.contains(&format!("`{}`", p.id)),
                "{} missing in SOURCES.md",
                p.id
            );
        }
    }
}
