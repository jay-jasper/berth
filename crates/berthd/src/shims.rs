//! agent 的包装脚本、hook 配置与 shell 集成（S2 规格 4.1 做法 A'、5.2）：daemon 在数据目录生成，
//! 新建 pane 时改写环境与 zsh / bash 的启动参数。不写用户的任何文件。

use berth_i18n::tr;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// 生成好的文件。
#[derive(Clone, Debug)]
pub struct Integration {
    pub shim_dir: PathBuf,
    pub claude_settings: PathBuf,
    pub zsh_dir: PathBuf,
    pub bash_rc: PathBuf,
    pub berth: PathBuf,
}

const AGENTS: [&str; 2] = ["claude", "codex"];

/// Claude Code 的 hook：事件 → matcher（None 表示所有）。
const CLAUDE_HOOKS: [(&str, Option<&str>); 9] = [
    ("SessionStart", None),
    ("SessionEnd", None),
    ("UserPromptSubmit", None),
    ("PostToolUse", None),
    ("Stop", None),
    ("StopFailure", None),
    ("PermissionRequest", None),
    ("PreToolUse", Some("ExitPlanMode|AskUserQuestion")),
    ("Notification", Some("idle_prompt|agent_needs_input")),
];

/// 包装脚本的文件名（Windows 是 `.cmd`）。
pub fn script_name(agent: &str) -> String {
    if cfg!(windows) {
        format!("{agent}.cmd")
    } else {
        agent.to_string()
    }
}

/// `berth` 可执行文件：`BERTH_CLI_EXE`，否则与 berthd 同目录。
pub fn locate_cli() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BERTH_CLI_EXE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) { "berth.exe" } else { "berth" };
    let p = exe.parent()?.join(name);
    p.is_file().then_some(p)
}

/// 把路径放进 shell 命令里：Unix 用单引号（内部的单引号转义），Windows 用双引号。
fn quoted(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

pub fn claude_settings_json(berth: &Path) -> Value {
    let mut hooks = serde_json::Map::new();
    for (event, matcher) in CLAUDE_HOOKS {
        // 权限、计划、提问等 Feed 的回答（S2b）：`--wait`，超时 150 秒（Berth 自己 120 秒交还）。
        let wait = matches!(event, "PermissionRequest" | "PreToolUse");
        let command = format!(
            "{} hook {event} --agent claude{}",
            quoted(berth),
            if wait { " --wait" } else { "" }
        );
        let mut hook = json!({ "type": "command", "command": command });
        if wait {
            hook["timeout"] = json!(150);
        }
        let mut entry = json!({ "hooks": [hook] });
        if let Some(m) = matcher {
            entry["matcher"] = json!(m);
        }
        hooks.insert(event.to_string(), json!([entry]));
    }
    json!({ "hooks": hooks })
}

/// 包装脚本里的标记行（`berth shim` 找真命令时据此跳过任何 Berth 的包装脚本，防止自己调用自己）。
pub const SHIM_MARKER: &str = "berth-shim";

/// `BROWSER` 指向的脚本（S6d）：程序要开浏览器时交给 `berth open`。
pub fn open_script_name() -> &'static str {
    if cfg!(windows) {
        "berth-open.cmd"
    } else {
        "berth-open"
    }
}

fn open_script(berth: &Path) -> String {
    tr!(
        "#!/bin/sh\n# Berth：程序要开浏览器时交给 Berth（S6d）。\nexec {v} open \"$@\"\n",
        v = quoted(berth)
    )
}

fn shim_script(agent: &str, berth: &Path, shim_dir: &Path) -> String {
    if cfg!(windows) {
        tr!(
            "@echo off\r\nrem {SHIM_MARKER}\r\nrem Berth：在 Berth 的 pane 里给 {agent} 加上 hook（S2a）。逻辑在 `berth shim` 里。\r\nset \"BERTH_SHIM_DIR={shim_dir}\"\r\n{v} shim {agent} -- %*\r\nexit /b %errorlevel%\r\n",
            SHIM_MARKER = SHIM_MARKER,
            agent = agent,
            shim_dir = shim_dir.display(),
            v = quoted(berth)
        )
    } else {
        let b = quoted(berth);
        format!(
            r#"#!/bin/sh
# {SHIM_MARKER}
# Berth：在 Berth 的 pane 里给 {agent} 加上 hook（S2a）。逻辑在 `berth shim` 里。
BERTH_SHIM_DIR={dir}
export BERTH_SHIM_DIR
if [ -x {b} ]; then
  exec {b} shim {agent} -- "$@"
fi
# berth 不在了（升级、移动）：去掉包装脚本所在的目录，直接执行真命令。
__berth_p=
set -f
IFS=:
for __berth_d in $PATH; do
  [ "$__berth_d" = "$BERTH_SHIM_DIR" ] || __berth_p="${{__berth_p:+$__berth_p:}}$__berth_d"
done
unset IFS
set +f
PATH=$__berth_p
export PATH
exec {agent} "$@"
"#,
            dir = quoted(shim_dir)
        )
    }
}

const ZSHENV: &str = r#"# Berth 的 zsh 集成（S2a）：恢复用户的 ZDOTDIR、加载用户的 .zshenv；之后 zsh 照常读用户的文件。
# 交互式时在每次提示符前把 Berth 的 shim 目录挪回 PATH 最前面（用户的 rc 可能把真命令排到前面）。
if [[ -n "${BERTH_USER_ZDOTDIR+x}" ]]; then
  ZDOTDIR="$BERTH_USER_ZDOTDIR"
else
  # 用户本来没设：保持未设（zsh 用 $HOME），用户 .zshenv 里的 ${ZDOTDIR:-…} 默认值才会生效。
  unset ZDOTDIR
fi
unset BERTH_USER_ZDOTDIR
[[ -f "${ZDOTDIR:-$HOME}/.zshenv" ]] && builtin source "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -o interactive && -n "${BERTH_SHIM_DIR-}" ]]; then
  __berth_shim_first() {
    local -a __p
    __p=("${(@s/:/)PATH}")
    __p=("${(@)__p:#$BERTH_SHIM_DIR}")
    PATH="$BERTH_SHIM_DIR${__p:+:${(j/:/)__p}}"
  }
  autoload -Uz add-zsh-hook && add-zsh-hook precmd __berth_shim_first
fi
# 命令的边界与当前目录（S5c）：OSC 133 与 OSC 7；配置里 [shell] integration = false 关掉。
# 提示符前面加一个 `133;A;redraw=1`（S6b）：zsh 每次重画提示符（改宽度、后台任务结束、Ctrl-L）都会再发一遍，
# Berth 由此知道提示符现在从哪一行开始，改宽度时先清掉旧的；命令开始时拿掉。
if [[ -o interactive && -n "${BERTH_SHELL_INTEGRATION-}" ]]; then
  typeset -g __berth_running=
  typeset -g __berth_mark=$'%{\e]133;A;redraw=1\a%}'
  # 按字节百分号编码，结果在 REPLY 里。
  __berth_encode() {
    emulate -L zsh
    setopt nomultibyte noxtrace
    local s=$1 c
    local -i i
    REPLY=
    for (( i = 1; i <= $#s; i++ )); do
      # 终端收不下更长的：宁可不说，不给截断的。
      (( $#REPLY > 3900 )) && { REPLY=; return }
      c=${s[i]}
      if [[ $c == [A-Za-z0-9/._-] ]]; then
        REPLY+=$c
      else
        REPLY+=%${(l:2::0:)$(( [##16] #c ))}
      fi
    done
  }
  # 上一条结束了。排在最前：用户的 precmd 打印的东西不算进它的输出。
  __berth_done() {
    local -i s=$?
    emulate -L zsh
    setopt noxtrace
    [[ -n $__berth_running ]] && builtin print -rn -- $'\e]133;D;'$s$'\a'
    __berth_running=
  }
  __berth_precmd() {
    # 关了 prompt_percent 的，`%{ %}` 会原样显示：那就不加。
    local percent=
    [[ -o promptpercent ]] && percent=1
    emulate -L zsh
    setopt noxtrace
    # 排到最后：用户的 precmd 打印的东西不算进提示符。
    if [[ $precmd_functions[-1] != __berth_precmd ]]; then
      precmd_functions=(${precmd_functions:#__berth_precmd} __berth_precmd)
    fi
    local REPLY
    __berth_encode $PWD
    builtin print -rn -- $'\e]133;A\a\e]7;file://'$REPLY$'\a'
    [[ -n $percent ]] && PS1=$__berth_mark${PS1#"$__berth_mark"}
  }
  __berth_preexec() {
    emulate -L zsh
    setopt noxtrace
    # 用户的 .zshrc 给 precmd_functions 整个赋了值的话，我们的没了：放回去。
    (( ${precmd_functions[(I)__berth_done]} )) || precmd_functions=(__berth_done $precmd_functions __berth_precmd)
    PS1=${PS1#"$__berth_mark"}
    local REPLY
    __berth_running=1
    __berth_encode "$1"
    builtin print -rn -- $'\e]133;C;cmdline_url='$REPLY$'\a'
  }
  autoload -Uz add-zsh-hook && {
    add-zsh-hook precmd __berth_done
    add-zsh-hook precmd __berth_precmd
    add-zsh-hook preexec __berth_preexec
  }
fi
unset BERTH_SHELL_INTEGRATION
"#;

const BASH_RC: &str = r#"# Berth 的 bash 集成（S2a）：按 bash 的规则加载用户的配置，再把 Berth 的 shim 目录挪回 PATH 最前面。
if [ -n "${BERTH_BASH_LOGIN-}" ]; then
  unset BERTH_BASH_LOGIN
  [ -f /etc/profile ] && . /etc/profile
  for __berth_f in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
    if [ -f "$__berth_f" ]; then . "$__berth_f"; break; fi
  done
  unset __berth_f
else
  [ -f "$HOME/.bashrc" ] && . "$HOME/.bashrc"
fi
__berth_shim_first() {
  # 保留上一条命令的退出码：后面的 PROMPT_COMMAND 与提示符要用 $?。
  local s=$?
  if [ -n "${__berth_marks-}" ]; then
    __berth_done "$s"
    [ -n "$__berth_early" ] && __berth_mark
  fi
  # 丢掉标准错误：`set -x` 时别刷屏。
  if [ -n "${BERTH_SHIM_DIR-}" ]; then {
    local p=":$PATH:"
    while [[ "$p" == *":$BERTH_SHIM_DIR:"* ]]; do p="${p//:$BERTH_SHIM_DIR:/:}"; done
    p="${p#:}"; p="${p%:}"
    PATH="$BERTH_SHIM_DIR${p:+:$p}"
  } 2>/dev/null; fi
  # `set -e` 时返回失败会让 shell 退出。
  [[ $- == *e* ]] && return 0
  return $s
}
case ";${PROMPT_COMMAND-};" in
  *";__berth_shim_first;"*) ;;
  *) PROMPT_COMMAND="__berth_shim_first${PROMPT_COMMAND:+;$PROMPT_COMMAND}" ;;
esac
__berth_shim_first
# 命令的边界与当前目录（S5c）：OSC 133 与 OSC 7。不碰提示符；配置里 [shell] integration = false 关掉。
if [ -n "${BERTH_SHELL_INTEGRATION-}" ]; then
  __berth_running=
  __berth_seen=
  __berth_ready=
  __berth_ps0=
  __berth_early=
  __berth_zero=0
  # 各段都丢掉标准错误：用户开了 `set -x` 时，逐字编码的那个循环会刷屏。
  # 最近一条历史：「编号 命令」。
  __berth_last() { HISTTIMEFORMAT= builtin history 1; }
  # 改不动时间格式的话，历史里的时间会混进命令文字：那就不说是什么命令。
  __berth_text=1
  case "$(readonly -p)" in *" HISTTIMEFORMAT"*) __berth_text= ;; esac
  # 按字节百分号编码，结果在 __berth_out 里。
  __berth_encode() {
    local LC_ALL=C s=$1 c i
    __berth_out=
    for (( i = 0; i < ${#s}; i++ )); do
      # 终端收不下更长的：宁可不说，不给截断的。
      (( ${#__berth_out} > 3900 )) && { __berth_out=; return; }
      c=${s:i:1}
      case $c in
        [A-Za-z0-9/._-]) __berth_out+=$c ;;
        *) printf -v c '%%%02X' "'$c"; __berth_out+=%${c: -2} ;;
      esac
    done
  }
  # 回车之后、执行之前（PS0，bash 4.4 起）。在子 shell 里跑。
  __berth_started() {
    {
      local now
      now=$(__berth_last)
      __berth_out=
      # 没进历史的（开头有空格、和上一条一样而用户不要重复的）：只报开始，不报是什么。很长的也不报：处理它要很久。
      if [ -n "$__berth_text" ] && [ "$now" != "$1" ] && (( ${#now} < 4000 )) &&
        [[ $now =~ ^\ *[0-9]+\*?\ +(.*)$ ]]; then
        __berth_encode "${BASH_REMATCH[1]}"
      fi
      printf '\e]133;C;cmdline_url=%s\a' "$__berth_out"
    } 2>/dev/null
  }
  # 上一条结束了（`__berth_shim_first` 里调，排在最前）：用户的 PROMPT_COMMAND 打印的东西不算进它的输出。
  __berth_done() {
    {
      # 没有 PS0（旧 bash，或者用户换掉了我们的）：历史多了一条就是跑过命令。
      [ -z "$__berth_ps0" ] && [ -n "$__berth_ready" ] && [ "$(__berth_last)" != "$__berth_seen" ] && __berth_running=1
      [ -n "$__berth_running" ] && printf '\e]133;D;%s\a' "$1"
      __berth_running=
    } 2>/dev/null
  }
  # 提示符开始。排在最后。
  __berth_mark() {
    {
      __berth_seen=$(__berth_last)
      __berth_ready=1
      # `set -a` 时别把上一条命令带进子进程的环境。
      export -n __berth_seen __berth_out
      if ! shopt -q promptvars; then
        PS0=${PS0-}
        PS0=${PS0#"$__berth_prefix"}
      fi
      case ${PS0-} in *__berth_started*) __berth_ps0=1 ;; *) __berth_ps0= ;; esac
      __berth_encode "$PWD"
      printf '\e]133;A\a\e]7;file://%s\a' "$__berth_out"
    } 2>/dev/null
    return 0
  }
  # 前半段的算术在当前 shell 里求值，所以能记下「在跑了」；它本身展开成空的。
  __berth_prefix='${__berth_zero:$((__berth_running=1, 0)):0}$(__berth_started "$__berth_seen")'
  if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404 )) && shopt -q promptvars; then
    __berth_ps0=1
    PS0=$__berth_prefix${PS0-}
  fi
  # 用户的 DEBUG trap 多半在给命令计时：排在他们的 PROMPT_COMMAND 后面的任何一条都会让它重新开始计。
  # 那就在最前面报提示符，不加在后面。
  if [ -n "$(trap -p DEBUG)" ]; then
    __berth_early=1
  elif (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 501 )) &&
    [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    # bash 5.1 起可以是数组；更早的只跑第一个，走下面那条（`+=` 加在第一个上）。
    PROMPT_COMMAND+=(__berth_mark)
  else
    # 换行接上：前面可能以 `&`、`;` 或注释结尾。
    PROMPT_COMMAND+=$'\n'__berth_mark
  fi
  __berth_marks=1
  # 导出的话，里面再开的 bash 会找不到这些函数，每次提示符都报错。
  export -n PROMPT_COMMAND
fi
unset BERTH_SHELL_INTEGRATION
"#;

/// 内容不同才写（不改动已有文件的时间）。
fn write_if_changed(path: &Path, content: &[u8], executable: bool) -> io::Result<()> {
    if std::fs::read(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, content)?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    std::fs::rename(&tmp, path)
}

/// 在 `data_dir` 下生成全部文件。
pub fn install(data_dir: &Path, berth: &Path) -> io::Result<Integration> {
    let it = Integration {
        shim_dir: data_dir.join("shims"),
        claude_settings: data_dir.join("hooks").join("claude-settings.json"),
        zsh_dir: data_dir.join("shell").join("zsh"),
        bash_rc: data_dir.join("shell").join("bash").join("rc"),
        berth: berth.to_path_buf(),
    };
    for agent in AGENTS {
        write_if_changed(
            &it.shim_dir.join(script_name(agent)),
            shim_script(agent, berth, &it.shim_dir).as_bytes(),
            true,
        )?;
    }
    if cfg!(unix) {
        write_if_changed(
            &it.shim_dir.join(open_script_name()),
            open_script(berth).as_bytes(),
            true,
        )?;
    }
    let settings = serde_json::to_vec_pretty(&claude_settings_json(berth))?;
    write_if_changed(&it.claude_settings, &settings, false)?;
    write_if_changed(&it.zsh_dir.join(".zshenv"), ZSHENV.as_bytes(), false)?;
    write_if_changed(&it.bash_rc, BASH_RC.as_bytes(), false)?;
    Ok(it)
}

fn key_is(k: &OsString, name: &str, windows: bool) -> bool {
    if windows {
        k.to_string_lossy().eq_ignore_ascii_case(name)
    } else {
        k == name
    }
}

fn get_var(env: &[(OsString, OsString)], key: &str, windows: bool) -> Option<OsString> {
    env.iter()
        .find(|(k, _)| key_is(k, key, windows))
        .map(|(_, v)| v.clone())
}

fn remove_var(env: &mut Vec<(OsString, OsString)>, key: &str, windows: bool) {
    env.retain(|(k, _)| !key_is(k, key, windows));
}

/// 设置变量；Windows 上键不分大小写，沿用已有键的写法（`Path`）。
fn set_var(env: &mut Vec<(OsString, OsString)>, key: &str, value: OsString, windows: bool) {
    let name = env
        .iter()
        .find(|(k, _)| key_is(k, key, windows))
        .map_or_else(|| OsString::from(key), |(k, _)| k.clone());
    remove_var(env, key, windows);
    env.push((name, value));
}

fn file_name(arg0: &OsString) -> String {
    let s = arg0.to_string_lossy();
    let base = s.rsplit(['/', '\\']).next().unwrap_or(&s);
    base.trim_start_matches('-').to_string()
}

/// 新建 pane 时：`PATH` 前置 shim 目录，设 `BERTH_SHIM_DIR` / `BERTH_CLI`；zsh 设 `ZDOTDIR`，
/// 交互式 bash 改成 `--rcfile`。返回（可能改过的）argv。
pub fn rewrite(
    argv: &[OsString],
    env: &mut Vec<(OsString, OsString)>,
    it: &Integration,
) -> Vec<OsString> {
    rewrite_for(argv, env, it, cfg!(windows))
}

/// 告诉集成脚本要不要报告命令的边界（S5c）。
pub fn set_marks(env: &mut Vec<(OsString, OsString)>, on: bool) {
    const KEY: &str = "BERTH_SHELL_INTEGRATION";
    remove_var(env, KEY, cfg!(windows));
    if on {
        env.push((KEY.into(), "1".into()));
    }
}

fn rewrite_for(
    argv: &[OsString],
    env: &mut Vec<(OsString, OsString)>,
    it: &Integration,
    windows: bool,
) -> Vec<OsString> {
    // 从别的 Berth pane / agent 会话继承来的状态不往新 pane 传（否则那里的 claude 不再注入）。
    for k in [
        "BERTH_AGENT_HOOKED",
        "BERTH_USER_ZDOTDIR",
        "BERTH_BASH_LOGIN",
    ] {
        remove_var(env, k, windows);
    }
    let sep = if windows { ';' } else { ':' };
    let shim = it.shim_dir.to_string_lossy().into_owned();
    let mut path = shim.clone();
    if let Some(old) = get_var(env, "PATH", windows) {
        for part in old.to_string_lossy().split(sep) {
            if !part.is_empty() && part != shim {
                path.push(sep);
                path.push_str(part);
            }
        }
    }
    set_var(env, "PATH", path.into(), windows);
    set_var(env, "BERTH_SHIM_DIR", shim.into(), windows);
    set_var(env, "BERTH_CLI", it.berth.clone().into_os_string(), windows);
    // 程序要开浏览器时交给 Berth（S6d）；用户自己设了 BROWSER 的不动。只写名字（shim 目录在 PATH 最前面）：
    // macOS 的数据目录带空格，有的程序按空白切 BROWSER。Windows 不设：`.cmd` 由 cmd.exe 解释，地址里的 `&` 会被当成命令。
    if !windows && get_var(env, "BROWSER", windows).is_none_or(|b| b.is_empty()) {
        set_var(env, "BROWSER", open_script_name().into(), windows);
    }
    let Some(arg0) = argv.first() else {
        return argv.to_vec();
    };
    match file_name(arg0).as_str() {
        "zsh" => {
            let zsh_dir = it.zsh_dir.clone().into_os_string();
            // 继承来的 ZDOTDIR 就是 Berth 的：当作用户没设。
            if let Some(z) = get_var(env, "ZDOTDIR", windows).filter(|z| *z != zsh_dir) {
                set_var(env, "BERTH_USER_ZDOTDIR", z, windows);
            }
            set_var(env, "ZDOTDIR", zsh_dir, windows);
            argv.to_vec()
        }
        "bash" => {
            let flags = &argv[1..];
            let interactive = flags
                .iter()
                .all(|a| matches!(a.to_str(), Some("-l" | "--login" | "-i")));
            if !interactive {
                return argv.to_vec();
            }
            if flags
                .iter()
                .any(|a| matches!(a.to_str(), Some("-l" | "--login")))
            {
                set_var(env, "BERTH_BASH_LOGIN", "1".into(), windows);
            }
            vec![
                arg0.clone(),
                "--rcfile".into(),
                it.bash_rc.clone().into_os_string(),
                "-i".into(),
            ]
        }
        _ => argv.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bshim{}{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn get<'a>(env: &'a [(OsString, OsString)], k: &str) -> Option<&'a OsString> {
        env.iter().find(|(key, _)| key == k).map(|(_, v)| v)
    }

    #[test]
    fn install_writes_scripts_and_settings() {
        let d = tmp("inst");
        let berth = PathBuf::from("/opt/berth/bin/berth");
        let it = install(&d, &berth).unwrap();
        let claude = std::fs::read_to_string(it.shim_dir.join(script_name("claude"))).unwrap();
        assert!(claude.contains("shim claude --"), "{claude}");
        // Windows 不装（BROWSER 也不设）。
        #[cfg(unix)]
        {
            let open = std::fs::read_to_string(it.shim_dir.join(open_script_name())).unwrap();
            assert!(open.contains("berth' open"), "{open}");
        }
        // BROWSER：没设的设成它，用户设了的不动。
        let mut env: Vec<(OsString, OsString)> = Vec::new();
        rewrite(&["/bin/sh".into()], &mut env, &it);
        assert_eq!(
            get(&env, "BROWSER").map(|b| b.to_string_lossy().into_owned()),
            (!cfg!(windows)).then(|| open_script_name().to_string())
        );
        let mut env: Vec<(OsString, OsString)> = vec![("BROWSER".into(), "firefox".into())];
        rewrite(&["/bin/sh".into()], &mut env, &it);
        assert_eq!(get(&env, "BROWSER"), Some(&OsString::from("firefox")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(it.shim_dir.join("codex"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&it.claude_settings).unwrap()).unwrap();
        let cmd = v["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(cmd.ends_with("hook Stop --agent claude"), "{cmd}");
        let perm = &v["hooks"]["PermissionRequest"][0]["hooks"][0];
        assert!(
            perm["command"]
                .as_str()
                .unwrap()
                .ends_with("hook PermissionRequest --agent claude --wait"),
            "{perm}"
        );
        assert_eq!(perm["timeout"], 150);
        let pre = &v["hooks"]["PreToolUse"][0]["hooks"][0];
        assert!(
            pre["command"].as_str().unwrap().ends_with("--wait"),
            "{pre}"
        );
        assert!(v["hooks"]["Stop"][0]["hooks"][0].get("timeout").is_none());
        assert!(v["hooks"]["SessionEnd"].is_array());
        let before = std::fs::metadata(&it.claude_settings)
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        install(&d, &berth).unwrap();
        let after = std::fs::metadata(&it.claude_settings)
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after, "unchanged files are not rewritten");
    }

    #[test]
    fn windows_path_key_is_case_insensitive() {
        let d = tmp("winpath");
        let it = sample(&d);
        let mut env: Vec<(OsString, OsString)> = vec![("Path".into(), r"C:\Windows".into())];
        rewrite_for(&["cmd.exe".into()], &mut env, &it, true);
        let paths: Vec<_> = env
            .iter()
            .filter(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("path"))
            .collect();
        assert_eq!(paths.len(), 1, "{env:?}");
        let v = paths[0].1.to_string_lossy();
        assert!(v.starts_with(&*it.shim_dir.to_string_lossy()), "{v}");
        assert!(v.ends_with(r";C:\Windows"), "{v}");
    }

    #[test]
    fn script_names_its_shim_dir_and_marker() {
        let d = tmp("marker");
        let it = sample(&d);
        let s = std::fs::read_to_string(it.shim_dir.join(script_name("claude"))).unwrap();
        assert!(s.contains(SHIM_MARKER), "{s}");
        assert!(s.contains("BERTH_SHIM_DIR"), "{s}");
        assert!(s.contains(&*it.shim_dir.to_string_lossy()), "{s}");
    }

    #[test]
    fn rewrite_drops_inherited_hook_state() {
        let d = tmp("leak");
        let it = sample(&d);
        let shim = it.shim_dir.to_string_lossy().into_owned();
        // 用当前平台的分隔符（Windows 的路径自己带 `:`）。
        let sep = if cfg!(windows) { ';' } else { ':' };
        let mut env: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), format!("{shim}{sep}/usr/bin").into()),
            ("BERTH_AGENT_HOOKED".into(), "1".into()),
            ("BERTH_USER_ZDOTDIR".into(), "/x".into()),
            ("BERTH_BASH_LOGIN".into(), "1".into()),
            ("ZDOTDIR".into(), it.zsh_dir.clone().into_os_string()),
        ];
        rewrite(&["/bin/zsh".into()], &mut env, &it);
        assert_eq!(
            get(&env, "PATH").unwrap().to_string_lossy(),
            format!("{shim}{sep}/usr/bin")
        );
        assert_eq!(get(&env, "BERTH_AGENT_HOOKED"), None);
        assert_eq!(get(&env, "BERTH_BASH_LOGIN"), None);
        // 继承来的 ZDOTDIR 就是 Berth 的：当作用户没设
        assert_eq!(get(&env, "BERTH_USER_ZDOTDIR"), None);
    }

    #[cfg(unix)]
    #[test]
    fn script_falls_back_to_real_command_when_berth_is_gone() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("gone");
        let it = install(&d, std::path::Path::new("/nonexistent/berth")).unwrap();
        let bin = d.join("realbin");
        std::fs::create_dir_all(&bin).unwrap();
        let real = bin.join("claude");
        std::fs::write(&real, "#!/bin/sh\necho REAL \"$@\"\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        let o = std::process::Command::new(it.shim_dir.join("claude"))
            .arg("--version")
            .env_clear()
            .env(
                "PATH",
                format!("{}:{}:/usr/bin:/bin", it.shim_dir.display(), bin.display()),
            )
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout).trim(),
            "REAL --version",
            "{o:?}"
        );
    }

    fn sample(d: &std::path::Path) -> Integration {
        install(d, std::path::Path::new("/opt/berth/bin/berth")).unwrap()
    }

    #[test]
    fn rewrite_prepends_shims_and_sets_zdotdir_for_zsh() {
        let d = tmp("zsh");
        let it = sample(&d);
        let mut env: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), "/usr/bin".into()),
            ("ZDOTDIR".into(), "/u/z".into()),
        ];
        let argv = rewrite(&["/bin/zsh".into()], &mut env, &it);
        assert_eq!(argv, vec![OsString::from("/bin/zsh")]);
        let path = get(&env, "PATH").unwrap().to_string_lossy().into_owned();
        assert!(path.starts_with(&*it.shim_dir.to_string_lossy()), "{path}");
        assert!(path.ends_with("/usr/bin"));
        assert_eq!(
            get(&env, "ZDOTDIR"),
            Some(&it.zsh_dir.clone().into_os_string())
        );
        assert_eq!(
            get(&env, "BERTH_USER_ZDOTDIR"),
            Some(&OsString::from("/u/z"))
        );
        assert_eq!(
            get(&env, "BERTH_SHIM_DIR"),
            Some(&it.shim_dir.clone().into_os_string())
        );
    }

    #[test]
    fn rewrite_uses_rcfile_for_interactive_bash_only() {
        let d = tmp("bash");
        let it = sample(&d);
        let rc = it.bash_rc.clone().into_os_string();
        let mut env = vec![("PATH".into(), "/usr/bin".into())];
        assert_eq!(
            rewrite(&["/bin/bash".into()], &mut env, &it),
            vec![
                "/bin/bash".into(),
                "--rcfile".into(),
                rc.clone(),
                "-i".into()
            ]
        );
        let mut env = vec![("PATH".into(), "/usr/bin".into())];
        assert_eq!(
            rewrite(&["/bin/bash".into(), "-l".into()], &mut env, &it),
            vec!["/bin/bash".into(), "--rcfile".into(), rc, "-i".into()]
        );
        assert_eq!(get(&env, "BERTH_BASH_LOGIN"), Some(&OsString::from("1")));
        let mut env = vec![("PATH".into(), "/usr/bin".into())];
        let cmd: Vec<OsString> = vec!["/bin/bash".into(), "-c".into(), "echo hi".into()];
        assert_eq!(rewrite(&cmd, &mut env, &it), cmd);
        let mut env = vec![("PATH".into(), "/usr/bin".into())];
        let fish: Vec<OsString> = vec!["/usr/bin/fish".into()];
        assert_eq!(rewrite(&fish, &mut env, &it), fish);
        assert!(
            get(&env, "PATH")
                .unwrap()
                .to_string_lossy()
                .starts_with(&*it.shim_dir.to_string_lossy())
        );
    }
}
