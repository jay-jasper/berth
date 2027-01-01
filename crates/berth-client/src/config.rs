//! 用户的配置文件（S5a 规格 6.8）：窗口与 daemon 各取自己要的。**只读，从不写它。**
//!
//! 一项写错了只丢那一项，别的照用；每个问题给一句说明，不带文件里的内容。

use berth_i18n::tr;
use std::io::Read;
use std::path::{Path, PathBuf};

/// 最多读这么多：它该是几十行的文件。
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgramWrite {
    #[default]
    Allow,
    Ask,
    Deny,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// 依次尝试；空 = 平台默认。
    pub font_family: Vec<String>,
    pub font_size: f32,
    /// 颜色都是 `0xRRGGBB`；None = 内置主题的。
    pub foreground: Option<u32>,
    pub background: Option<u32>,
    pub cursor: Option<u32>,
    pub selection: Option<u32>,
    /// 0–15 号色，从 0 号起的若干个。
    pub palette: Vec<u32>,
    /// 每个 pane 的历史最多多少 MiB；0 = 不留。
    pub scrollback_mib: usize,
    /// 所有 pane 的历史加起来最多多少 MiB；超了先砍没人看的（0 = 不限）。
    pub scrollback_total_mib: usize,
    pub image_files: bool,
    /// 命令块的样子（块之间的线、失败的红条、选中的底色）；关掉就是普通终端的画法。
    pub blocks: bool,
    /// 现代输入框：shell 在等输入时 pane 底下出现 Berth 的输入框。
    pub input_editor: bool,
    /// 输入框里 `#` 开头时写命令的 agent（命令与参数，一句话接在最后）；空 = 找装着的 claude / codex / gemini。
    pub ai_agent: Vec<String>,
    /// 双击选词时，除了字母数字还算词的一部分的字符。
    pub word_chars: String,
    pub program_write: ProgramWrite,
    pub copy_on_select: bool,
    /// 让 zsh / bash 报告命令的边界与当前目录（S5c）。
    pub shell_integration: bool,
    /// 界面上关掉的 pane 留多少秒可以恢复；0 = 立刻结束（S5d）。
    pub undo_close_secs: u32,
    /// 远端（S6e）：`[[remote]]`。
    pub remotes: Vec<Remote>,
    /// agent 一轮结束时让它自己的命令行总结出 pane 名（pane 命名规格 3.4；默认关：多一次模型调用、提问再发一遍）。
    pub naming_summarize: bool,
    /// 闲着的 agent 过多少小时自动休眠；0 = 不（规格 F）。
    pub sleep_after_hours: u32,
    /// 自己的快捷命令：`[[commands]]`。
    pub commands: Vec<crate::commands::Command>,
    /// 程序坞里用哪一套图标（`packaging/icons` 里的名字）；空 = 安装包自带的。
    pub app_icon: String,
    /// 窗口每天去 GitHub 查一次有没有新版本（默认关：Berth 自己不联网）。
    pub update_check: bool,
    /// 程序（不是用户点的）要开网页时先问（`[links] confirm_program_opens`，默认关：照旧直接开）。
    pub confirm_program_opens: bool,
    /// `berth browser` 用哪个浏览器（Chromium 系的可执行文件）；空 = 自己找。
    pub browser_path: String,
    /// Chat pane 起哪个 ACP agent（命令与参数）。
    pub chat_agent: Vec<String>,
    /// 从 issue 开工时在 worktree 里起的 agent（`[issue] agent`，ADE F2）。
    pub issue_agent: Vec<String>,
    /// 一题多做可选的 agent（`[try] agents`，每个是命令与参数，ADE F3）。
    pub try_agents: Vec<Vec<String>>,
    /// 远程控制网页监听的地址（`[remote_control] listen`，ADE F6）；空 = 关。
    pub remote_control_listen: String,
    /// 界面语言：`auto`（跟系统）、`zh`、`en`。
    pub language: String,
    /// 改过的快捷键：(动作, 组合键)，如 ("new_pane", "cmd+shift+n")。组合键由窗口解析（改了要重开窗口）。
    pub keys: Vec<(String, String)>,
    /// `[appearance]`：主题、造型与其参数（由 `berth_theme::resolve` 校验与夹值）。
    pub appearance: berth_theme::AppearanceConfig,
    /// 总结用的命令；这轮的提问从 stdin 给。
    pub naming_command: Vec<String>,
    /// `[ai.<供应商>]`：接口地址、默认模型、effort（设置里的 AI 页写）。
    pub ai: std::collections::BTreeMap<String, AiProviderConfig>,
    /// `[[ai.custom]]`：自己加的 OpenAI 兼容供应商。
    pub ai_custom: Vec<CustomProvider>,
    /// 该提醒人时跑的命令，内容以 JSON 从 stdin 给；空 = 不用（通知接外部命令规格）。
    pub notify_command: Vec<String>,
    /// 哪几种事：`NOTIFY_EVENTS` 里的。
    pub notify_events: Vec<String>,
    /// 等这么多秒，期间看过了就不跑。
    pub notify_delay_secs: u32,
}

/// `[app] icon` 能写的：`packaging/icons` 里的那几套。
pub const APP_ICONS: [&str; 11] = [
    "bay",
    "night",
    "porcelain",
    "dusk",
    "harbor",
    "mint",
    "ocean",
    "grape",
    "paper",
    "ink",
    "sakura",
];

/// `[notify] events` 能写的；缺省是前三个。
pub const NOTIFY_EVENTS: [&str; 4] = ["blocked", "error", "done", "message"];

/// `[naming] command` 的缺省值。
pub const DEFAULT_NAMING_COMMAND: [&str; 7] = [
    "claude",
    "-p",
    "--model",
    "haiku",
    "--no-session-persistence",
    // 不给任何工具：只是起个名字，提问里写什么都不该让它去执行。
    "--tools",
    "",
];

/// 一台远端机器（S6e 规格 5.2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub via: RemoteVia,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteVia {
    /// 交给 `ssh` 的目标（`me@host` 或 `~/.ssh/config` 里的别名）。
    Ssh(String),
    /// 自定义传输：stdin/stdout 就是帧通道。
    Command(Vec<String>),
}

impl Remote {
    /// 侧栏在后台看着它用的命令：那边 daemon 没在跑就不替它启动（ADE F5；打开那台机器的窗口才启动）。
    /// 自定义传输（command）管不了，照原样。
    pub fn watch_argv(&self) -> Vec<String> {
        match &self.via {
            RemoteVia::Ssh(target) => ssh_argv(target, &proxy_with(VERSION, " --no-start")),
            RemoteVia::Command(argv) => argv.clone(),
        }
    }

    /// 连它要跑的命令（argv）。
    pub fn argv(&self) -> Vec<String> {
        match &self.via {
            RemoteVia::Ssh(target) => ssh_argv(target, &proxy_command(VERSION)),
            RemoteVia::Command(argv) => argv.clone(),
        }
    }
}

/// 这个 Berth 的版本：远端装好的那份按它找（远端自动安装规格 3.2）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `berth remote install` 装到远端的目录（相对远端的 HOME）。
pub const REMOTE_BIN_DIR: &str = ".local/share/berth/bin";

/// 连远端用的 ssh 选项（不含程序名与主机）。
fn ssh_options() -> Vec<String> {
    [
        "-T",
        // 要输密码的连不上：窗口里没有地方输（决定 2），先配好密钥或 agent。
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        // 压缩交给 SSH（决定 4）。
        "-o",
        "Compression=yes",
    ]
    .map(str::to_string)
    .to_vec()
}

/// 经 ssh 在 `target` 上跑 `remote_command`（一整条交给远端登录 shell 的命令）。
pub fn ssh_argv(target: &str, remote_command: &str) -> Vec<String> {
    let mut argv = vec!["ssh".to_string()];
    argv.extend(ssh_options());
    argv.push(target.to_string());
    argv.push(remote_command.to_string());
    argv
}

/// 把远端的 `localhost:<remote>` 转到本机 `127.0.0.1:<local>`（远端复制与转发规格 3.1）。
/// `remote_command`：None = `-N`（前台跑，Ctrl-C 结束）；Some = 远端跑它，它结束时转发跟着结束
/// （窗口用 `cat >/dev/null`：窗口进程没了 stdin 就关，ssh 随之退出，不留孤儿）。
pub fn forward_argv(
    target: &str,
    remote: u16,
    local: u16,
    remote_command: Option<&str>,
) -> Vec<String> {
    let mut argv = vec!["ssh".to_string()];
    argv.extend(ssh_options());
    argv.extend([
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-L".to_string(),
        format!("127.0.0.1:{local}:localhost:{remote}"),
    ]);
    match remote_command {
        None => {
            argv.push("-N".to_string());
            argv.push(target.to_string());
        }
        Some(cmd) => {
            argv.push(target.to_string());
            argv.push(cmd.to_string());
        }
    }
    argv
}

/// 远端跑 `sh -c '<script>' berth <args…>`：远端登录 shell 是 fish 也能跑。
/// `script` 里不能有单引号和反斜杠（fish 的单引号里反斜杠也转义）；`args` 不能有空白与引号。
pub fn remote_sh(script: &str, args: &[&str]) -> String {
    debug_assert!(!script.contains(['\'', '\\']));
    debug_assert!(
        args.iter()
            .all(|a| !a.contains(|c: char| c.is_whitespace() || "'\"\\$`".contains(c)))
    );
    let mut out = format!("sh -c '{script}' berth");
    for a in args {
        out.push(' ');
        out.push_str(a);
    }
    out
}

/// 连远端时的远端命令：优先用 `berth remote install` 装的同版本，没有就用 PATH 里的。
pub fn proxy_command(version: &str) -> String {
    proxy_with(version, "")
}

/// `extra`：给 proxy 的固定参数（只用常量，不经引号）。
fn proxy_with(version: &str, extra: &str) -> String {
    remote_sh(
        &format!(
            // 退回 PATH 里的 berth 时不带 `extra`：那可能是认不得新参数的旧版本。
            "p=\"$HOME/{REMOTE_BIN_DIR}/$1/berth\"; [ -x \"$p\" ] && exec \"$p\" daemon proxy --stdio{extra}; exec berth daemon proxy --stdio"
        ),
        &[version],
    )
}

/// `[[remote]]` 的一项。
fn remote(v: &toml::Value) -> Result<Remote, &'static str> {
    let t = v.as_table().ok_or(tr!("要写成 [[remote]]"))?;
    let name = t
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::trim)
        .filter(|n| {
            !n.is_empty()
                && !n.starts_with('-')
                && n.chars().count() <= 40
                && !n.chars().any(char::is_control)
        })
        .ok_or(tr!("要有 name（不超过 40 个字，不以 - 开头）"))?
        .to_string();
    let via = match (t.get("ssh"), t.get("command")) {
        (Some(s), None) => {
            let target = s.as_str().map(str::trim).unwrap_or("");
            // `-` 开头的会被 ssh 当成选项（`-oProxyCommand=…`）。
            if target.is_empty()
                || target.starts_with('-')
                || target.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(tr!("ssh 要写成 user@host 或主机别名"));
            }
            RemoteVia::Ssh(target.to_string())
        }
        (None, Some(c)) => {
            let argv: Option<Vec<String>> = c
                .as_array()
                .and_then(|a| a.iter().map(|x| Some(x.as_str()?.to_string())).collect());
            match argv {
                Some(a) if !a.is_empty() && !a[0].is_empty() => RemoteVia::Command(a),
                _ => return Err(tr!("command 要写成一串字符串")),
            }
        }
        _ => return Err(tr!("ssh 与 command 要写其中一个")),
    };
    Ok(Remote { name, via })
}

/// 终端的默认字号：macOS 13（照 Warp、终端.app 的 SF Mono），别处 14。
pub const DEFAULT_FONT_SIZE: f32 = if cfg!(target_os = "macos") {
    13.0
} else {
    14.0
};
pub const FONT_SIZES: std::ops::RangeInclusive<f32> = 6.0..=72.0;
pub const DEFAULT_WORD_CHARS: &str = "-_./~:@%+=";
const MAX_SCROLLBACK_MIB: i64 = 1024;

impl Default for Config {
    fn default() -> Config {
        Config {
            font_family: Vec::new(),
            font_size: DEFAULT_FONT_SIZE,
            foreground: None,
            background: None,
            cursor: None,
            selection: None,
            palette: Vec::new(),
            scrollback_mib: 16,
            scrollback_total_mib: 512,
            image_files: false,
            blocks: true,
            input_editor: true,
            ai_agent: Vec::new(),
            word_chars: DEFAULT_WORD_CHARS.into(),
            program_write: ProgramWrite::default(),
            copy_on_select: false,
            shell_integration: true,
            undo_close_secs: 60,
            remotes: Vec::new(),
            naming_summarize: false,
            sleep_after_hours: 0,
            app_icon: String::new(),
            commands: Vec::new(),
            update_check: false,
            confirm_program_opens: false,
            browser_path: String::new(),
            chat_agent: vec!["gemini".into(), "--acp".into()],
            issue_agent: vec!["claude".into()],
            try_agents: vec![
                vec!["claude".into()],
                vec!["codex".into()],
                vec!["gemini".into()],
            ],
            remote_control_listen: String::new(),
            language: "auto".into(),
            keys: Vec::new(),
            appearance: berth_theme::AppearanceConfig::default(),
            naming_command: DEFAULT_NAMING_COMMAND.map(str::to_string).to_vec(),
            ai: Default::default(),
            ai_custom: Vec::new(),
            notify_command: Vec::new(),
            notify_events: NOTIFY_EVENTS[..3].iter().map(|e| e.to_string()).collect(),
            notify_delay_secs: 10,
        }
    }
}

/// 配置文件在哪：`BERTH_CONFIG`（测试用），否则 `$XDG_CONFIG_HOME/berth/config.toml`（缺省 `~/.config`），
/// Windows 是 `%APPDATA%\berth\config.toml`。一个都定不下来时是 None。
pub fn default_path() -> Option<PathBuf> {
    let dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(file) = dir("BERTH_CONFIG") {
        return Some(file);
    }
    let base = if cfg!(windows) {
        dir("APPDATA")?
    } else {
        dir("XDG_CONFIG_HOME").or_else(|| Some(dir("HOME")?.join(".config")))?
    };
    Some(base.join("berth").join("config.toml"))
}

/// 读配置：设置与警告。文件不存在就是默认值、没有警告。整个文件用不了（读不了、语法错误）时设置是 None：
/// 调用方接着用手上的，没有就用 `Config::cautious`。
pub fn load(path: &Path) -> (Option<Config>, Vec<String>) {
    match read(path) {
        Ok(Some(text)) => parse(&text),
        Ok(None) => (Some(Config::default()), Vec::new()),
        Err(why) => (None, vec![why]),
    }
}

/// `[keys]` 里能改的动作（窗口里的快捷键）。
pub const KEY_ACTIONS: [&str; 33] = [
    "open_file",
    "new_tab",
    // 旧名字，当 new_tab。
    "new_pane",
    "close_tab",
    "next_tab",
    "prev_tab",
    "tab_1",
    "tab_2",
    "tab_3",
    "tab_4",
    "tab_5",
    "tab_6",
    "tab_7",
    "tab_8",
    "tab_9",
    "close_pane",
    "new_window",
    "copy",
    "paste",
    "find",
    "copy_output",
    "undo_close",
    "compose",
    "hand_off",
    "remote",
    "rename",
    "split_right",
    "split_down",
    "collapse",
    "bookmark",
    "commands",
    "maximize",
    "settings",
];

/// 主题文件的目录：配置文件旁边的 `themes/`。
pub fn themes_dir() -> Option<PathBuf> {
    Some(default_path()?.parent()?.join("themes"))
}

/// 用户的风格文件放这里（界面重做 spec §5.2）：主题目录旁边的 `styles/`。
pub fn styles_dir() -> Option<PathBuf> {
    Some(default_path()?.parent()?.join("styles"))
}

/// 设置窗口改的一项的值。
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    List(Vec<String>),
    /// 列表的列表（`[try] agents`：每个是命令与参数）。
    Lists(Vec<Vec<String>>),
    /// 删掉这个键（回到默认）。
    Remove,
}

/// 把几项设置写进配置文件：只改这几个键，别的（用户自己写的注释、别的项）原样留着。
/// 写之前按配置的规则检查一遍：改出了新的问题就不写，把问题说出来。先写到旁边再改名。
pub fn write_settings(path: &Path, edits: &[(&str, &str, Setting)]) -> Result<(), String> {
    let old = read(path)?.unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = old
        .parse()
        .map_err(|e| berth_i18n::tr!("配置文件有语法错误，先在文件里改好：{e}", e = e))?;
    for (table, key, v) in edits {
        // `ai.openai` 这种：写进嵌套的一节 [ai.openai]（上一层不单独出一个空的 [ai]）。
        if let Some((parent, child)) = table.split_once('.') {
            if doc.get(parent).is_some_and(|t| !t.is_table_like()) {
                return Err(berth_i18n::tr!(
                    "{table} 要写成一节 [{table}]",
                    table = parent
                ));
            }
            if *v == Setting::Remove {
                if let Some(t) = doc
                    .get_mut(parent)
                    .and_then(|t| t.get_mut(child))
                    .and_then(|t| t.as_table_like_mut())
                {
                    t.remove(key);
                }
                continue;
            }
            if doc.get(parent).is_none() {
                let mut t = toml_edit::Table::new();
                t.set_implicit(true);
                doc[parent] = toml_edit::Item::Table(t);
            }
            // 只认 [ai] / [ai.<id>] 这种一节一节的写法；内联表、写成值的：报错，不去改。
            let wrong =
                || berth_i18n::tr!("{table} 要写成一节 [{table}]", table = table).to_string();
            let Some(p) = doc[parent].as_table_mut() else {
                return Err(wrong());
            };
            if p.get(child).is_none() {
                p.insert(child, toml_edit::Item::Table(toml_edit::Table::new()));
            }
            let Some(t) = p.get_mut(child).and_then(|c| c.as_table_mut()) else {
                return Err(wrong());
            };
            t.insert(key, setting_item(v));
            continue;
        }
        if *v == Setting::Remove {
            if let Some(t) = doc.get_mut(table).and_then(|t| t.as_table_like_mut()) {
                t.remove(key);
            }
            continue;
        }
        let item = setting_item(v);
        // 没有这一节时下标赋值会新建；`font = { … }` 这种内联表也照样改。写成了别的值的：不动它。
        if doc.get(table).is_some_and(|t| !t.is_table_like()) {
            return Err(berth_i18n::tr!(
                "{table} 要写成一节 [{table}]",
                table = table
            ));
        }
        doc[table][key] = item;
    }
    commit(path, &old, &doc.to_string())
}

fn setting_item(v: &Setting) -> toml_edit::Item {
    match v {
        Setting::Remove => toml_edit::Item::None,
        Setting::Str(s) => toml_edit::value(s.as_str()),
        Setting::Int(n) => toml_edit::value(*n),
        Setting::Float(f) => toml_edit::value(*f),
        Setting::Bool(b) => toml_edit::value(*b),
        Setting::List(items) => toml_edit::value(str_array(items)),
        Setting::Lists(lists) => {
            let mut a = toml_edit::Array::new();
            for l in lists {
                a.push(str_array(l));
            }
            toml_edit::value(a)
        }
    }
}

fn str_array(items: &[String]) -> toml_edit::Array {
    let mut a = toml_edit::Array::new();
    for i in items {
        a.push(i.as_str());
    }
    a
}

/// 加一台远端机器：在 `[[remote]]` 末尾加一节，别的（认不出的项、多写的键、注释）原样留着。
pub fn add_remote(path: &Path, r: &Remote) -> Result<(), String> {
    edit_remotes(path, |list| {
        let mut t = toml_edit::Table::new();
        t["name"] = toml_edit::value(r.name.as_str());
        match &r.via {
            RemoteVia::Ssh(target) => t["ssh"] = toml_edit::value(target.as_str()),
            RemoteVia::Command(argv) => t["command"] = toml_edit::value(str_array(argv)),
        }
        list.push(t);
        Ok(())
    })
}

/// 删掉叫 `name` 的那台（按名字，不按第几个：列表可能在别处改过）。没有这台：报错。
pub fn remove_remote(path: &Path, name: &str) -> Result<(), String> {
    edit_remotes(path, |list| {
        let at = list
            .iter()
            .position(|t| t.get("name").and_then(|n| n.as_str()) == Some(name))
            .ok_or_else(|| {
                berth_i18n::tr!("配置里没有叫 {name} 的远端（[[remote]]）", name = name)
            })?;
        list.remove(at);
        Ok(())
    })
}

/// 在原来的 `[[remote]]` 上改（不重建：重建会丢掉认不出的项和注释）。
fn edit_remotes(
    path: &Path,
    f: impl FnOnce(&mut toml_edit::ArrayOfTables) -> Result<(), String>,
) -> Result<(), String> {
    let old = read(path)?.unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = old
        .parse()
        .map_err(|e| berth_i18n::tr!("配置文件有语法错误，先在文件里改好：{e}", e = e))?;
    if doc.get("remote").is_none() {
        doc["remote"] = toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
    }
    let list = doc["remote"]
        .as_array_of_tables_mut()
        .ok_or_else(|| berth_i18n::tr!("remote 要写成 [[remote]]").to_string())?;
    f(list)?;
    if list.is_empty() {
        doc.remove("remote");
    }
    // 删了一台，后面认不出的那台从「第 2 项」变成「第 1 项」：按问题的条数比，别当成新问题。
    commit_counting(path, &old, &doc.to_string(), true)
}

/// 检查改过的配置（没改出新问题才写）、先写到旁边再改名。
fn commit(path: &Path, old: &str, text: &str) -> Result<(), String> {
    commit_counting(path, old, text, false)
}

/// `by_count`：问题只比条数（条目的编号会挪）。
fn commit_counting(path: &Path, old: &str, text: &str, by_count: bool) -> Result<(), String> {
    let text = text.to_string();
    let (_, before) = parse(old);
    let (config, after) = parse(&text);
    if config.is_none() {
        return Err(after.join("; "));
    }
    if by_count && after.len() > before.len() {
        return Err(after.last().cloned().unwrap_or_default());
    }
    if let Some(new) = after.iter().find(|w| !by_count && !before.contains(w)) {
        return Err(new.clone());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // 配置是指向 dotfiles 的链接时写到链接指着的文件，链接留着；权限照旧。
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let tmp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    std::fs::write(&tmp, &text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    if let Ok(meta) = std::fs::metadata(&path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// 界面语言照配置定（`[app] language`）；配置读不出来就跟系统。CLI、窗口启动时调一次。
pub fn init_language() {
    let setting = default_path()
        .and_then(|p| load(&p).0)
        .map_or_else(|| "auto".to_string(), |c| c.language);
    berth_i18n::configure(&setting);
}

impl Config {
    /// 用户写了配置、但读不出来时用的：他可能禁了程序写剪贴板，别因为别处的一个错字就放行。
    pub fn cautious() -> Config {
        Config {
            program_write: ProgramWrite::Ask,
            ..Config::default()
        }
    }
}

/// 文件的内容；None = 没有这个文件。
pub fn read(path: &Path) -> Result<Option<String>, String> {
    let mut options = std::fs::File::options();
    options.read(true);
    // 不阻塞地打开，再看打开的是什么：先看后开的话，中间换成一个管道就会一直等着。
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let failed = |e: std::io::Error| tr!("读不了配置文件：{kind}", kind = e.kind());
    let file = match options.open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        // Windows 上打开目录直接就是错误。
        Err(_) if path.is_dir() => return Err(tr!("配置文件不是普通文件").into()),
        other => other.map_err(failed)?,
    };
    let meta = file.metadata().map_err(failed)?;
    if !meta.is_file() {
        return Err(tr!("配置文件不是普通文件").into());
    }
    if meta.len() > MAX_BYTES {
        return Err(tr!("配置文件超过 1 MiB").into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| tr!("配置文件不是 UTF-8").into())
}

/// 语法错误时设置是 None（见 `load`）。
pub fn parse(text: &str) -> (Option<Config>, Vec<String>) {
    let mut c = Config::default();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            // 只给行号：错误的原文里带着文件内容。
            let line = e
                .span()
                .map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
            let at = line.map_or(String::new(), |n| tr!("第 {n} 行", n = n));
            return (
                None,
                vec![tr!("配置文件{at}有语法错误，这次没有采用", at = at)],
            );
        }
    };
    let mut warnings = Vec::new();
    for (section, value) in &table {
        if section == "commands" {
            let (list, problems) = crate::commands::parse(value);
            c.commands = list;
            warnings.extend(problems);
            continue;
        }
        if section == "ai" {
            let (map, custom, problems) = parse_ai(value);
            c.ai = map;
            c.ai_custom = custom;
            warnings.extend(problems);
            continue;
        }
        if section == "keys" {
            let Some(items) = value.as_table() else {
                warnings.push(tr!("keys 要写成 [keys] 下面的「动作 = \"组合键\"」").into());
                continue;
            };
            for (action, v) in items {
                match v.as_str() {
                    Some(chord) if KEY_ACTIONS.contains(&action.as_str()) => {
                        c.keys.push((action.clone(), chord.to_string()));
                    }
                    Some(_) => warnings.push(tr!(
                        "keys：不认识的动作 {action}（有：{all}）",
                        action = shown(action),
                        all = KEY_ACTIONS.join(", ")
                    )),
                    None => warnings.push(tr!(
                        "keys.{action} 要写成字符串，如 \"cmd+shift+n\"",
                        action = shown(action)
                    )),
                }
            }
            continue;
        }
        if section == "appearance" {
            let Some(items) = value.as_table() else {
                warnings.push(tr!("appearance 要写成 [appearance] 一节").into());
                continue;
            };
            for (key, v) in items {
                let text = || {
                    v.as_str()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                };
                match key.as_str() {
                    "theme" | "form" | "style" => match text() {
                        Some(t) if key == "theme" => c.appearance.theme = Some(t),
                        Some(t) if key == "style" => c.appearance.style = Some(t),
                        Some(t) => c.appearance.form = Some(t),
                        None => warnings.push(tr!("appearance.{key} 要写成字符串", key = key)),
                    },
                    "icon_follows_theme" => match v.as_bool() {
                        Some(b) => c.appearance.icon_follows_theme = b,
                        None => warnings
                            .push(tr!("appearance.icon_follows_theme 要 true 或 false").into()),
                    },
                    _ => c.appearance.overrides.push((key.clone(), v.clone())),
                }
            }
            continue;
        }
        if section == "remote" {
            let items = value.as_array().map(Vec::as_slice).unwrap_or(&[]);
            if value.as_array().is_none() {
                warnings.push(tr!("remote 要写成 [[remote]]").into());
            }
            for (i, item) in items.iter().enumerate() {
                match remote(item) {
                    Ok(r) if c.remotes.iter().any(|x| x.name == r.name) => {
                        warnings.push(tr!("remote 第 {v} 项：名字和前面的重了", v = i + 1));
                    }
                    Ok(r) => c.remotes.push(r),
                    Err(why) => warnings.push(tr!("remote 第 {v} 项：{why}", v = i + 1, why = why)),
                }
            }
            continue;
        }
        let Some(items) = value.as_table() else {
            warnings.push(tr!("不认识 {v}", v = shown(section)));
            continue;
        };
        for (key, v) in items {
            let name = format!("{section}.{key}");
            if let Err(why) = set(&mut c, &name, v) {
                let name = shown(&name);
                warnings.push(match why {
                    "" => tr!("不认识 {name}", name = name),
                    why => tr!("{name}：{why}", name = name, why = why),
                });
            }
        }
    }
    warnings.truncate(20);
    (Some(c), warnings)
}

/// 名字是文件里写的：控制字符不要，太长的截断。
fn shown(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(60).collect()
}

/// 设一项。`Err("")`：没有这一项。
fn set(c: &mut Config, name: &str, v: &toml::Value) -> Result<(), &'static str> {
    fn color_err() -> &'static str {
        berth_i18n::tr!("要写成 \"#rrggbb\"")
    }
    fn switch_err() -> &'static str {
        berth_i18n::tr!("要 true 或 false")
    }
    let color = || color(v).ok_or(color_err());
    match name {
        "font.family" => {
            let names: Option<Vec<String>> = match v {
                toml::Value::String(s) => Some(vec![s.clone()]),
                toml::Value::Array(a) => a.iter().map(|s| Some(s.as_str()?.into())).collect(),
                _ => None,
            };
            c.font_family = names.ok_or(tr!("要字体名，或者一串字体名"))?;
        }
        "font.size" => {
            let size = v.as_float().or_else(|| Some(v.as_integer()? as f64));
            c.font_size = size
                .map(|s| s as f32)
                .filter(|s| FONT_SIZES.contains(s))
                .ok_or(tr!("要 6 到 72 之间的数"))?;
        }
        "colors.foreground" => c.foreground = Some(color()?),
        "colors.background" => c.background = Some(color()?),
        "colors.cursor" => c.cursor = Some(color()?),
        "colors.selection" => c.selection = Some(color()?),
        "colors.palette" => {
            let list = v.as_array().filter(|a| a.len() <= 16);
            let colors: Option<Vec<u32>> = list.and_then(|a| a.iter().map(self::color).collect());
            c.palette = colors.ok_or(tr!("要最多 16 个 \"#rrggbb\""))?;
        }
        "terminal.scrollback_mib" => {
            let mib = v
                .as_integer()
                .filter(|n| (0..=MAX_SCROLLBACK_MIB).contains(n));
            c.scrollback_mib = mib.ok_or(tr!("要 0 到 1024 之间的整数"))? as usize;
        }
        "terminal.scrollback_total_mib" => {
            let mib = v.as_integer().filter(|n| (0..=1 << 20).contains(n));
            c.scrollback_total_mib = mib.ok_or(tr!("要 0 到 1048576 之间的整数"))? as usize;
        }
        "terminal.image_files" => c.image_files = v.as_bool().ok_or(switch_err())?,
        "terminal.blocks" => c.blocks = v.as_bool().ok_or(switch_err())?,
        "terminal.input_editor" => c.input_editor = v.as_bool().ok_or(switch_err())?,
        "terminal.ai_agent" => {
            c.ai_agent = strings(v).ok_or(tr!("要写成一串字符串，第一个是程序"))?;
        }
        "terminal.word_chars" => {
            c.word_chars = v.as_str().ok_or(tr!("要一串字符"))?.to_string();
        }
        "clipboard.program_write" => {
            c.program_write = match v.as_str() {
                Some("allow") => ProgramWrite::Allow,
                Some("ask") => ProgramWrite::Ask,
                Some("deny") => ProgramWrite::Deny,
                _ => {
                    // 写了这一项就是想管它：认不出来时宁可问。
                    c.program_write = ProgramWrite::Ask;
                    return Err(tr!("要 \"allow\"、\"ask\" 或 \"deny\"，先按 ask"));
                }
            };
        }
        "clipboard.copy_on_select" => c.copy_on_select = v.as_bool().ok_or(switch_err())?,
        "pane.undo_close_secs" => {
            c.undo_close_secs = v
                .as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n <= 3600)
                .ok_or(tr!("要 0 到 3600 的整数"))?;
        }
        "shell.integration" => c.shell_integration = v.as_bool().ok_or(switch_err())?,
        "agent.sleep_after_hours" => {
            c.sleep_after_hours = v
                .as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n <= 720)
                .ok_or(tr!("要 0 到 720 的整数（0 = 不自动休眠）"))?;
        }
        "app.icon" => {
            let name = v.as_str().filter(|n| APP_ICONS.contains(n));
            c.app_icon = name
                .ok_or(tr!(
                    "只能是 bay、night、porcelain、dusk、harbor、mint、ocean、grape、paper、ink、sakura"
                ))?
                .into();
        }
        "update.check" => c.update_check = v.as_bool().ok_or(switch_err())?,
        "links.confirm_program_opens" => {
            c.confirm_program_opens = v.as_bool().ok_or(switch_err())?;
        }
        "app.language" => {
            c.language = v
                .as_str()
                .filter(|l| ["auto", "zh", "en"].contains(l))
                .ok_or(tr!("只能是 auto、zh、en"))?
                .into();
        }
        "chat.agent" => {
            c.chat_agent = strings(v)
                .filter(|a| a.first().is_some_and(|p| !p.is_empty()))
                .ok_or(tr!("要写成一串字符串，第一个是程序"))?;
        }
        "remote_control.listen" => {
            let s = v.as_str().ok_or(tr!("要写成 \"地址:端口\""))?;
            match s.parse::<std::net::SocketAddr>() {
                _ if s.is_empty() => {}
                // 0.0.0.0 / :: 会在每块网卡上听（包括咖啡馆的 Wi-Fi），手机也没法用它打开：要写一块网卡的地址。
                Ok(a) if a.ip().is_unspecified() => {
                    return Err(tr!(
                        "要写一块网卡的地址（比如 192.168.1.5:7420），不能是 0.0.0.0"
                    ));
                }
                Ok(_) => {}
                Err(_) => return Err(tr!("要写成 \"地址:端口\"")),
            }
            c.remote_control_listen = s.to_string();
        }
        "try.agents" => {
            c.try_agents = v
                .as_array()
                .and_then(|a| a.iter().map(strings).collect::<Option<Vec<_>>>())
                .filter(|a| {
                    a.iter().all(|x| x.first().is_some_and(|p| !p.is_empty())) && a.len() <= 10
                })
                .ok_or(tr!(
                    "要写成几串字符串（每串是一个 agent 的命令），最多 10 个"
                ))?;
        }
        "issue.agent" => {
            c.issue_agent = strings(v)
                .filter(|a| a.first().is_some_and(|p| !p.is_empty()))
                .ok_or(tr!("要写成一串字符串，第一个是程序"))?;
        }
        "browser.path" => {
            c.browser_path = v
                .as_str()
                .filter(|p| p.is_empty() || std::path::Path::new(p).is_absolute())
                .ok_or(tr!("要写浏览器可执行文件的绝对路径"))?
                .into();
        }
        "naming.summarize" => c.naming_summarize = v.as_bool().ok_or(switch_err())?,
        "naming.command" => {
            c.naming_command = strings(v)
                .filter(|a| a.first().is_some_and(|p| !p.is_empty()))
                .ok_or(tr!("要写成一串字符串，第一个是程序"))?;
        }
        "notify.command" => {
            c.notify_command = strings(v)
                .filter(|a| a.first().is_none_or(|p| !p.is_empty()))
                .ok_or(tr!("要写成一串字符串，第一个是程序；空的 [] = 不用"))?;
        }
        "notify.events" => {
            c.notify_events = strings(v)
                .filter(|l| l.iter().all(|e| NOTIFY_EVENTS.contains(&e.as_str())))
                .ok_or(tr!("只能写 \"blocked\"、\"error\"、\"done\"、\"message\""))?;
        }
        "notify.delay_secs" => {
            c.notify_delay_secs = v
                .as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n <= 3600)
                .ok_or(tr!("要 0 到 3600 的整数"))?;
        }
        _ => return Err(""),
    }
    Ok(())
}

fn strings(v: &toml::Value) -> Option<Vec<String>> {
    let list = v.as_array()?.iter();
    list.map(|s| Some(s.as_str()?.to_string())).collect()
}

/// `"#rrggbb"` 或者整数 `0xRRGGBB`。
fn color(v: &toml::Value) -> Option<u32> {
    match v {
        toml::Value::Integer(n) => u32::try_from(*n).ok().filter(|n| *n <= 0xFF_FF_FF),
        toml::Value::String(s) => {
            let hex = s.strip_prefix('#')?;
            let six = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
            six.then(|| u32::from_str_radix(hex, 16).ok())?
        }
        _ => None,
    }
}

/// 一个模型 API 供应商的设置。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiProviderConfig {
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// 自己加的 OpenAI 兼容供应商。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomProvider {
    pub id: String,
    pub name: String,
    pub base_url: String,
}

/// 内置 API agent 的命令（「用途」选了某个 API 供应商时写进 `[chat] agent` 之类）。缺的选项不写。
pub fn api_command(id: &str, cfg: &AiProviderConfig) -> Vec<String> {
    let mut a: Vec<String> = ["berth", "acp-api", "--provider", id]
        .map(String::from)
        .to_vec();
    for (flag, v) in [
        ("--model", &cfg.model),
        ("--effort", &cfg.effort),
        ("--base-url", &cfg.base_url),
    ] {
        if let Some(v) = v {
            a.extend([flag.to_string(), v.clone()]);
        }
    }
    a
}

/// `[ai]` 一节：`[[ai.custom]]` 先读（它们的 id 也能有 `[ai.<id>]`），其余每个键是一个供应商。
fn parse_ai(
    value: &toml::Value,
) -> (
    std::collections::BTreeMap<String, AiProviderConfig>,
    Vec<CustomProvider>,
    Vec<String>,
) {
    let mut map = std::collections::BTreeMap::new();
    let mut custom = Vec::new();
    let mut warnings = Vec::new();
    let Some(t) = value.as_table() else {
        warnings.push(tr!("ai 要写成 [ai.<供应商>] 几节").into());
        return (map, custom, warnings);
    };
    for item in t
        .get("custom")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let field = |k: &str| {
            item.get(k)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        match (field("id"), field("base_url")) {
            (Some(id), Some(base_url)) => custom.push(CustomProvider {
                name: field("name").unwrap_or_else(|| id.clone()),
                id,
                base_url,
            }),
            _ => warnings.push(tr!("[[ai.custom]] 要写 id 和 base_url").into()),
        }
    }
    for (id, v) in t {
        if id == "custom" {
            continue;
        }
        let known = crate::ai::find(id).is_some() || custom.iter().any(|c| &c.id == id);
        if !known {
            warnings.push(tr!(
                "ai：不认识的供应商 {id}（见 berth ai status）",
                id = shown(id)
            ));
            continue;
        }
        let Some(items) = v.as_table() else {
            warnings.push(tr!("ai.{id} 要写成 [ai.{id}] 一节", id = shown(id)));
            continue;
        };
        let mut cfg = AiProviderConfig::default();
        for (k, v) in items {
            let text = v
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let slot = match k.as_str() {
                "base_url" => &mut cfg.base_url,
                "model" => &mut cfg.model,
                "effort" => &mut cfg.effort,
                _ => {
                    warnings.push(tr!(
                        "ai.{id}：不认识的设置 {k}（有 base_url、model、effort）",
                        id = shown(id),
                        k = shown(k)
                    ));
                    continue;
                }
            };
            match text {
                Some(t) => *slot = Some(t),
                None => warnings.push(tr!(
                    "ai.{id}.{k} 要写成字符串",
                    id = shown(id),
                    k = shown(k)
                )),
            }
        }
        map.insert(id.clone(), cfg);
    }
    (map, custom, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 所有 pane 的历史加起来最多多少 MiB（默认 512；0 = 不限）。
    #[test]
    fn scrollback_total_is_settable() {
        assert_eq!(Config::default().scrollback_total_mib, 512);
        let (c, w) = parse("[terminal]\nscrollback_total_mib = 2048\n");
        assert_eq!(c.unwrap().scrollback_total_mib, 2048);
        assert!(w.is_empty(), "{w:?}");
        let (_, w) = parse("[terminal]\nscrollback_total_mib = -1\n");
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn settings_are_written_without_losing_the_rest() {
        let dir = std::env::temp_dir().join(format!("berth-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "# 我的注释\n[font]\nsize = 12 # 小一点\n\n[[remote]]\nname = \"dev\"\nssh = \"me@x\"\n").unwrap();
        write_settings(
            &path,
            &[
                ("font", "size", Setting::Float(15.0)),
                ("app", "language", Setting::Str("en".into())),
                (
                    "chat",
                    "agent",
                    Setting::List(vec!["gemini".into(), "--acp".into()]),
                ),
            ],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# 我的注释") && text.contains("name = \"dev\""),
            "{text}"
        );
        let (c, w) = load(&path);
        let c = c.unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!((c.font_size, c.language.as_str()), (15.0, "en"));
        assert_eq!(c.chat_agent, ["gemini", "--acp"]);
        assert_eq!(c.remotes.len(), 1);
        // 不合规的不写，说出原因。
        // 内联表：只改那一个键，别的留着。
        std::fs::write(&path, "font = { family = [\"X\"], size = 12 }\napp = 3\n").unwrap();
        write_settings(&path, &[("font", "size", Setting::Float(15.0))]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"X\"") && text.contains("15"), "{text}");
        assert!(write_settings(&path, &[("app", "language", Setting::Str("en".into()))]).is_err());
        std::fs::write(&path, "[app]\nlanguage = \"en\"\n").unwrap();
        let bad = write_settings(&path, &[("app", "language", Setting::Str("fr".into()))]);
        assert!(bad.is_err());
        assert_eq!(load(&path).0.unwrap().language, "en");
        // 删掉一个键：回到默认，别的留着；没有这个键、没有这一节也不出错。
        std::fs::write(&path, "[keys]\ncopy = \"mod+shift+j\"\nfind = \"mod+g\"\n").unwrap();
        write_settings(
            &path,
            &[
                ("keys", "copy", Setting::Remove),
                ("nope", "x", Setting::Remove),
            ],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("copy") && text.contains("find"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_icons_are_choosable() {
        for n in ["bay", "night", "porcelain"] {
            let c = parse(&format!("[app]\nicon = '{n}'")).0.unwrap();
            assert_eq!(c.app_icon, n);
        }
    }

    #[test]
    fn app_icons_match_the_theme_crate() {
        assert_eq!(APP_ICONS, berth_theme::ICONS);
    }

    #[test]
    fn every_setting_is_read() {
        // 绝对路径的写法各平台不同。
        let chrome = if cfg!(windows) {
            r"C:\\chrome.exe"
        } else {
            "/opt/chrome"
        };
        let (c, w) = parse(
            &r##"
            [font]
            family = ["A", "B"]
            size = 12
            [colors]
            foreground = "#D0d0d0"
            background = 0x1c1c1c
            cursor = "#ffffff"
            selection = "#3a5a8a"
            palette = ["#000000", 0xff0000]
            [terminal]
            scrollback_mib = 0
            image_files = true
            word_chars = "-_"
            [clipboard]
            program_write = "ask"
            copy_on_select = true
            [shell]
            integration = false
            [pane]
            undo_close_secs = 5
            [naming]
            summarize = true
            command = ["my-agent", "-q"]
            [app]
            icon = "harbor"
            language = "en"
            [agent]
            sleep_after_hours = 8
            [update]
            check = true
            [browser]
            path = "/opt/chrome"
            [chat]
            agent = ["my-acp", "--stdio"]
            [issue]
            agent = ["codex"]
            [try]
            agents = [["claude"], ["aider", "--yes"]]
            [remote_control]
            listen = "192.168.1.5:7420"
            [keys]
            new_pane = "cmd+shift+n"
            [appearance]
            theme = "纸面"
            icon_follows_theme = true
            radius = 4
            [notify]
            command = ["/bin/push", "-x"]
            events = ["message"]
            delay_secs = 0
            "##
            .replace("/opt/chrome", chrome),
        );
        let c = c.unwrap();
        assert_eq!(w, Vec::<String>::new());
        assert_eq!(
            c,
            Config {
                font_family: vec!["A".into(), "B".into()],
                font_size: 12.0,
                foreground: Some(0xD0D0D0),
                background: Some(0x1C1C1C),
                cursor: Some(0xFFFFFF),
                selection: Some(0x3A5A8A),
                palette: vec![0, 0xFF0000],
                scrollback_mib: 0,
                scrollback_total_mib: 512,
                image_files: true,
                blocks: true,
                input_editor: true,
                ai_agent: Vec::new(),
                word_chars: "-_".into(),
                program_write: ProgramWrite::Ask,
                copy_on_select: true,
                shell_integration: false,
                undo_close_secs: 5,
                remotes: Vec::new(),
                naming_summarize: true,
                sleep_after_hours: 8,
                app_icon: "harbor".into(),
                commands: Vec::new(),
                update_check: true,
                confirm_program_opens: false,
                browser_path: chrome.replace("\\\\", "\\"),
                chat_agent: vec!["my-acp".into(), "--stdio".into()],
                issue_agent: vec!["codex".into()],
                try_agents: vec![vec!["claude".into()], vec!["aider".into(), "--yes".into()]],
                remote_control_listen: "192.168.1.5:7420".into(),
                language: "en".into(),
                keys: vec![("new_pane".into(), "cmd+shift+n".into())],
                appearance: berth_theme::AppearanceConfig {
                    theme: Some("纸面".into()),
                    style: None,
                    form: None,
                    icon_follows_theme: true,
                    overrides: vec![("radius".into(), toml::Value::Integer(4))],
                    system: None,
                },
                naming_command: vec!["my-agent".into(), "-q".into()],
                ai: Default::default(),
                ai_custom: Vec::new(),
                notify_command: vec!["/bin/push".into(), "-x".into()],
                notify_events: vec!["message".into()],
                notify_delay_secs: 0,
            }
        );
        assert_eq!(parse("").0, Some(Config::default()));
        assert_eq!(
            parse("[font]\nfamily = 'One'").0.unwrap().font_family,
            ["One"]
        );
    }

    #[test]
    fn bad_notify_settings_keep_the_defaults() {
        let (c, w) =
            parse("[notify]\ncommand = 'push'\nevents = ['blocked', 'feed']\ndelay_secs = 9999\n");
        assert_eq!(c, Some(Config::default()));
        assert_eq!(w.len(), 3, "{w:?}");
        let (c, w) = parse("[notify]\ncommand = []\n");
        assert_eq!((c, w.len()), (Some(Config::default()), 0));
    }

    #[test]
    fn a_bad_setting_costs_only_itself() {
        let (c, w) = parse(
            "[font]\nsize = 500\nfamily = [1]\n[colors]\ncursor = 'red'\npalette = ['#00']\n\
             selection = 0x1000000\n[terminal]\nscrollback_mib = -1\nimage_files = 'yes'\n\
             word_chars = 3\nnope = 1\n[clipboard]\nprogram_write = 'always'\ncopy_on_select = true\n\
             [other]\nx = 1\n",
        );
        assert_eq!(w.len(), 11, "{w:?}");
        assert!(w.contains(&"font.size：要 6 到 72 之间的数".to_string()));
        assert!(w.contains(&"不认识 terminal.nope".to_string()));
        let c = c.unwrap();
        assert!(c.copy_on_select);
        let same = Config {
            copy_on_select: false,
            ..c
        };
        // 剪贴板策略认不出来：问，而不是放行。
        assert_eq!(same, Config::cautious());
        for bad in ["size = nan", "size = inf", "size = 5.9"] {
            assert_eq!(parse(&format!("[font]\n{bad}")).1.len(), 1, "{bad}");
        }
        assert_eq!(parse("font = 3").1, ["不认识 font"]);
    }

    /// 界面重做 spec §5.2：`style` 写风格，带点的键原样交给 resolve（引号写法）。
    #[test]
    fn appearance_style_and_dotted_keys() {
        let (c, w) = parse("[appearance]\nstyle = \"水墨\"\n\"tabs.place\" = \"bar\"\n");
        assert!(w.is_empty(), "{w:?}");
        let c = c.unwrap();
        assert_eq!(c.appearance.style.as_deref(), Some("水墨"));
        assert_eq!(
            c.appearance.overrides,
            vec![("tabs.place".to_string(), toml::Value::String("bar".into()))]
        );
        let (c, _) = parse("[appearance]\nform = \"paper\"\n");
        assert_eq!(c.unwrap().appearance.form.as_deref(), Some("paper"));
    }

    #[test]
    fn a_syntax_error_names_the_line_and_leaks_nothing() {
        let (c, w) = parse("[font]\nsize = 12\nsecret token here\n");
        assert_eq!(c, None);
        assert_eq!(w, ["配置文件第 3 行有语法错误，这次没有采用"]);
        // 名字里的控制字符不进警告。
        let (_, w) = parse("[font]\n\"a\\u001b[2Jb\\n\" = 1");
        assert_eq!(w, ["不认识 font.a[2Jb"]);
        let many: String = (0..100).map(|i| format!("k{i} = 1\n")).collect();
        assert_eq!(parse(&many).1.len(), 20);
    }

    #[test]
    fn odd_files_are_refused_and_a_missing_one_is_fine() {
        let dir = std::env::temp_dir().join(format!("berth-conf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        assert_eq!(load(&file), (Some(Config::default()), Vec::new()));
        assert_eq!(load(&dir).1, ["配置文件不是普通文件"]);
        std::fs::write(&file, [0xFF, 0xFE]).unwrap();
        assert_eq!(load(&file).1, ["配置文件不是 UTF-8"]);
        std::fs::write(&file, vec![b'#'; MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(load(&file).1, ["配置文件超过 1 MiB"]);
        std::fs::write(&file, "[font]\nsize = 20").unwrap();
        assert_eq!(load(&file).0.unwrap().font_size, 20.0);
        #[cfg(unix)]
        {
            // 管道：不等，直接拒绝。
            let fifo = dir.join("fifo");
            let made = std::process::Command::new("mkfifo").arg(&fifo).status();
            assert!(made.unwrap().success());
            assert_eq!(load(&fifo).1, ["配置文件不是普通文件"]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn remotes_are_read_and_checked() {
        let (c, warnings) = parse(
            r#"
            [[remote]]
            name = "dev"
            ssh = "me@devbox"

            [[remote]]
            name = "fly"
            command = ["fly", "ssh", "console", "-C", "berth daemon proxy --stdio"]

            [[remote]]
            name = "bad"
            ssh = "-oProxyCommand=evil"

            [[remote]]
            name = "dev"
            ssh = "other"
            "#,
        );
        let c = c.unwrap();
        assert_eq!(c.remotes.len(), 2);
        assert_eq!(c.remotes[0].name, "dev");
        let argv = c.remotes[0].argv();
        assert_eq!(argv[0], "ssh");
        assert!(argv.contains(&"BatchMode=yes".to_string()));
        assert_eq!(argv[argv.len() - 2], "me@devbox");
        assert_eq!(argv[argv.len() - 1], proxy_command(VERSION));
        assert_eq!(c.remotes[1].argv()[0], "fly");
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_proxy_command_prefers_the_installed_copy() {
        let watch = Remote {
            name: "box".into(),
            via: RemoteVia::Ssh("me@box".into()),
        }
        .watch_argv();
        assert!(
            watch.last().unwrap().contains("proxy --stdio --no-start"),
            "{watch:?}"
        );
        let cmd = proxy_command("9.9.9");
        assert!(
            cmd.starts_with("sh -c '") && cmd.ends_with("' berth 9.9.9"),
            "{cmd}"
        );
        // 按远端登录 shell 的方式解析这条命令，`berth` 换成 echo 看走了哪条路。
        let home = std::env::temp_dir().join(format!("berth-proxy-cmd-{}", std::process::id()));
        let bin = home.join(REMOTE_BIN_DIR).join("9.9.9");
        // 远端登录 shell 各式各样：这台机器上有的都试一遍。
        let shells: Vec<&str> = [
            "/bin/sh",
            "/bin/bash",
            "/bin/zsh",
            "/bin/dash",
            "/usr/bin/fish",
            "/opt/homebrew/bin/fish",
            "/usr/local/bin/fish",
        ]
        .into_iter()
        .filter(|s| std::path::Path::new(s).exists())
        .collect();
        let run = |shell: &str| {
            let out = std::process::Command::new(shell)
                .args(["-c", &cmd.replace("exec berth", "exec echo path-berth")])
                .env("HOME", &home)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        for shell in &shells {
            assert_eq!(run(shell), "path-berth daemon proxy --stdio\n", "{shell}");
        }
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("berth");
        std::fs::write(&exe, "#!/bin/sh\necho installed \"$@\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        for shell in &shells {
            assert_eq!(run(shell), "installed daemon proxy --stdio\n", "{shell}");
        }
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn program_opens_can_ask_first() {
        let (c, w) = parse("[links]\nconfirm_program_opens = true\n");
        assert!(w.is_empty(), "{w:?}");
        assert!(c.unwrap().confirm_program_opens);
        assert!(!Config::default().confirm_program_opens, "off by default");
    }

    /// 远程控制不能听在所有网卡上（0.0.0.0、::）：要写一块网卡的地址。
    #[test]
    fn remote_control_needs_one_address() {
        let (c, w) = parse("[remote_control]\nlisten = \"0.0.0.0:7420\"\n");
        assert_eq!(c.unwrap().remote_control_listen, "");
        assert_eq!(w.len(), 1, "{w:?}");
        let (c, w) = parse("[remote_control]\nlisten = \"192.168.1.5:7420\"\n");
        assert_eq!(c.unwrap().remote_control_listen, "192.168.1.5:7420");
        assert!(w.is_empty(), "{w:?}");
    }

    /// 加一台、按名字删一台：在原来的 [[remote]] 上改，认不出的项、多写的键、注释都留着；删到一台都没有也行。
    #[test]
    fn remotes_are_added_and_removed_in_place() {
        let dir = std::env::temp_dir().join(format!("berth-remotes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# 我的\n[font]\nsize = 12\n# 服务器们\n[[remote]]\nname = \"old\"\nssh = \"me@old\"\nport = 22 # 多写的\n[[remote]]\nname = \"bad\"\nssh = \"bad target\"\n",
        )
        .unwrap();
        let dev = Remote {
            name: "dev box".into(),
            via: RemoteVia::Ssh("me@dev".into()),
        };
        add_remote(&path, &dev).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for kept in [
            "# 我的",
            "size = 12",
            "# 服务器们",
            "port = 22 # 多写的",
            "bad target",
        ] {
            assert!(text.contains(kept), "{kept}: {text}");
        }
        assert!(load(&path).0.unwrap().remotes.contains(&dev));
        remove_remote(&path, "old").unwrap();
        let names: Vec<String> = load(&path)
            .0
            .unwrap()
            .remotes
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names, ["dev box"]);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("bad target")
        );
        assert!(remove_remote(&path, "nope").is_err());
        remove_remote(&path, "bad").unwrap();
        remove_remote(&path, "dev box").unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("[[remote]]")
        );
        write_settings(
            &path,
            &[(
                "try",
                "agents",
                Setting::Lists(vec![
                    vec!["claude".into()],
                    vec!["aider".into(), "--yes".into()],
                ]),
            )],
        )
        .unwrap();
        assert_eq!(
            load(&path).0.unwrap().try_agents,
            vec![
                vec!["claude".to_string()],
                vec!["aider".into(), "--yes".into()]
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod ai_tests {
    use super::*;

    #[test]
    fn ai_section_round_trips() {
        let (c, w) = parse(
            "[ai.openai]\nbase_url = \"https://proxy.example/v1\"\nmodel = \"gpt-x\"\n\n[ai.claude]\neffort = \"high\"\n\n[[ai.custom]]\nid = \"mine\"\nname = \"Mine\"\nbase_url = \"http://10.0.0.2:8000/v1\"\n\n[ai.mine]\nmodel = \"local-7b\"\n",
        );
        assert!(w.is_empty(), "{w:?}");
        let c = c.unwrap();
        assert_eq!(
            c.ai["openai"],
            AiProviderConfig {
                base_url: Some("https://proxy.example/v1".into()),
                model: Some("gpt-x".into()),
                effort: None,
            }
        );
        assert_eq!(c.ai["claude"].effort.as_deref(), Some("high"));
        assert_eq!(c.ai_custom[0].id, "mine");
        assert_eq!(c.ai["mine"].model.as_deref(), Some("local-7b"));
    }

    #[test]
    fn api_command_skips_missing_fields() {
        let cfg = AiProviderConfig {
            model: Some("gpt-x".into()),
            ..Default::default()
        };
        assert_eq!(
            api_command("openai", &cfg),
            [
                "berth",
                "acp-api",
                "--provider",
                "openai",
                "--model",
                "gpt-x"
            ]
        );
        let all = AiProviderConfig {
            base_url: Some("http://x/v1".into()),
            model: Some("m".into()),
            effort: Some("low".into()),
        };
        assert_eq!(
            api_command("ollama", &all),
            [
                "berth",
                "acp-api",
                "--provider",
                "ollama",
                "--model",
                "m",
                "--effort",
                "low",
                "--base-url",
                "http://x/v1"
            ]
        );
    }

    #[test]
    fn old_configs_still_parse_and_unknown_ai_keys_warn() {
        let (c, w) = parse("[chat]\nagent = [\"gemini\", \"--acp\"]\n");
        assert!(w.is_empty() && c.unwrap().ai.is_empty());
        let (_, w) = parse("[ai.openai]\nmodle = \"x\"\n[ai.nope]\nmodel = \"y\"\n");
        assert_eq!(w.len(), 2, "{w:?}");
    }
}

#[cfg(test)]
mod nested_write_tests {
    use super::*;

    #[test]
    fn dotted_tables_are_written_as_nested_sections() {
        let dir = std::env::temp_dir().join(format!("bcfgnest{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "# mine\n[chat]\nagent = [\"gemini\", \"--acp\"]\n").unwrap();
        write_settings(
            &path,
            &[("ai.openai", "model", Setting::Str("gpt-x".into()))],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[ai.openai]"), "{text}");
        assert!(!text.contains("\"ai.openai\""), "{text}");
        assert!(text.contains("# mine"));
        let (c, w) = parse(&text);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.unwrap().ai["openai"].model.as_deref(), Some("gpt-x"));
        // 写法不对的：报错，不崩。
        for odd in [
            "[ai]\nopenai = \"x\"\n",
            "ai = { openai = { model = \"a\" } }\n",
        ] {
            let p2 = dir.join("odd.toml");
            std::fs::write(&p2, odd).unwrap();
            let r = std::panic::catch_unwind(|| {
                write_settings(&p2, &[("ai.openai", "model", Setting::Str("m".into()))])
            });
            assert!(r.is_ok(), "panicked on {odd}");
        }
        write_settings(&path, &[("ai.openai", "model", Setting::Remove)]).unwrap();
        let (c, _) = parse(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(
            c.unwrap().ai.get("openai").and_then(|a| a.model.clone()),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
