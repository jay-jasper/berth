//! 窗口用的设置：配置文件（`berth_client::config`）加上平台的默认字体、内置主题。

use std::path::PathBuf;
use std::time::SystemTime;

use berth_client::config::{Config, FONT_SIZES, ProgramWrite, load};
use berth_render::palette::Theme;
use berth_ui_model::model::{AppModel, ProgramClipboard};

pub struct Settings {
    path: Option<PathBuf>,
    /// 上次读的时候文件的修改时间与大小；None = 没有这个文件。
    stamp: Option<(SystemTime, u64)>,
    config: Config,
    /// 依次尝试的字体：用户写的在前，平台默认的在后（写错了名字也有字可画）。
    pub families: Vec<String>,
    pub theme: Theme,
}

impl Settings {
    pub fn new(path: Option<PathBuf>) -> Settings {
        Settings {
            path,
            stamp: None,
            config: Config::default(),
            families: default_families(),
            theme: Theme::default(),
        }
    }

    fn stat(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(self.path.as_ref()?).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    pub fn changed(&self) -> bool {
        self.stat() != self.stamp
    }

    /// 重读。有问题时返回一句给用户看的话。
    pub fn reload(&mut self) -> Option<String> {
        // 先记时间再读：读的同时又被改了的话，下次还会看出来。
        self.stamp = self.stat();
        let (config, warnings) = match &self.path {
            Some(path) => load(path),
            None => Default::default(),
        };
        self.theme = theme(&config);
        self.families = config.font_family.clone();
        self.families.extend(default_families());
        self.config = config;
        for w in &warnings {
            log::warn!("config: {w}");
        }
        let more = match warnings.len() {
            0 => return None,
            1 => String::new(),
            n => format!("（共 {n} 处）"),
        };
        Some(format!("配置：{}{more}", warnings[0]))
    }

    /// 字号：设置里的加上这个窗口的增量。
    pub fn size(&self, zoom: f32) -> f32 {
        (self.config.font_size + zoom).clamp(*FONT_SIZES.start(), *FONT_SIZES.end())
    }

    pub fn apply(&self, model: &mut AppModel) {
        let rgb = |c: [u8; 4]| u32::from_be_bytes([0, c[0], c[1], c[2]]);
        let t = &self.theme;
        model.set_theme(rgb(t.fg), rgb(t.bg), rgb(t.cursor));
        model.set_word_chars(&self.config.word_chars);
        model.set_copy_on_select(self.config.copy_on_select);
        model.set_program_clipboard(match self.config.program_write {
            ProgramWrite::Allow => ProgramClipboard::Allow,
            ProgramWrite::Ask => ProgramClipboard::Ask,
            ProgramWrite::Deny => ProgramClipboard::Deny,
        });
    }
}

fn default_families() -> Vec<String> {
    crate::fonts::default_families()
}

fn theme(c: &Config) -> Theme {
    let palette = (0..).zip(c.palette.iter().copied());
    let mut t = Theme::default().overridden(c.foreground, c.background, c.cursor, palette);
    if let Some(v) = c.selection {
        let [_, r, g, b] = v.to_be_bytes();
        t.selection = [r, g, b, 255];
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_reread_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("berth-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        let mut s = Settings::new(Some(file.clone()));
        assert!(!s.changed());
        assert_eq!((s.reload(), s.size(0.0)), (None, 14.0));
        std::fs::write(
            &file,
            "[font]\nfamily = 'Mine'\nsize = 20\n[colors]\nbackground = '#102030'\nselection = '#010203'\npalette = ['#0a0b0c']",
        )
        .unwrap();
        assert!(s.changed());
        assert_eq!(s.reload(), None);
        assert!(!s.changed());
        assert_eq!(s.families[0], "Mine");
        assert!(s.families.len() > 1, "platform fonts come after");
        assert_eq!(s.theme.bg, [0x10, 0x20, 0x30, 255]);
        assert_eq!(s.theme.selection, [1, 2, 3, 255]);
        assert_eq!(s.theme.ansi[0], [10, 11, 12, 255]);
        assert_eq!(s.theme.fg, Theme::default().fg);
        // 字号夹在范围里。
        assert_eq!(
            (s.size(3.0), s.size(500.0), s.size(-500.0)),
            (23.0, 72.0, 6.0)
        );
        std::fs::write(&file, "[font]\nsize = 1\nx = 2").unwrap();
        let said = s.reload().unwrap();
        assert!(
            said.starts_with("配置：font.") && said.ends_with("（共 2 处）"),
            "{said}"
        );
        assert_eq!(s.size(0.0), 14.0);
        // 删掉文件：回到默认。
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(s.changed());
        s.reload();
        assert_eq!(s.theme, Theme::default());
    }
}
