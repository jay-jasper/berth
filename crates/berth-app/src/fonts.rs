//! 按平台选字体后端。

use berth_render::font::{FontBackend, FontError};

fn families(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[cfg(target_os = "macos")]
pub fn platform_fonts() -> Result<(Box<dyn FontBackend>, Vec<String>), FontError> {
    use berth_font_coretext::{CoreTextFonts, DEFAULT_FAMILIES};
    Ok((Box::new(CoreTextFonts::new()), families(DEFAULT_FAMILIES)))
}

#[cfg(target_os = "windows")]
pub fn platform_fonts() -> Result<(Box<dyn FontBackend>, Vec<String>), FontError> {
    use berth_font_directwrite::{DEFAULT_FAMILIES, DirectWriteFonts};
    Ok((
        Box::new(DirectWriteFonts::new()?),
        families(DEFAULT_FAMILIES),
    ))
}

#[cfg(target_os = "linux")]
pub fn platform_fonts() -> Result<(Box<dyn FontBackend>, Vec<String>), FontError> {
    use berth_font_fontconfig::{DEFAULT_FAMILIES, FontconfigFonts};
    Ok((
        Box::new(FontconfigFonts::new()?),
        families(DEFAULT_FAMILIES),
    ))
}
