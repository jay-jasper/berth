//! Berth 的主题：配色（主题文件、内置、导入、推导出的令牌）与造型（形状、疏密、标题栏）。
//! 不依赖界面库与渲染器：两边都从这里拿结果（docs/superpowers/specs/2026-12-23-ui-themes-design.md）。

pub mod builtin;
pub mod color;
pub mod derive;
pub mod form;
pub mod import;
pub mod metrics;
pub mod model;
pub mod resolve;
pub mod style;
pub mod wash;

pub use builtin::{DEFAULT_THEME, ICONS, LIQUID_DARK_THEME, LIQUID_THEME, builtins, find_builtin};
pub use color::Rgba;
pub use derive::{TermTokens, Tokens, UI_TOKENS, derive};
pub use form::Form;
pub use metrics::Metrics;
pub use model::{Appearance, Backdrop, Fit, Glow, Seeds, TerminalColors, ThemeFile};
pub use resolve::{
    AppearanceConfig, Os, Resolved, SYSTEM_THEME, SystemLook, default_look, list_themes, resolve,
};
