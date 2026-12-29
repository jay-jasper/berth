//! 窗口用的设置：配置文件（`berth_client::config`）加上平台的默认字体、内置主题。

use berth_i18n::tr;
use std::path::PathBuf;

use berth_client::config::{Config, DEFAULT_FONT_SIZE, FONT_SIZES, ProgramWrite, parse, read};
use berth_render::palette::Theme;
use berth_ui_model::model::{AppModel, ProgramClipboard};

pub struct Settings {
    path: Option<PathBuf>,
    /// 上次读到的内容；Ok(None) = 没有这个文件。比内容而不比修改时间：有的工具改了内容、时间却不变。
    last: Result<Option<String>, String>,
    /// 上次读时 themes 目录里的主题文件（名字、大小、修改时间）：改了主题文件也要重读。
    themes_seen: Vec<(String, u64, Option<std::time::SystemTime>)>,
    /// 读到过能用的配置。
    config: Option<Config>,
    /// 给用户看的一句话；没有问题时是空的。
    pub problem: String,
    /// 每一条配置警告（侧栏小标的数、点开看的详情）。
    pub warnings: Vec<String>,
    /// 要做的水墨晕染（还没做好的）。
    pub wash_want: Option<crate::backdrop_blur::WashTarget>,
    /// 上一次算外观用的配置（`relook`）。
    last_look: berth_theme::AppearanceConfig,
    /// 依次尝试的字体：用户写的在前，平台默认的在后（写错了名字也有字可画）。
    pub families: Vec<String>,
    pub theme: Theme,
    /// 主题与造型（`[appearance]`）。
    pub appearance: berth_theme::Resolved,
    /// 背景图模糊好的：(原图, 半径, 模糊过的)。和现在的背景对得上才用。
    pub blurred: Option<(PathBuf, f32, PathBuf)>,
    /// 系统的强调色与深浅（界面读到的）：「系统」主题用。
    system: Option<berth_theme::SystemLook>,
}

impl Settings {
    pub fn new(path: Option<PathBuf>) -> Settings {
        Settings {
            path,
            last: Ok(None),
            themes_seen: Vec::new(),
            config: None,
            problem: String::new(),
            wash_want: None,
            last_look: Default::default(),
            warnings: Vec::new(),
            families: default_families(),
            theme: Theme::default(),
            appearance: berth_theme::resolve(&Default::default(), None, berth_theme::Os::current())
                .0,
            blurred: None,
            system: None,
        }
    }

    /// 界面知道的系统外观（外观页「系统」色块用）。
    pub fn system(&self) -> Option<berth_theme::SystemLook> {
        self.system
    }

    /// 系统的外观变了。返回要不要重画（现在用的是「系统」主题才要）。
    pub fn set_system(&mut self, look: berth_theme::SystemLook) -> bool {
        if self.system == Some(look) {
            return false;
        }
        self.system = Some(look);
        let appearance = self.config().appearance;
        let follows = follows_system(&appearance, self.themes_dir().as_deref());
        if follows {
            let _ = self.set_look(&appearance);
        }
        follows
    }

    fn file(&self) -> Result<Option<String>, String> {
        self.path.as_deref().map_or(Ok(None), read)
    }

    pub fn changed(&self) -> bool {
        self.file() != self.last || self.themes_signature() != self.themes_seen
    }

    /// themes 目录里的 .toml：(名字, 大小, 修改时间)，按名字排。
    pub fn themes_signature(&self) -> Vec<(String, u64, Option<std::time::SystemTime>)> {
        let Some(Ok(entries)) = self.themes_dir().map(std::fs::read_dir) else {
            return Vec::new();
        };
        let mut out: Vec<_> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
            .filter_map(|e| {
                // 跟着链接看真正的文件（读主题时也是）。
                let m = std::fs::metadata(e.path()).ok()?;
                Some((
                    e.file_name().to_string_lossy().into_owned(),
                    m.len(),
                    m.modified().ok(),
                ))
            })
            .collect();
        out.sort();
        out
    }

    /// 重读。文件用不了（读不了、语法错误）时接着用上次的；从来没有读到过能用的，用谨慎的默认值。
    pub fn reload(&mut self) {
        self.last = self.file();
        self.themes_seen = self.themes_signature();
        let (config, warnings) = match &self.last {
            Ok(Some(text)) => parse(text),
            Ok(None) => (Some(Config::default()), Vec::new()),
            Err(why) => (None, vec![why.clone()]),
        };
        if config.is_some() {
            self.config = config;
        }
        let config = self.config();
        // 界面语言跟着设置走（改了设置，下一次画的时候就是新的）。
        berth_i18n::configure(&config.language);
        // 「系统」主题：界面还没报来系统的外观（刚启动）时先问一下系统是深色还是浅色，免得先闪一下浅色。
        if self.system.is_none() && follows_system(&config.appearance, self.themes_dir().as_deref())
        {
            self.system = initial_system();
        }
        let look = self.set_look(&config.appearance);
        let warnings: Vec<String> = warnings.into_iter().chain(look).collect();
        self.families = config.font_family.clone();
        self.families.extend(default_families());
        for w in &warnings {
            log::warn!("config: {w}");
        }
        self.warnings = warnings.clone();
        self.problem = match &warnings[..] {
            [] => String::new(),
            [one] => tr!("配置：{one}", one = one),
            [first, ..] => tr!(
                "配置：{first}（共 {warnings_len} 处）",
                first = first,
                warnings_len = warnings.len()
            ),
        };
    }

    /// 主题文件的目录（配置文件旁边的 themes/）。
    pub fn themes_dir(&self) -> Option<PathBuf> {
        self.path
            .as_deref()
            .and_then(|p| p.parent())
            .map(|d| d.join("themes"))
    }

    /// 按这份外观算主题与终端颜色（`[colors]` 照旧盖在上面），返回警告。
    fn set_look(&mut self, appearance: &berth_theme::AppearanceConfig) -> Vec<String> {
        let mut appearance = appearance.clone();
        appearance.system = self.system;
        let (resolved, warnings) = berth_theme::resolve(
            &appearance,
            self.themes_dir().as_deref(),
            berth_theme::Os::current(),
        );
        let mut resolved = resolved;
        // 风格的背景（晕染、图片……）换进主题的背景层：画背景、模糊背景图都照它。
        // 测试里不碰真的数据目录。
        let cache = match cfg!(test) {
            true => std::env::temp_dir().join(format!("berth-test-cache-{}", std::process::id())),
            false => berth_client::paths::Paths::from_env()
                .data_dir
                .join("cache"),
        };
        resolved.theme.backdrop = crate::backdrop_blur::style_backdrop(&resolved, &cache);
        // 要水墨晕染、还没做好：记下来，app 在后台做。
        self.wash_want = (resolved.form.background == berth_theme::form::Background::Wash)
            .then(|| crate::backdrop_blur::wash_target(&resolved, &cache))
            .filter(|t| !t.path.is_file());
        self.last_look = appearance.clone();
        self.theme = theme(&self.config(), &resolved.tokens.term);
        // 窗口半透明：终端不清成实色，透出下面半透明的面板（只这一层带透明度，不叠几层）。格子自己的底色不变。
        // 风格的透明面（水墨）：终端也透一点，透出底下的晕染。
        self.theme.clear_alpha = match (
            resolved.form.window_opacity < 1.0,
            resolved.form.surface_opacity < 1.0,
        ) {
            (true, _) => 0,
            (false, true) => (resolved.form.surface_opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            (false, false) => 255,
        };
        self.appearance = resolved;
        warnings
    }

    /// 照上一次的外观再算一遍（后台做好的水墨晕染换上）。
    pub fn relook(&mut self) {
        let last = self.last_look.clone();
        let _ = self.set_look(&last);
    }

    /// 外观页的预览：照草稿算，不写文件（调用方再 `apply`、重画）。
    pub fn preview(&mut self, draft: &berth_theme::AppearanceConfig) {
        let _ = self.set_look(draft);
    }

    /// 回到配置文件里的外观（外观页取消时）。
    pub fn restore(&mut self) {
        let appearance = self.config().appearance;
        let _ = self.set_look(&appearance);
    }

    /// 配置里的远端（S6e）。
    pub fn remotes(&self) -> Vec<berth_client::config::Remote> {
        self.config().remotes
    }

    /// 程序坞里用哪一套图标；空 = 自带的。
    pub fn app_icon(&self) -> String {
        self.config().app_icon
    }

    /// 要不要每天查一次新版本。
    pub fn update_check(&self) -> bool {
        self.config().update_check
    }

    /// 配置文件在哪（设置窗口写它）。
    pub fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    pub fn config(&self) -> Config {
        self.config.clone().unwrap_or_else(Config::cautious)
    }

    /// 用不用现代输入框。
    pub fn input_editor(&self) -> bool {
        self.config.as_ref().is_none_or(|c| c.input_editor)
    }

    /// 画不画命令块（每一帧都问：不复制整份配置）。
    pub fn blocks(&self) -> bool {
        self.config.as_ref().is_none_or(|c| c.blocks)
    }

    /// 字号：设置里的加上这个窗口的增量。
    pub fn size(&self, zoom: f32) -> f32 {
        let size = self
            .config
            .as_ref()
            .map_or(DEFAULT_FONT_SIZE, |c| c.font_size);
        (size + zoom).clamp(*FONT_SIZES.start(), *FONT_SIZES.end())
    }

    pub fn apply(&self, model: &mut AppModel) {
        let rgb = |c: [u8; 4]| u32::from_be_bytes([0, c[0], c[1], c[2]]);
        let (t, config) = (&self.theme, self.config());
        model.set_theme(rgb(t.fg), rgb(t.bg), rgb(t.cursor));
        let mut look = berth_shell::nsh::Appearance::of(&self.appearance);
        look.term_bg = rgb(t.bg);
        // 平铺要知道一格多大（按原图：模糊过的可能缩小了）。
        // shortcut: 每次套用设置都读一次文件（壁纸几 MB）；套用很少发生，慢了再按路径缓存。
        if let berth_theme::Backdrop::Image {
            path,
            fit: berth_theme::Fit::Tile,
            ..
        } = &look.backdrop
        {
            look.tile = crate::backdrop_blur::size(path);
        }
        // 背景图要模糊：模糊好的才换上（没好之前先用原图，`App::blur_backdrop` 在后台做）。
        if let berth_theme::Backdrop::Image { path, blur, .. } = &mut look.backdrop
            && let Some((src, r, out)) = &self.blurred
            && src == path
            && r == blur
        {
            *path = out.clone();
        }
        berth_shell::nsh::set_appearance(look);
        model.set_word_chars(&config.word_chars);
        model.set_copy_on_select(config.copy_on_select);
        model.set_program_clipboard(match config.program_write {
            ProgramWrite::Allow => ProgramClipboard::Allow,
            ProgramWrite::Ask => ProgramClipboard::Ask,
            ProgramWrite::Deny => ProgramClipboard::Deny,
        });
    }
}

fn default_families() -> Vec<String> {
    crate::fonts::default_families()
}

/// 主题推出的终端颜色。
fn term_theme(t: &berth_theme::TermTokens) -> Theme {
    let px = |c: berth_theme::Rgba| [c.r, c.g, c.b, 255];
    Theme {
        fg: px(t.foreground),
        bg: px(t.background),
        cursor: px(t.cursor),
        selection: px(t.selection),
        ansi: t.ansi.map(px),
        extra: Vec::new(),
        clear_alpha: 255,
    }
}

/// 主题的终端颜色，再套上 `[colors]`（写了的优先）。
fn theme(c: &Config, term: &berth_theme::TermTokens) -> Theme {
    let palette = (0..).zip(c.palette.iter().copied());
    let mut t = term_theme(term).overridden(c.foreground, c.background, c.cursor, palette);
    if let Some(v) = c.selection {
        let [_, r, g, b] = v.to_be_bytes();
        t.selection = [r, g, b, 255];
    }
    t
}

/// 外观跟着系统深浅走：用的是「系统」主题，或者什么都没选（默认的水滴，深色时换成系统深色）。
fn follows_system(a: &berth_theme::AppearanceConfig, dir: Option<&std::path::Path>) -> bool {
    let explicit = a.theme.as_deref().is_some_and(|t| {
        t == berth_theme::SYSTEM_THEME.0 || t.eq_ignore_ascii_case(berth_theme::SYSTEM_THEME.1)
    });
    // 没写主题、风格配的就是「系统」（玻璃）。
    let style_pair = a.theme.is_none()
        && a.style
            .as_deref()
            .or(a.form.as_deref())
            .and_then(|n| berth_theme::style::find_style(n, dir))
            .is_some_and(|s| {
                s.theme.is_none() && s.pairs_with.as_deref() == Some(berth_theme::SYSTEM_THEME.0)
            });
    explicit || style_pair || berth_theme::default_look(a, dir)
}

/// 启动时问一下系统是不是深色（强调色等界面报来）：macOS 的 `AppleInterfaceStyle`、Windows 的
/// `AppsUseLightTheme`、GNOME 的 `color-scheme`。问不到就当浅色。
fn initial_system() -> Option<berth_theme::SystemLook> {
    let out = |program: &str, args: &[&str]| {
        let mut cmd = std::process::Command::new(program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // 从窗口程序起命令行程序：不弹控制台窗口。
            cmd.creation_flags(0x0800_0000);
        }
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let dark = if cfg!(target_os = "macos") {
        out("defaults", &["read", "-g", "AppleInterfaceStyle"]).trim() == "Dark"
    } else if cfg!(windows) {
        out(
            "reg",
            &[
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "/v",
                "AppsUseLightTheme",
            ],
        )
        .contains("0x0")
    } else {
        out(
            "gsettings",
            &["get", "org.gnome.desktop.interface", "color-scheme"],
        )
        .contains("dark")
    };
    Some(berth_theme::SystemLook { accent: None, dark })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 默认主题（暮色）推出来的终端颜色。
    fn default_theme() -> Theme {
        let (r, _) = berth_theme::resolve(&Default::default(), None, berth_theme::Os::current());
        term_theme(&r.tokens.term)
    }

    fn with(text: &str) -> Settings {
        // 每个测试自己的目录（并行跑的测试按长度起名会撞上）。
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("berth-look-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        std::fs::write(&file, text).unwrap();
        let mut s = Settings::new(Some(file));
        // 不跟着跑测试这台机器的深浅色走：从浅色开始。
        s.set_system(berth_theme::SystemLook::default());
        s.reload();
        let _ = std::fs::remove_dir_all(&dir);
        s
    }

    /// 什么都没选的默认外观也跟着系统深浅走（设计基础 spec §2：深色时只换形状）。
    #[test]
    fn default_look_follows_system_dark() {
        let mut s = with("");
        let dark = berth_theme::SystemLook {
            dark: true,
            ..Default::default()
        };
        assert!(s.set_system(dark));
        assert_eq!(s.appearance.theme.name, berth_theme::LIQUID_DARK_THEME);
        assert!(s.appearance.form.pills);
    }

    /// 「玻璃」配的是「系统」：启动时就先问系统深浅（不先闪一下浅色）。
    #[test]
    fn glass_style_asks_system_at_start() {
        let s = with("[appearance]\nstyle = \"玻璃\"\n");
        assert!(s.system.is_some());
    }

    /// 「玻璃」配的是「系统」主题：没写主题时也跟着系统深浅走。
    #[test]
    fn glass_style_follows_system() {
        let mut s = with("[appearance]\nstyle = \"玻璃\"\n");
        let dark = berth_theme::SystemLook {
            dark: true,
            ..Default::default()
        };
        assert!(s.set_system(dark));
        assert_eq!(s.appearance.theme.name, berth_theme::SYSTEM_THEME.0);
    }

    #[test]
    fn appearance_theme_reaches_the_terminal() {
        let s = with("[appearance]\ntheme = \"纸面\"\n");
        let paper = berth_theme::derive(&berth_theme::find_builtin("纸面").unwrap()).0;
        assert_eq!(s.theme.bg, term_theme(&paper.term).bg);
        assert_ne!(s.theme.bg, default_theme().bg);
        assert_eq!(s.appearance.theme.name, "纸面");
        assert_eq!(s.problem, "");
    }

    #[test]
    fn colors_still_override_the_theme() {
        let s = with("[appearance]\ntheme = \"纸面\"\n[colors]\nbackground = '#102030'\n");
        assert_eq!(s.theme.bg, [0x10, 0x20, 0x30, 255]);
    }

    #[test]
    fn preview_then_restore() {
        let mut s = with("[appearance]\ntheme = \"纸面\"\n");
        let opened = s.appearance.clone();
        let theme = s.theme.clone();
        let draft = berth_theme::AppearanceConfig {
            theme: Some("墨".into()),
            ..Default::default()
        };
        s.preview(&draft);
        assert_eq!(s.appearance.theme.name, "墨");
        assert_ne!(s.theme, theme);
        s.restore();
        assert_eq!(s.appearance, opened);
        assert_eq!(s.theme, theme);
    }

    #[test]
    fn appearance_problems_are_shown() {
        let s = with("[appearance]\ntheme = \"没有\"\nradius = 99\n");
        assert!(s.problem.contains("（共 2 处）"), "{}", s.problem);
    }

    #[test]
    fn the_file_is_reread_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("berth-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        let mut s = Settings::new(Some(file.clone()));
        s.set_system(berth_theme::SystemLook::default());
        assert!(!s.changed());
        s.reload();
        assert_eq!(
            (s.problem.as_str(), s.size(0.0)),
            ("", berth_client::config::DEFAULT_FONT_SIZE)
        );
        std::fs::write(
            &file,
            "[font]\nfamily = 'Mine'\nsize = 20\n[colors]\nbackground = '#102030'\nselection = '#010203'\npalette = ['#0a0b0c']\n[clipboard]\nprogram_write = 'deny'",
        )
        .unwrap();
        assert!(s.changed());
        s.reload();
        assert_eq!(s.problem, "");
        assert!(!s.changed());
        assert_eq!(s.families[0], "Mine");
        assert!(s.families.len() > 1, "platform fonts come after");
        assert_eq!(s.theme.bg, [0x10, 0x20, 0x30, 255]);
        assert_eq!(s.theme.selection, [1, 2, 3, 255]);
        assert_eq!(s.theme.ansi[0], [10, 11, 12, 255]);
        assert_eq!(s.theme.fg, default_theme().fg);
        // 字号夹在范围里。
        assert_eq!(
            (s.size(3.0), s.size(500.0), s.size(-500.0)),
            (23.0, 72.0, 6.0)
        );
        // 改坏了（或者正存到一半）：接着用上次的，禁了的还是禁着。
        std::fs::write(&file, "[clipboard]\nprogram_write = 'deny'\n[font").unwrap();
        s.reload();
        assert!(s.problem.contains("第 3 行"), "{}", s.problem);
        assert_eq!(s.size(0.0), 20.0);
        assert_eq!(s.config().program_write, ProgramWrite::Deny);
        // 一启动就是坏的：谨慎的默认值。
        let mut fresh = Settings::new(Some(file.clone()));
        fresh.reload();
        assert_eq!(fresh.config().program_write, ProgramWrite::Ask);
        // 某一项写错：只丢那一项。
        std::fs::write(&file, "[font]\nsize = 1\nx = 2").unwrap();
        s.reload();
        assert!(s.problem.starts_with("配置：font.") && s.problem.ends_with("（共 2 处）"));
        // 侧栏小标的数与点开看的详情（界面重做 spec §5.1）。
        assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings);
        assert_eq!(s.size(0.0), berth_client::config::DEFAULT_FONT_SIZE);
        // 删掉文件：回到默认。
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(s.changed());
        s.reload();
        assert_eq!(s.theme, default_theme());
        assert_eq!(s.config().program_write, ProgramWrite::Allow);
    }

    #[test]
    fn editing_a_theme_file_triggers_reload() {
        let dir = std::env::temp_dir().join(format!("berth-theme-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let cfg = dir.join("config.toml");
        std::fs::write(&cfg, "[appearance]\ntheme = \"mine\"\n").unwrap();
        let theme = dir.join("themes/mine.toml");
        std::fs::write(&theme, "name = \"mine\"\n").unwrap();
        // 主题文件是链接（dotfiles 管理的）：改的是链接指着的文件。
        #[cfg(unix)]
        {
            let real = dir.join("real-mine.toml");
            std::fs::write(&real, "name = \"mine\"\n").unwrap();
            std::fs::remove_file(&theme).unwrap();
            std::os::unix::fs::symlink(&real, &theme).unwrap();
            let mut s = Settings::new(Some(cfg.clone()));
            s.reload();
            std::fs::write(&real, "name = \"mine\"\n# longer now\n").unwrap();
            assert!(s.changed(), "edits behind a symlink count");
            std::fs::remove_file(&theme).unwrap();
            std::fs::write(&theme, "name = \"mine\"\n").unwrap();
        }
        let mut s = Settings::new(Some(cfg));
        s.reload();
        assert!(!s.changed());
        // 内容变了（长度也变了）：要重读。
        std::fs::write(&theme, "name = \"mine\"\n# edited\n").unwrap();
        assert!(s.changed());
        s.reload();
        assert!(!s.changed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
