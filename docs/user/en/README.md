# Berth user guide

Berth is a terminal and a workbench for coding agents: one pane per agent (each can have its own worktree), and the sidebar
shows who is busy and who is waiting for you. A background daemon holds the sessions, so programs in panes keep running when
you close the window or lose the connection. Runs on macOS, Windows and Linux.

中文：[../zh/README.md](../zh/README.md) · Command-line reference: [cli.md](cli.md)

## Install

- **macOS** (Apple silicon): open `Berth-<version>-arm64.dmg` and drag Berth into Applications. If the package isn't signed, macOS
  blocks the first launch: go to System Settings → Privacy & Security and click "Open Anyway" at the bottom.
  The `berth` command lives inside the app; to use it in a terminal:
  `ln -s /Applications/Berth.app/Contents/MacOS/berth ~/.local/bin/berth` (`~/.local/bin` must be on your PATH).
- **Windows** (x64, Windows 10 1809 or later): run `Berth-<version>-x64.msi`. Berth appears in the Start menu and `berth` is added
  to PATH (open a new terminal to get it). Uninstall from Settings → Apps.
- **Linux** (x64 / arm64): on Debian or Ubuntu, `sudo apt install ./berth_<version>_amd64.deb`; on Fedora and similar,
  `sudo dnf install ./berth-<version>-1.x86_64.rpm`. Programs go to `/usr/lib/berth`, the `berth` command to `/usr/bin`, and Berth
  appears in the application menu. Needs GTK 4.

## First launch

1. Open Berth. The first time, a welcome popup lets you pick the language and, if you like, install the berth skill for Claude Code
   (writes `~/.claude/skills/berth/SKILL.md`, so agents use `berth` to open panes and see changes). Skip it if you prefer;
   `berth skill install` does the same later.
2. Press `Cmd+T` (Windows / Linux: `Ctrl+Shift+T`) for a new tab running your shell. Run `claude`, `codex` or similar in it and the
   sidebar shows its status: working, waiting for your approval, done.
3. The inbox in the sidebar collects every agent's questions and permission requests; you can answer right there.
4. Closing the window doesn't stop panes; open Berth again to get them back. To really stop a pane: `Cmd+Shift+W` (`Ctrl+Shift+W`).

## Common shortcuts

| Action | macOS | Windows / Linux |
|---|---|---|
| New tab | `Cmd+T` | `Ctrl+Shift+T` |
| Close tab | `Cmd+W` | `Ctrl+Shift+W` |
| Next / previous tab | `Cmd+Shift+]` / `Cmd+Shift+[` | `Ctrl+Shift+PageDown` / `Ctrl+Shift+PageUp` |
| Tab 1…9 | `Cmd+1…9` | `Ctrl+Shift+1…9` |
| Open a file (read-only) | `Cmd+O` | `Ctrl+Shift+O` |
| Close pane | `Cmd+Shift+W` | `Ctrl+Shift+K` |
| New window | `Cmd+N` | `Ctrl+Shift+N` |
| Split right / down | `Cmd+D` / `Cmd+Shift+D` | `Ctrl+Shift+D` / `Ctrl+Shift+S` |
| Find | `Cmd+F` | `Ctrl+Shift+F` |
| Write a long message for an agent | `Cmd+Shift+E` | `Ctrl+Shift+E` |
| Quick commands | `Cmd+Shift+P` | `Ctrl+Shift+P` |
| Restore a just-closed pane | `Cmd+Shift+T` | `Ctrl+Shift+Z` |
| Settings | `Cmd+,` | `Ctrl+Shift+,` |
| Copy the last command's output | `Cmd+Shift+C` | `Ctrl+Shift+Y` |

All of them can be changed on the Shortcuts page of Settings or under `[keys]`, see below. On macOS they are in the menu bar too.

## Workspaces and tabs

- **Workspaces**: one per git worktree; panes outside a worktree are grouped by folder (an existing folder workspace that contains
  them, otherwise the root of the repository their directory is in). The sidebar lists panes by repository → worktree, then by folder.
- **Tabs**: each workspace has a row of tabs above the content. Three kinds: terminal (can be split), changes (one pane's changes) and
  file (read-only). Each window remembers which workspace and tab it shows; tabs and splits live in the daemon, so they survive
  restarting Berth and the daemon.
- An exited pane stays in its tab; closing it (`Cmd+Shift+W`, the sidebar's ×, `berth pane close`) removes it, and an empty tab closes.
- A split opens its new pane in the current tab; "Collapse pane" moves that pane to a new tab. Clicking a pane in another tab in the
  sidebar switches to it.
- "View changes" opens (or switches to) the changes tab in the pane's workspace instead of a separate window; each file in it can be
  opened as a file tab.
- Right-click a tab: move left / right, rename, close, close others, copy path (file tabs).
- Command line: `berth tab ls / new / open / select / close / rename`, `berth workspace ls`, `berth pane new --tab <tab>`.
  Run from inside a pane (with `BERTH_PANE_ID`), they can only touch tabs of that pane's own workspace.

## File tabs

- Open with `Cmd+O` (`Ctrl+Shift+O`), by clicking a local file path in the terminal, or `berth tab open <file>[:<line>]`.
- Read-only, with line numbers and highlighting in the theme's colors (Rust, TS/JS, Python, Go, Shell, TOML, JSON, YAML, Markdown,
  C, Swift); it can open at a given line.
- Files over 20 MB don't open; binary files (a NUL byte, or more than 1% undecodable) aren't shown; lines over 2000 characters are cut
  with a note; files over 2 MB aren't highlighted.
- The field in its header: Return finds the next match (case-insensitive), `:120` jumps to line 120.
- When the window gets focus again, a changed file is reloaded.

## Settings and the config file

- **Settings**: `Cmd+,` (`Ctrl+Shift+,`) opens the Settings window, with pages along the top: General (language, fonts, font size, icon,
  scrollback, clipboard, auto rest, the Chat agent and more), Appearance, Shortcuts (one box per action: click it and press the shortcut you want, Backspace for the default;
  conflicts are reported on the spot; "Restore Defaults" removes what you wrote) and Remotes (lists `[[remote]]`). Switches and choices save at once, text fields on Return or Save; only the lines you changed are written; your own comments and other entries in `config.toml` stay as they are.
  An invalid value isn't written, and you are told why. Colors, quick commands and remotes are still written in the file
  (Settings has "Open config file").
- **Language**: Chinese or English, following the system by default. Pick it in Settings, or write `[app]` `language = "en"` in
  `config.toml`, or set `BERTH_LANG=en`. The command line's `--help` follows too.
- **Changing shortcuts**: write `[keys]` in `config.toml`, e.g. `new_tab = "mod+shift+u"` (`mod` is Cmd on macOS and Ctrl+Shift
  elsewhere; you can also write cmd, ctrl, shift, alt plus a key, or enter, tab, f1–f12, arrow keys). Actions: new_tab (the old name new_pane still works), close_tab, next_tab,
  prev_tab, tab_1…tab_9, open_file, close_pane,
  new_window, copy, paste, find, copy_output, undo_close, compose, hand_off, remote, rename, split_right, split_down, collapse,
  bookmark, commands, maximize, settings. The old chord of a changed action becomes free; conflicts and typos are reported in the
  status line. Takes effect after restarting Berth.
- **Where the config file is**: `~/.config/berth/config.toml` on macOS and Linux (under `XDG_CONFIG_HOME` if set),
  `%APPDATA%\berth\config.toml` on Windows; `BERTH_CONFIG` can point elsewhere. No restart needed: it's reread the next time a window
  gets focus, and mistakes are reported in the status line.
- **Data and logs**: `~/Library/Application Support/Berth` on macOS, `%LOCALAPPDATA%\Berth` on Windows, `~/.local/share/berth` on
  Linux. The daemon's log is `logs/berthd.log` in there.

## Appearance: styles and colours

> The layout is new: the title bar is the tab bar, sidebar task rows have colour stripes, and there is a side panel. To get the old
> look back: Settings → Appearance → Tabs "Own row", and turn the side panel off.

Appearance has two parts you can mix freely: a **style** (layout and shape) and **colours**. Settings (`Cmd+,` / `Ctrl+Shift+,`) →
"Appearance"; a click applies at once.

- **Styles**: four new ones — **Glass** (default, like built-in macOS apps: frosted sidebar, hairlines), **Rounded** (large radii, pill
  tabs, floating cards, a display heading font), **Modernist** (no radius, bold rules, high contrast), **Ink Wash** (translucent paper,
  a generated ink-wash background, serif headings, the 泊 seal) — plus the old Flat, Floating, Paper, Square and Compact.
  "Use this style's suggested colours" switches to the colours it pairs with. Switching style changes only the style: layout items you
  changed yourself are cleared and an "Undo" row brings them back; colours stay.
- **Colours** are grouped by family: Berth originals (Dusk, Afterglow, Paper… Terracotta), **Chinese traditional** (Orange & Dusk,
  Night Blue & Faded Rose, Autumn Gold & Ink Plum, Indigo & Begonia, Starry Night), classics (Nord, Solarized, Dracula, Catppuccin,
  Gruvbox, Tokyo Night) and imported ones. Frosted glass is tinted with whichever colours you pick.
- **Customising** (grouped): window and background (title bar, panels, frosted glass, background: from the colours / solid / gradient /
  ink wash / image, panel opacity), shape (radius, density, shadow, separators, interface and heading fonts, size, motion, seal), tabs
  (title bar / own row / sidebar / hidden; flush / pill / underline), sidebar (side, width, task rows: stripe / filled / plain, what each
  row shows, lines per row), side panel (on/off, where the icons go, width, which panels), input box (docked / floating card / bare, chips,
  key hints), command blocks (edge bar / cards / lines only, duration on hover or always, ✦ on agent-written commands) and terminal
  (padding, line height, cursor, blink, dimming). Items that differ from the style get "↺" to reset them.
- **My styles**: "Save as my style" (optionally with the colours) writes into `styles/` in the config directory; "Export to a file…" saves
  one elsewhere to share; the swatches' "+ Import…" accepts style files. CLI: `berth style ls`, `berth style import <file>`,
  `berth style export <name> [file]`.
- **Side panel**: four icons at the right of the title bar — changes (files this pane changed with line counts; click to review), files
  (current directory; click a folder to enter it, a file to open a file tab), ports, sessions (agents in this window; click to jump).
  Click again to close.
- **In the config file**:

  ```toml
  [appearance]
  style = "Ink Wash"          # Chinese name, English name, or a file in styles/ (the old form = "floating" still works)
  theme = "Indigo & Begonia"  # colours
  icon_follows_theme = true
  # Per-item overrides use the style file's "section.key" (quoted):
  "tabs.place" = "bar"        # title | bar | sidebar | hidden
  "shape.radius" = 10         # 0–20
  "sidebar.rows" = ["agent", "latest", "dir"]
  "composer.style" = "card"   # warp (edge line, default) | card | outline | shadow | bare
  "composer.size" = "compact" # compact | regular | large
  "composer.tools" = ["mode", "file", "commands", "send"]
  ```

  The old flat keys (`radius = 12`, `tab_bar = "bar"`, `sidebar_rows = [...]`) still work. Out-of-range values are clamped and invalid
  ones ignored; when the config has problems a "⚠ Config N" badge appears at the bottom of the sidebar — click it for the list.
  `[colors]` still overrides individual terminal colours on top of the theme.
- **Writing your own style**: `styles/mine.toml`, only what differs from Glass:

  ```toml
  name = "Mine"
  pairs_with = "Ink"
  [shape]
  radius = 4
  separators = "rule"
  [tabs]
  shape = "underline"
  ```

- **Writing your own theme**: `themes/my-theme.toml`, three colors at minimum:

  ```toml
  name = "My theme"
  [seeds]
  background = "#1b1b1f"
  text = "#e6e6e6"
  accent = "#ff8a3d"
  ```

  The sidebar, buttons, borders and the 16 colors are derived from those; you can also add `[terminal]` (16 colors), `[backdrop]`
  (gradient, glows, background image) and `[overrides]` (a single interface color).

## Features

- **Pane names**: the sidebar shows the terminal title the program sets (Claude Code sets a task summary); name a pane yourself
  with `Cmd+Shift+L` or `berth pane rename <pane> <name>`. With `[naming] summarize = true`, Claude Code summarizes a name with its own
  CLI after each turn (off by default: one extra model call per turn).
- **Notifications to your phone or elsewhere**: when an agent stops to wait for you, fails, or finishes a turn, Berth runs your own
  command with one line of JSON on stdin (`event`, `title`, `body`, `pane`, `name`, `agent`, `source`, `cwd`, `branch`, `host`,
  `time`). It waits 10 seconds and skips it if you have seen or are looking at that pane (on macOS, 2 minutes without keyboard or
  mouse counts as away). Use a full path, and make scripts executable (`chmod +x`). In the config:

  ```toml
  [notify]
  command = ["/Users/me/bin/berth-push.sh"]
  # events = ["blocked", "error", "done"]   # also "message": sent by berth notify
  # delay_secs = 10
  ```

  Pushing to [ntfy](https://ntfy.sh) (use your own topic; needs `jq`):

  ```sh
  #!/bin/sh
  export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
  jq -c '{topic: "your-topic", title: (.name + " · " + .title), message: (.body + " ")}' | curl -fsS --max-time 20 --data-binary @- https://ntfy.sh
  ```

  Spoken (macOS): `command = ["/bin/sh", "-c", "read -r x; say 'an agent is waiting'"]`. Try it once with `berth notify --test`,
  which tells you whether it worked. Notifications may contain commands, file paths and what agents said; your script decides where
  they go. Berth itself doesn't go online unless you ask it to check for new versions (below). Entries whose `source` is `terminal`
  come from terminal output, which any program can write: don't act on what they say.
- **Long output**: in the find box (`Cmd+F`, elsewhere `Ctrl+Shift+F`) you can turn on "regex" and "matching lines only": only lines
  with a match are listed; click one (or arrows plus Enter) to jump to it in the original, `Esc` to go back. When the shell reports
  command boundaries you can also search "only in this command". `Cmd+B` (`Ctrl+Shift+B`) bookmarks a line (a blue bar on the left);
  with an empty find box, "previous" and "next" move between bookmarks. History of full-screen programs (alternate screen) isn't
  kept and can't be searched.
- **Resting agents**: an idle agent has a "Zz" button in the sidebar (`berth pane sleep` / `wake`): the process stops to save memory,
  the last screen stays, and clicking it resumes the session in the same pane. It refuses (and says why) when there are unread items,
  queued text, background tasks, other programs in the same pane (including your dev server), when it's on screen, or when unsure.
  Launch arguments (like `--model`), shell environment variables and unsent text in the input box don't come back.
  To do it automatically: `[agent]` `sleep_after_hours = 8` in `config.toml` (default 0 = never).
- **Quick commands**: write `[[commands]]` in a repository's `berth.toml` or your own `config.toml`; `Cmd+Shift+P` (`Ctrl+Shift+P`)
  picks one, fills in arguments, and runs it in a new pane. From the command line: `berth run name arg=value`, `berth run --list` to
  list them. Whatever you type for an argument stays one argument and never becomes another command. A repository's command needs
  your approval of its full text the first time and after every change.

  ```toml
  [[commands]]
  name = "Run one test"
  run = "cargo test -p {{crate}} {{name}}"
  args = [
    { name = "crate", options = ["berthd", "berth-app"] },
    { name = "name", default = "" },
  ]
  ```
- **Orchestration**: `berth task new --text …` creates a task, `berth task send <number> --to <pane>` hands it to another agent (sent
  when it's idle), the agent reports back with `berth task done`, and the coordinating agent is woken up (or use `berth task wait`).
  The sidebar shows each pane's task.
- **Browser**: `berth browser open http://localhost:5173` opens a tab for this pane (in your installed Chrome / Edge / Chromium / Brave,
  with a dedicated Berth profile, so sign in again there). Agents use `snapshot`, `click`, `fill`, `press`, `console`, `screenshot` to
  read and drive pages; `eval` needs your approval. Click "Pick" in the sidebar and then an element in the browser, and its HTML,
  styles and a screenshot go into that agent's input box.
- **Chat**: `berth chat new` opens a Chat pane running an ACP agent (`gemini --acp` by default; change it with `[chat] agent`).
  It's an ordinary pane: the conversation (tool calls, plans and permission requests drawn in), with an input box at the bottom;
  Enter sends, Ctrl-C cancels. Approve with y / n, or answer in the inbox. The agent may only read and write files in the Chat's
  directory.
- **Layout templates**: `berth layout save <name>` saves the current window's splits and what runs in each (agents by name only, shells
  not at all) as `…/layouts/<name>.toml`; `berth layout open <name> --dir <another worktree>` opens a new window the same way with new
  panes. Templates can be edited by hand.
- **Icon**: sunset by default; also harbor, mint, ocean, grape, paper, ink and sakura. Pick one in Settings (or `[app]`
  `icon = "harbor"` in `config.toml`) and the Dock icon changes (only the running one; Finder and Launchpad keep the default, because
  changing the installed app would break its signature).
- **New versions**: `berth update` checks GitHub for the latest release and only tells you whether there is one and where to get it.
  For a daily check from the window: `[update]` `check = true` in `config.toml` (off by default). The request is made by the system's
  `curl` with no personal information added; GitHub sees your IP (a proxy configured in `~/.curlrc` or the environment is used).
- **Splits**: `Cmd+D` splits right and `Cmd+Shift+D` splits down (elsewhere `Ctrl+Shift+D` / `Ctrl+Shift+S`); splits nest and dividers
  can be dragged. `Cmd+Option+arrows` (`Ctrl+Shift+Alt+arrows`) moves between splits, `Cmd+Shift+X` (`Ctrl+Shift+X`) folds one away
  while its pane keeps running; `Cmd+Shift+Enter` (`Ctrl+Shift+Enter`) temporarily fills the window with one split, press again to
  restore; `Cmd+Option+Shift+arrows` swaps with a neighbour (macOS only). "⫽" on a sidebar pane row puts an existing pane on the
  right. Layouts are kept by the daemon and survive restarts.
- **Claude Code agent teams**: inside a Berth pane, run `berth claude-teams [claude arguments]` instead of `claude`, and each teammate
  opens as a Berth pane (with its status in the sidebar). It works by giving Claude a fake tmux that only knows the commands agent
  teams uses; unknown commands are logged to `logs/tmux-shim.log`. macOS / Linux.

## AI settings and providers

Settings → **AI** gathers everything AI-related:

- **Model APIs**: Claude, OpenAI, Google Gemini, DeepSeek, Moonshot (Kimi), Alibaba Cloud Model Studio (Qwen), Zhipu (Z.ai), Volcengine Ark (Doubao), xAI, Mistral, Groq, OpenRouter, local Ollama and LM Studio, plus any OpenAI-compatible endpoint you add under `[[ai.custom]]`. Claude uses Anthropic's official SDK; the rest use the OpenAI-compatible API. Claude on Bedrock / Vertex / Foundry is listed; built-in agent support is coming.
- **Agent CLIs**: Claude Code, Codex, Gemini CLI, OpenCode, Qwen Code, Kimi Code, Goose, Cursor CLI, GitHub Copilot CLI, Amp, Aider, Crush, Auggie. Berth detects whether each is installed and its version; those that speak ACP can run in Chat.

One row per provider; click it for details:

- **Credentials**: for Claude, run `ant auth login` in a terminal (browser sign-in to the Claude Console, no key to create), or set `ANTHROPIC_API_KEY` for the daemon. For the others, paste a key (hidden while typing); it is stored in the **system keychain** on the daemon's machine, never in the config file. Environment variables (such as `OPENAI_API_KEY`) take precedence. The page only shows a key's last 4 characters.
- **Default model**: Test connection loads the list from the provider's model-list endpoint (free), or type a name. Claude defaults to `claude-opus-5-6` (needs 30-day data retention on your organization; zero-data-retention organizations use `claude-opus-5-5`) and has an effort setting.
- **Base URL**: change it for a proxy or private deployment.

Under Use for, pick who new Chats use (the built-in API agent or an ACP agent CLI), which agent starts from an issue, who turns `#` sentences into commands, and which agents share a multi-try task. The old hand-written commands are under Advanced and still accept any command.

In a remote window, status, keys and tests all happen on the daemon's machine. The CLI does the same: `berth ai status`, `berth ai models <provider>`, `berth ai test <provider>`, `echo <key> | berth ai key set <provider>`.

Built-in API agent: `berth chat new --api` opens a Chat (the provider chosen for Chat, or Claude). It can read files, list directories and search text (inside the Chat's directory). Writing or editing files and running commands ask you in the Feed first, by the workspace autonomy level: careful asks for both, normal asks only before running commands, free asks for neither. Commands run in a visible pane; each turn ends with its token usage in the thoughts. Usage is billed to your own account.

Icons: each provider is shown as a colored tile with a letter, not its official logo (screening notes in `crates/berth-shell/icons/brands/SOURCES.md`).

## Let other agents drive Berth (MCP)

`berth mcp` is an MCP server over stdio. Add it to an MCP client such as Claude Desktop, Cursor or Claude Code:

```json
{ "mcpServers": { "berth": { "command": "berth", "args": ["mcp"] } } }
```

The client can then list and open panes, read screens, type into panes, hand work to the agent in a pane (and wait for the turn to finish), review changes, read the inbox and post notifications.
Approving permissions (answering Feed requests, approving repository commands) is not exposed: an outside agent cannot approve itself. While an agent waits for your confirmation, typing or prompting into its pane is refused, and it cannot start `berth` itself. It can still open a shell and type into it, so this boundary is best-effort: connect only MCP clients you trust.

## Remote machines

- **Remote Linux machines** (with `[[remote]]` in the config): for a remote configured with `ssh = "…"`, run
  `berth remote install <name>` on your Mac. It installs the same-version remote package bundled in the app (x86_64 or aarch64,
  statically linked, any distribution) over SSH into `~/.local/share/berth/bin/<version>/` on the remote, and uses it from then on.
  Remotes configured with `command = [...]` are installed by hand: unpack `berth-<version>-<arch>-linux.tar.gz` and put `berth`,
  `berthd` and `berth-pty` in one directory on PATH, such as `~/.local/bin`; remote and local must share the major version.
- **Copying files and forwarding ports** (only for `ssh` remotes): `berth cp ./a dev:~/x`, `berth cp dev:~/logs ./` (files or
  directories, written to a temporary place and then renamed); `berth forward dev 3000[:8080]` forwards a remote port to local
  127.0.0.1 (Ctrl-C to stop). In a remote window, clicking a port in the sidebar forwards it and opens it in your local browser.

## FAQ

- **Do agents keep running when I close the window?** Yes. Panes are held by the background daemon and a holder process per pane;
  the window only connects to look. `berth daemon stop` stops only the daemon: processes in panes keep running and are picked up
  next time. To stop one pane, use `berth pane close`.
- **Does upgrading Berth lose panes?** Not by design: pane processes hang off separate holder processes, and replacing the daemon
  doesn't kill them.
- **The sidebar shows no agent status?** Claude Code, Codex and others are hooked up automatically when started in a Berth pane (your
  config files aren't changed). `berth agent explain <pane>` explains what the status is based on.
- **A shortcut does nothing?** It may conflict with another one; the status line says so. Pick another under `[keys]`. While an input
  method is composing, shortcuts go to the input method.
- **Watching a pane in my own terminal?** `berth attach <pane>`; press `Ctrl+\` twice to detach.
- **Does Berth go online?** No, unless you turn on "check for a new version once a day" (asks GitHub), or configure a notification
  command, remotes or the browser.
- **How do I diagnose or report a problem?** `berth doctor` summarizes the version, config problems, the daemon, the window's GPU,
  crash records and recent errors (read-only). To report one: `berth doctor --save diag.txt` writes all that plus the ends of several
  logs into one file, with your home directory and user name replaced; look through it before sending. Crashes of the window,
  daemon and holder processes are recorded in `logs/crash-*.log` in the data directory.
