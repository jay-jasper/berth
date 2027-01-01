# Command-line reference

Generated from `berth --help`; do not edit by hand (see crates/berth-cli/tests/cli_reference.rs).

## `berth`

```text
Berth: a terminal and workbench for coding agents

Usage: berth <COMMAND>

Commands:
  daemon          Manage the local daemon
  attach          Use a pane in the current terminal (press the detach key twice to detach)
  hook            Called from agent hooks: report an event (event JSON from stdin or the last argument); always succeeds
  diff            Show changes: by default, how the working tree changed during the latest turn
  worktree        Worktrees: create, list, set status, remove, approve repository commands
  repo            Repositories Berth remembers
  review          Review: annotate, send to the agent, revert by hunk
  turns           List the turns of a pane
  feed            Feed: list and answer agents' permission, plan and question requests
  agent           Agent status
  browser         External browser (Chromium-based, dedicated profile): one tab per pane for agents to open, read, click and fill web pages
  issue           Start from a GitHub issue: list open ones; create a worktree, start an agent and hand it the issue
  pr              Pull request / CI: hand the latest failed CI log on the branch to the agent
  remote-control  Web remote control on your local network: status, pair a device, list and revoke devices (set [remote_control] listen in the config first)
  try             Several attempts: hand one request to several agents, each in its own worktree; compare, check and adopt one
  prompt          Prompt library: .md files in the config folder's prompts/ and the repository's .berth/prompts/
  chat            Chat panes (ACP): start an ACP agent (gemini --acp by default), talk to it, read its cards
  task            Orchestration: hand tasks to agents in other panes and collect results (the coordinating pane is woken when they finish)
  layout          Layout templates: save a window's splits and what runs in each, then open them in another directory
  run             Run a quick command ([[commands]] in berth.toml or config.toml): berth run name arg=value…; lists them without a name
  update          Check GitHub for a newer version (check only, no download)
  tab             Tabs: terminal, changes and file tabs of a workspace (inside a pane only its own workspace)
  workspace       Workspaces: worktrees or plain directories, each with its own row of tabs
  theme           Interface themes: list them, or import theme files from other apps (iTerm2, Ghostty, base16, Warp)
  style           Interface styles (layout and shape): list, import, export style files
  events          Event stream of state changes (NDJSON with seq): pane.added/removed/state/exited, attention.added, feed.added/answered, worktree.added/removed. Prints events_lost and exits (code 5) when the connection drops
  mcp             MCP server (stdio): let MCP clients such as Claude Desktop or Cursor drive Berth
  ai              Model providers and agent CLIs: status, model lists, connection tests, keys (all on this machine)
  acp-api         Built-in API agent (ACP over stdio): start it in a Chat pane with `berth chat new --api`; see `berth ai status` for providers
  acp-claude      Built-in Claude API agent (same as `berth acp-api --provider claude`); credentials come from ANTHROPIC_API_KEY or ant auth login
  schema          Machine-readable command description (JSON): subcommands, arguments, defaults; give a path for one command (e.g. `berth schema pane prompt`)
  doctor          Diagnostics: version, config, daemon, skill, the window's GPU, crash records, recent errors (read-only; doesn't start the daemon)
  skill           Install the skill that teaches agents to use berth (writes ~/.claude/skills/berth/SKILL.md etc.)
  inbox           Inbox: list (newest first); subcommands mark read / unread
  notify          Add a notification to the inbox (--pane defaults to $BERTH_PANE_ID)
  open            Open a link with Berth (BROWSER in panes points here); without a Berth window only http(s) is opened
  claude-teams    Start Claude Code in agent teams mode: each teammate opens as a Berth pane (only inside a Berth pane)
  ls              List panes
  pane            Manage panes
  cp              Copy files or directories between this machine and a remote: berth cp ./a dev:~/x, berth cp dev:~/log ./
  forward         Forward a remote port to this machine: berth forward dev 3000[:8080] (runs in the foreground, Ctrl-C to stop)
  remote          Remote machine ([[remote]] in the config)
  help            Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version
```

## `berth daemon`

```text
Manage the local daemon

Usage: berth daemon <COMMAND>

Commands:
  start   Start (does nothing if already running)
  stop    Stop (processes in panes keep running)
  status  Running status
  stats   Runtime stats: messages handled, queued, the slowest one, checkpoint time, history per pane
  proxy   Connect stdin/stdout to the local daemon (for remotes: `ssh host berth daemon proxy --stdio`; starts it if needed)
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth daemon start`

```text
Start (does nothing if already running)

Usage: berth daemon start

Options:
  -h, --help  Print help
```

## `berth daemon stop`

```text
Stop (processes in panes keep running)

Usage: berth daemon stop

Options:
  -h, --help  Print help
```

## `berth daemon status`

```text
Running status

Usage: berth daemon status [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth daemon stats`

```text
Runtime stats: messages handled, queued, the slowest one, checkpoint time, history per pane

Usage: berth daemon stats [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth daemon proxy`

```text
Connect stdin/stdout to the local daemon (for remotes: `ssh host berth daemon proxy --stdio`; starts it if needed)

Usage: berth daemon proxy [OPTIONS] --stdio

Options:
      --stdio     
      --no-start  Exit if the daemon is not running (do not start it)
  -h, --help      Print help
```

## `berth attach`

```text
Use a pane in the current terminal (press the detach key twice to detach)

Usage: berth attach [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --force                    Take over a pane attached elsewhere
      --detach-key <DETACH_KEY>  Detach key, like ^\ (default) or ^X; press it twice within 1 second to detach [default: ^\]
      --remote <REMOTE>          A pane on another machine: the name of a [[remote]] in the config
  -h, --help                     Print help
```

## `berth hook`

```text
Called from agent hooks: report an event (event JSON from stdin or the last argument); always succeeds

Usage: berth hook [OPTIONS] --agent <AGENT> <EVENT> [PAYLOAD]

Arguments:
  <EVENT>    
  [PAYLOAD]  Event JSON (as Codex's notify passes it); read from stdin when absent

Options:
      --agent <AGENT>  
      --wait           Wait for a Feed answer (permission, plan, question; at most 140 seconds)
  -h, --help           Print help
```

## `berth diff`

```text
Show changes: by default, how the working tree changed during the latest turn

Usage: berth diff [OPTIONS]

Options:
      --pane <PANE>              
      --dir <DIR>                Look in this directory's repository (when the pane is closed, or without a pane)
      --turn <TURN>              Turn N
      --since-turn <SINCE_TURN>  From turn N until now
      --uncommitted              Repository HEAD against the working tree
      --base <BASE>              Compare the working tree against the merge base with this branch / commit
      --stat                     Only list files with added / removed line counts
      --json                     
      --worktree <WORKTREE>      This worktree's (id, path or branch name; shows its uncommitted changes by default)
  -h, --help                     Print help
```

## `berth worktree`

```text
Worktrees: create, list, set status, remove, approve repository commands

Usage: berth worktree <COMMAND>

Commands:
  new      Create: new branch + new directory, bringing local files from .worktreeinclude, prepared per berth.toml; prints the path
  retry    Continue from the step where it stopped (after a failure, or after approving repository commands)
  ls       List
  set      Set worktree status and note
  rm       Remove (the branch is kept by default)
  skip     Skip the remaining repository commands of this creation (setup, default panes) and finish
  approve  Approve commands from the repository's berth.toml: they are listed first, and only the listed ones are approved (agents can't approve)
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth worktree new`

```text
Create: new branch + new directory, bringing local files from .worktreeinclude, prepared per berth.toml; prints the path

Usage: berth worktree new [OPTIONS] --branch <BRANCH>

Options:
      --branch <BRANCH>  
      --repo <REPO>      Any directory in the repository (default: the current directory)
      --base <BASE>      Start from (default: the repository's default branch)
      --no-setup         Don't run setup from berth.toml
      --wait             Wait until it's ready (including setup)
  -h, --help             Print help
```

## `berth worktree retry`

```text
Continue from the step where it stopped (after a failure, or after approving repository commands)

Usage: berth worktree retry [OPTIONS] <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
      --wait  
  -h, --help  Print help
```

## `berth worktree ls`

```text
List

Usage: berth worktree ls [OPTIONS]

Options:
      --repo <REPO>  
      --json         
  -h, --help         Print help
```

## `berth worktree set`

```text
Set worktree status and note

Usage: berth worktree set [OPTIONS] <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
      --status <STATUS>    todo | in-progress | in-review | completed
      --comment <COMMENT>  
  -h, --help               Print help
```

## `berth worktree rm`

```text
Remove (the branch is kept by default)

Usage: berth worktree rm [OPTIONS] <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
      --force                Remove even with uncommitted changes, or when archive failed or isn't approved
      --delete-branch        Delete the branch too (git refuses when it isn't merged)
      --force-delete-branch  Delete the branch too, even if not merged
      --discard-local        Give up changed / new local files in this worktree (git-ignored ones like .env)
      --check                Only show what removal would lose (uncommitted files, local files, panes to close, archive commands); don't remove
  -h, --help                 Print help
```

## `berth worktree skip`

```text
Skip the remaining repository commands of this creation (setup, default panes) and finish

Usage: berth worktree skip <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
  -h, --help  Print help
```

## `berth worktree approve`

```text
Approve commands from the repository's berth.toml: they are listed first, and only the listed ones are approved (agents can't approve)

Usage: berth worktree approve [OPTIONS]

Options:
      --repo <REPO>  
      --list         Only list commands waiting for approval
      --revoke       Revoke all approvals for this repository
  -y, --yes          Don't ask again; approve the listed commands
  -h, --help         Print help
```

## `berth repo`

```text
Repositories Berth remembers

Usage: berth repo <COMMAND>

Commands:
  add   Make Berth remember a repository
  rm    Stop showing it (the repository itself is untouched)
  ls    
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth repo add`

```text
Make Berth remember a repository

Usage: berth repo add <PATH>

Arguments:
  <PATH>  

Options:
  -h, --help  Print help
```

## `berth repo rm`

```text
Stop showing it (the repository itself is untouched)

Usage: berth repo rm <PATH>

Arguments:
  <PATH>  

Options:
  -h, --help  Print help
```

## `berth repo ls`

```text
Usage: berth repo ls [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth review`

```text
Review: annotate, send to the agent, revert by hunk

Usage: berth review <COMMAND>

Commands:
  blame     Which turn last changed each line of a file (this turn, turn N; empty = outside any turn)
  annotate  Add an annotation (draft)
  ls        List annotations and reverts
  edit      Edit an annotation's text (back to draft)
  rm        Delete an annotation
  resolve   Mark as resolved (--undo reverses)
  send      Send drafts and unresolved annotations to the agent in the pane at once (--cancel cancels a queued send)
  revert    Revert a hunk (hunk K, starting at 1)
  undo      Undo the last revert
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth review blame`

```text
Which turn last changed each line of a file (this turn, turn N; empty = outside any turn)

Usage: berth review blame [OPTIONS] <FILE>

Arguments:
  <FILE>  

Options:
      --pane <PANE>  
      --dir <DIR>    
      --turn <TURN>  Show the file as it was at the end of this turn (default: the current file)
      --json         
  -h, --help         Print help
```

## `berth review annotate`

```text
Add an annotation (draft)

Usage: berth review annotate [OPTIONS] --file <FILE> --text <TEXT>

Options:
      --file <FILE>    
      --line <LINE>    
      --lines <LINES>  start-end, e.g. 3-7
      --whole-file     
      --text <TEXT>    
      --pane <PANE>    
      --dir <DIR>      
      --turn <TURN>    The base the annotation refers to (where code excerpts come from; default the latest turn, or uncommitted without a pane)
      --uncommitted    
      --base <BASE>    
  -h, --help           Print help
```

## `berth review ls`

```text
List annotations and reverts

Usage: berth review ls [OPTIONS]

Options:
      --json         
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review edit`

```text
Edit an annotation's text (back to draft)

Usage: berth review edit [OPTIONS] --text <TEXT> <ID>

Arguments:
  <ID>  

Options:
      --text <TEXT>  
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review rm`

```text
Delete an annotation

Usage: berth review rm [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review resolve`

```text
Mark as resolved (--undo reverses)

Usage: berth review resolve [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --undo         
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review send`

```text
Send drafts and unresolved annotations to the agent in the pane at once (--cancel cancels a queued send)

Usage: berth review send [OPTIONS]

Options:
      --no-submit    Paste only; don't press Enter
      --cancel       
      --pane <PANE>  
  -h, --help         Print help
```

## `berth review revert`

```text
Revert a hunk (hunk K, starting at 1)

Usage: berth review revert [OPTIONS] --file <FILE> --hunk <HUNK>

Options:
      --file <FILE>  
      --hunk <HUNK>  
      --check        Only check whether it reverts cleanly
      --pane <PANE>  
      --dir <DIR>    
      --turn <TURN>  
      --uncommitted  
      --base <BASE>  
  -h, --help         Print help
```

## `berth review undo`

```text
Undo the last revert

Usage: berth review undo [OPTIONS]

Options:
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth turns`

```text
List the turns of a pane

Usage: berth turns [OPTIONS]

Options:
      --pane <PANE>  
      --dir <DIR>    
      --json         
  -h, --help         Print help
```

## `berth feed`

```text
Feed: list and answer agents' permission, plan and question requests

Usage: berth feed <COMMAND>

Commands:
  ls      List pending requests
  answer  Answer: allow (permission, plan approval, question), always (always allow), deny (deny, reject)
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth feed ls`

```text
List pending requests

Usage: berth feed ls [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth feed answer`

```text
Answer: allow (permission, plan approval, question), always (always allow), deny (deny, reject)

Usage: berth feed answer [OPTIONS] <ID> <DECISION>

Arguments:
  <ID>        
  <DECISION>  

Options:
      --message <MESSAGE>  Message to the agent when denying / rejecting
      --answer <ANSWERS>   Answers to questions: 'question=option[,option…]', repeatable
  -h, --help               Print help
```

## `berth agent`

```text
Agent status

Usage: berth agent <COMMAND>

Commands:
  explain  Explain what a pane's agent status is based on and whether text can be sent to it now. Prompts and commands are not included
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth agent explain`

```text
Explain what a pane's agent status is based on and whether text can be sent to it now. Prompts and commands are not included

Usage: berth agent explain [OPTIONS] [PANE]

Arguments:
  [PANE]  Default: the current pane

Options:
      --json  
  -h, --help  Print help
```

## `berth browser`

```text
External browser (Chromium-based, dedicated profile): one tab per pane for agents to open, read, click and fill web pages

Usage: berth browser [OPTIONS] <COMMAND>

Commands:
  open        Open an address (http, https, file)
  snapshot    Accessibility tree: every actionable element has a ref (like e12) for click / fill
  click       Click an element
  fill        Fill an input (cleared first); password fields need user approval
  press       Press a key: Enter, Tab, Escape, ArrowDown… or a single character
  eval        Run JavaScript on the page and print the result (needs user approval)
  console     The page's console output (since it was last read)
  screenshot  Take a screenshot and print the PNG's path
  pick        Wait for you to click an element in the browser and print its HTML and styles (Design Mode)
  help        Print this message or the help of the given subcommand(s)

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser open`

```text
Open an address (http, https, file)

Usage: berth browser open [OPTIONS] <URL>

Arguments:
  <URL>  

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser snapshot`

```text
Accessibility tree: every actionable element has a ref (like e12) for click / fill

Usage: berth browser snapshot [OPTIONS]

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser click`

```text
Click an element

Usage: berth browser click [OPTIONS] <REF>

Arguments:
  <REF>  

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser fill`

```text
Fill an input (cleared first); password fields need user approval

Usage: berth browser fill [OPTIONS] <REF> <TEXT>

Arguments:
  <REF>   
  <TEXT>  

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser press`

```text
Press a key: Enter, Tab, Escape, ArrowDown… or a single character

Usage: berth browser press [OPTIONS] <KEY>

Arguments:
  <KEY>  

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser eval`

```text
Run JavaScript on the page and print the result (needs user approval)

Usage: berth browser eval [OPTIONS] <JS>

Arguments:
  <JS>  

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser console`

```text
The page's console output (since it was last read)

Usage: berth browser console [OPTIONS]

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser screenshot`

```text
Take a screenshot and print the PNG's path

Usage: berth browser screenshot [OPTIONS]

Options:
      --out <OUT>    
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth browser pick`

```text
Wait for you to click an element in the browser and print its HTML and styles (Design Mode)

Usage: berth browser pick [OPTIONS]

Options:
      --pane <PANE>  Whose tab (default: the pane it runs in)
      --snapshot     Append a fresh snapshot afterwards
      --json         
  -h, --help         Print help
```

## `berth issue`

```text
Start from a GitHub issue: list open ones; create a worktree, start an agent and hand it the issue

Usage: berth issue <COMMAND>

Commands:
  ls     List open issues (uses gh on this machine)
  start  Create a worktree (branch issue-<number>-…), start an agent in it (the command after --, claude by default) and hand it the issue once idle; prints the path and the pane
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth issue ls`

```text
List open issues (uses gh on this machine)

Usage: berth issue ls [OPTIONS]

Options:
      --repo <REPO>  Any directory in the repository (default: the current directory)
  -h, --help         Print help
```

## `berth issue start`

```text
Create a worktree (branch issue-<number>-…), start an agent in it (the command after --, claude by default) and hand it the issue once idle; prints the path and the pane

Usage: berth issue start [OPTIONS] <NUMBER> [-- <ARGV>...]

Arguments:
  <NUMBER>   
  [ARGV]...  

Options:
      --repo <REPO>  
  -h, --help         Print help
```

## `berth pr`

```text
Pull request / CI: hand the latest failed CI log on the branch to the agent

Usage: berth pr <COMMAND>

Commands:
  fix   Latest failed CI on this pane's branch: hand the end of the failed log to the agent in the pane (uses local gh)
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth pr fix`

```text
Latest failed CI on this pane's branch: hand the end of the failed log to the agent in the pane (uses local gh)

Usage: berth pr fix [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --wait  Wait for the agent to finish the turn
  -h, --help  Print help
```

## `berth remote-control`

```text
Web remote control on your local network: status, pair a device, list and revoke devices (set [remote_control] listen in the config first)

Usage: berth remote-control <COMMAND>

Commands:
  status   Address and certificate fingerprint
  pair     Print a 6-digit pairing code (valid once, for 5 minutes)
  devices  List paired devices
  revoke   Revoke a device
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth remote-control status`

```text
Address and certificate fingerprint

Usage: berth remote-control status

Options:
  -h, --help  Print help
```

## `berth remote-control pair`

```text
Print a 6-digit pairing code (valid once, for 5 minutes)

Usage: berth remote-control pair

Options:
  -h, --help  Print help
```

## `berth remote-control devices`

```text
List paired devices

Usage: berth remote-control devices

Options:
  -h, --help  Print help
```

## `berth remote-control revoke`

```text
Revoke a device

Usage: berth remote-control revoke <ID>

Arguments:
  <ID>  

Options:
  -h, --help  Print help
```

## `berth try`

```text
Several attempts: hand one request to several agents, each in its own worktree; compare, check and adopt one

Usage: berth try <COMMAND>

Commands:
  start  Start: one worktree per agent (branch try-<name>-<agent>), the same request sent to each; prints agent, path and pane
  ls     Compare: each attempt's status, files changed and lines added and removed
  check  Run the same check command (after --) in every attempt and print each result
  adopt  Adopt one: remove the other worktrees and their branches (stops on uncommitted changes unless --force); prints the kept branch and the merge command
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth try start`

```text
Start: one worktree per agent (branch try-<name>-<agent>), the same request sent to each; prints agent, path and pane

Usage: berth try start [OPTIONS] --text <TEXT> <NAME>

Arguments:
  <NAME>  

Options:
      --text <TEXT>     
      --agent <AGENTS>  An agent's command (repeatable; give several arguments as JSON, like '["codex","--full-auto"]'); without it, the config's [try] agents are used
      --repo <REPO>     
  -h, --help            Print help
```

## `berth try ls`

```text
Compare: each attempt's status, files changed and lines added and removed

Usage: berth try ls [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --repo <REPO>  
  -h, --help         Print help
```

## `berth try check`

```text
Run the same check command (after --) in every attempt and print each result

Usage: berth try check [OPTIONS] <NAME> -- <ARGV>...

Arguments:
  <NAME>     
  <ARGV>...  

Options:
      --repo <REPO>        
      --timeout <TIMEOUT>  How many seconds to wait at most [default: 600]
  -h, --help               Print help
```

## `berth try adopt`

```text
Adopt one: remove the other worktrees and their branches (stops on uncommitted changes unless --force); prints the kept branch and the merge command

Usage: berth try adopt [OPTIONS] <NAME> <AGENT>

Arguments:
  <NAME>   
  <AGENT>  

Options:
      --force        
      --repo <REPO>  
  -h, --help         Print help
```

## `berth prompt`

```text
Prompt library: .md files in the config folder's prompts/ and the repository's .berth/prompts/

Usage: berth prompt <COMMAND>

Commands:
  ls    List prompts (with --pane, include that pane's repository)
  show  Print a prompt; --set name=value fills a parameter
  send  Fill in the parameters and hand the prompt to the pane's agent (not sent while any are missing)
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth prompt ls`

```text
List prompts (with --pane, include that pane's repository)

Usage: berth prompt ls [OPTIONS]

Options:
      --pane <PANE>  
  -h, --help         Print help
```

## `berth prompt show`

```text
Print a prompt; --set name=value fills a parameter

Usage: berth prompt show [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --pane <PANE>  
      --set <SET>    
  -h, --help         Print help
```

## `berth prompt send`

```text
Fill in the parameters and hand the prompt to the pane's agent (not sent while any are missing)

Usage: berth prompt send [OPTIONS] --pane <PANE> <NAME>

Arguments:
  <NAME>  

Options:
      --pane <PANE>  
      --set <SET>    
  -h, --help         Print help
```

## `berth chat`

```text
Chat panes (ACP): start an ACP agent (gemini --acp by default), talk to it, read its cards

Usage: berth chat <COMMAND>

Commands:
  new       Open a Chat pane and print its id; without a command, [chat] agent from config.toml is used
  continue  Continue this Chat's session in a terminal (the agent must support session/load); prints the new terminal pane and closes the Chat
  send      Say something (queued if the turn is still running)
  read      Print the cards
  cancel    Cancel this turn
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth chat new`

```text
Open a Chat pane and print its id; without a command, [chat] agent from config.toml is used

Usage: berth chat new [OPTIONS] [-- <ARGV>...]

Arguments:
  [ARGV]...  

Options:
      --cwd <CWD>      
      --title <TITLE>  
      --from <FROM>    Continue the agent session of this terminal pane (the agent must support session/load), then close it
      --api            Use the built-in API agent (the provider chosen for Chat in settings, or Claude) instead of another agent from config.toml
  -h, --help           Print help
```

## `berth chat continue`

```text
Continue this Chat's session in a terminal (the agent must support session/load); prints the new terminal pane and closes the Chat

Usage: berth chat continue <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth chat send`

```text
Say something (queued if the turn is still running)

Usage: berth chat send [OPTIONS] --text <TEXT> <PANE>

Arguments:
  <PANE>  

Options:
      --text <TEXT>  
      --wait         Wait for the turn to end and print the cards from it
  -h, --help         Print help
```

## `berth chat read`

```text
Print the cards

Usage: berth chat read [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --after <AFTER>  Only cards with a higher sequence number [default: 0]
      --follow         Keep watching and print new cards (Ctrl-C to stop)
      --json           
  -h, --help           Print help
```

## `berth chat cancel`

```text
Cancel this turn

Usage: berth chat cancel <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth task`

```text
Orchestration: hand tasks to agents in other panes and collect results (the coordinating pane is woken when they finish)

Usage: berth task <COMMAND>

Commands:
  new   Create a task and print its number. When run in a pane, that pane is the coordinator: a line is sent to it when results arrive
  send  Hand a task to a pane (sent when its agent is idle) and print the dispatch number
  done  Report a result (only from the pane that received the task)
  wait  Wait until these tasks have an outcome (result reported, turn ended without one, or failed)
  ls    List
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth task new`

```text
Create a task and print its number. When run in a pane, that pane is the coordinator: a line is sent to it when results arrive

Usage: berth task new [OPTIONS] --text <TEXT>

Options:
      --text <TEXT>  
      --run <RUN>    Which run it belongs to (default: the coordinator pane's id)
      --quiet        Don't notify the coordinator when results arrive
  -h, --help         Print help
```

## `berth task send`

```text
Hand a task to a pane (sent when its agent is idle) and print the dispatch number

Usage: berth task send --to <TO> <TASK>

Arguments:
  <TASK>  

Options:
      --to <TO>  
  -h, --help     Print help
```

## `berth task done`

```text
Report a result (only from the pane that received the task)

Usage: berth task done [OPTIONS] <DISPATCH>

Arguments:
  <DISPATCH>  

Options:
      --result <RESULT>            
      --result-file <RESULT_FILE>  
  -h, --help                       Print help
```

## `berth task wait`

```text
Wait until these tasks have an outcome (result reported, turn ended without one, or failed)

Usage: berth task wait [OPTIONS] [TASKS]...

Arguments:
  [TASKS]...  

Options:
      --any                Return as soon as one is done
      --timeout <TIMEOUT>  Wait at most this many seconds
      --json               
  -h, --help               Print help
```

## `berth task ls`

```text
List

Usage: berth task ls [OPTIONS]

Options:
      --run <RUN>  
      --json       
  -h, --help       Print help
```

## `berth layout`

```text
Layout templates: save a window's splits and what runs in each, then open them in another directory

Usage: berth layout <COMMAND>

Commands:
  save  Save the current window (the one containing the pane when run in a pane); directories under --dir (default: the current directory) are saved as relative
  open  Open a new window from a template, with a new pane per split; relative directories are based on --dir (default: the current directory)
  ls    
  rm    
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth layout save`

```text
Save the current window (the one containing the pane when run in a pane); directories under --dir (default: the current directory) are saved as relative

Usage: berth layout save [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --dir <DIR>  
  -h, --help       Print help
```

## `berth layout open`

```text
Open a new window from a template, with a new pane per split; relative directories are based on --dir (default: the current directory)

Usage: berth layout open [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --dir <DIR>  
  -h, --help       Print help
```

## `berth layout ls`

```text
Usage: berth layout ls

Options:
  -h, --help  Print help
```

## `berth layout rm`

```text
Usage: berth layout rm <NAME>

Arguments:
  <NAME>  

Options:
  -h, --help  Print help
```

## `berth run`

```text
Run a quick command ([[commands]] in berth.toml or config.toml): berth run name arg=value…; lists them without a name

Usage: berth run [OPTIONS] [NAME [ARG=VALUE]]...

Arguments:
  [NAME [ARG=VALUE]]...  

Options:
      --list       Only list them
      --dir <DIR>  Which directory (default: the current directory)
      --yes        Already reviewed: approve the repository's commands
      --json       
  -h, --help       Print help
```

## `berth update`

```text
Check GitHub for a newer version (check only, no download)

Usage: berth update

Options:
  -h, --help  Print help
```

## `berth tab`

```text
Tabs: terminal, changes and file tabs of a workspace (inside a pane only its own workspace)

Usage: berth tab <COMMAND>

Commands:
  ls      List a workspace's tabs (* is the current one)
  new     Open a terminal tab (a shell without a command), or a changes tab with --review; prints the tab id and pane id
  open    Open a read-only file tab: a path, optionally with :line
  select  Switch to this tab
  close   Close this tab (panes in a terminal tab close with it, undoable)
  rename  Name a tab ("" clears it, back to the automatic name)
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth tab ls`

```text
List a workspace's tabs (* is the current one)

Usage: berth tab ls [OPTIONS]

Options:
      --workspace <WORKSPACE>  Which workspace (default: the pane's workspace when run in a pane, else found from the current directory)
      --json                   
  -h, --help                   Print help
```

## `berth tab new`

```text
Open a terminal tab (a shell without a command), or a changes tab with --review; prints the tab id and pane id

Usage: berth tab new [OPTIONS] [-- <CMD>...]

Arguments:
  [CMD]...  

Options:
      --workspace <WORKSPACE>  
      --review <REVIEW>        Open a tab showing this pane's changes
  -h, --help                   Print help
```

## `berth tab open`

```text
Open a read-only file tab: a path, optionally with :line

Usage: berth tab open [OPTIONS] <FILE>

Arguments:
  <FILE>  

Options:
      --workspace <WORKSPACE>  
  -h, --help                   Print help
```

## `berth tab select`

```text
Switch to this tab

Usage: berth tab select <TAB>

Arguments:
  <TAB>  

Options:
  -h, --help  Print help
```

## `berth tab close`

```text
Close this tab (panes in a terminal tab close with it, undoable)

Usage: berth tab close <TAB>

Arguments:
  <TAB>  

Options:
  -h, --help  Print help
```

## `berth tab rename`

```text
Name a tab ("" clears it, back to the automatic name)

Usage: berth tab rename <TAB> <TITLE>

Arguments:
  <TAB>    
  <TITLE>  

Options:
  -h, --help  Print help
```

## `berth workspace`

```text
Workspaces: worktrees or plain directories, each with its own row of tabs

Usage: berth workspace <COMMAND>

Commands:
  ls     List all workspaces
  level  Change the autonomy level: careful (default), normal (Chat writes files without asking), free (terminals open without asking, repository commands run without approval). Not allowed from inside a pane
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth workspace ls`

```text
List all workspaces

Usage: berth workspace ls [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth workspace level`

```text
Change the autonomy level: careful (default), normal (Chat writes files without asking), free (terminals open without asking, repository commands run without approval). Not allowed from inside a pane

Usage: berth workspace level <WORKSPACE> <LEVEL>

Arguments:
  <WORKSPACE>  
  <LEVEL>      

Options:
  -h, --help  Print help
```

## `berth theme`

```text
Interface themes: list them, or import theme files from other apps (iTerm2, Ghostty, base16, Warp)

Usage: berth theme <COMMAND>

Commands:
  ls      List all themes (* is the one in use)
  import  Import a theme file into themes/ in the config directory (format detected from content)
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth theme ls`

```text
List all themes (* is the one in use)

Usage: berth theme ls

Options:
  -h, --help  Print help
```

## `berth theme import`

```text
Import a theme file into themes/ in the config directory (format detected from content)

Usage: berth theme import <FILE>

Arguments:
  <FILE>  Theme file

Options:
  -h, --help  Print help
```

## `berth style`

```text
Interface styles (layout and shape): list, import, export style files

Usage: berth style <COMMAND>

Commands:
  ls      List all styles (* is the one in use)
  import  Import a style file into styles/ in the config directory
  export  Save a style (built-in ones too) to a file; without a file name, print it
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth style ls`

```text
List all styles (* is the one in use)

Usage: berth style ls

Options:
  -h, --help  Print help
```

## `berth style import`

```text
Import a style file into styles/ in the config directory

Usage: berth style import <FILE>

Arguments:
  <FILE>  Style file (.toml)

Options:
  -h, --help  Print help
```

## `berth style export`

```text
Save a style (built-in ones too) to a file; without a file name, print it

Usage: berth style export <NAME> [FILE]

Arguments:
  <NAME>  Name of the style
  [FILE]  Write to this file

Options:
  -h, --help  Print help
```

## `berth events`

```text
Event stream of state changes (NDJSON with seq): pane.added/removed/state/exited, attention.added, feed.added/answered, worktree.added/removed. Prints events_lost and exits (code 5) when the connection drops

Usage: berth events [OPTIONS]

Options:
      --filter <FILTER>  Only these types (comma separated; `pane.*` for a family)
  -h, --help             Print help
```

## `berth mcp`

```text
MCP server (stdio): let MCP clients such as Claude Desktop or Cursor drive Berth

Usage: berth mcp

Options:
  -h, --help  Print help
```

## `berth ai`

```text
Model providers and agent CLIs: status, model lists, connection tests, keys (all on this machine)

Usage: berth ai <COMMAND>

Commands:
  status  Status of each provider: installed or not, version, credentials (never the key, only its last 4 characters)
  models  List the provider's models (calls its free model-list endpoint)
  test    Test the connection (only calls the model-list endpoint, costs nothing)
  key     Store or delete a key (kept in the system keychain)
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth ai status`

```text
Status of each provider: installed or not, version, credentials (never the key, only its last 4 characters)

Usage: berth ai status [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth ai models`

```text
List the provider's models (calls its free model-list endpoint)

Usage: berth ai models [OPTIONS] <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
      --base-url <BASE_URL>  Override the API base URL (proxy, private deployment)
      --json                 
  -h, --help                 Print help
```

## `berth ai test`

```text
Test the connection (only calls the model-list endpoint, costs nothing)

Usage: berth ai test [OPTIONS] <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
      --base-url <BASE_URL>  Override the API base URL (proxy, private deployment)
      --json                 
  -h, --help                 Print help
```

## `berth ai key`

```text
Store or delete a key (kept in the system keychain)

Usage: berth ai key <COMMAND>

Commands:
  set   Store a key: reads one line from standard input (keys are never accepted as arguments); an empty line deletes it
  rm    Delete the stored key
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth ai key set`

```text
Store a key: reads one line from standard input (keys are never accepted as arguments); an empty line deletes it

Usage: berth ai key set <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
  -h, --help  Print help
```

## `berth ai key rm`

```text
Delete the stored key

Usage: berth ai key rm <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
  -h, --help  Print help
```

## `berth acp-api`

```text
Built-in API agent (ACP over stdio): start it in a Chat pane with `berth chat new --api`; see `berth ai status` for providers

Usage: berth acp-api [OPTIONS] --provider <PROVIDER>

Options:
      --provider <PROVIDER>  Provider (for example claude, openai, deepseek, ollama)
      --model <MODEL>        
      --effort <EFFORT>      How hard to think: low / medium / high / xhigh / max [default: medium]
      --base-url <BASE_URL>  Override the API base URL (proxy, private deployment)
  -h, --help                 Print help
```

## `berth acp-claude`

```text
Built-in Claude API agent (same as `berth acp-api --provider claude`); credentials come from ANTHROPIC_API_KEY or ant auth login

Usage: berth acp-claude [OPTIONS]

Options:
      --model <MODEL>    [default: claude-opus-5-6]
      --effort <EFFORT>  How hard to think: low / medium / high / xhigh / max [default: medium]
  -h, --help             Print help
```

## `berth schema`

```text
Machine-readable command description (JSON): subcommands, arguments, defaults; give a path for one command (e.g. `berth schema pane prompt`)

Usage: berth schema [PATH]...

Arguments:
  [PATH]...  

Options:
  -h, --help  Print help
```

## `berth doctor`

```text
Diagnostics: version, config, daemon, skill, the window's GPU, crash records, recent errors (read-only; doesn't start the daemon)

Usage: berth doctor [OPTIONS]

Options:
      --save <SAVE>  Also write the ends of several logs into this file (home directory and user name replaced); whether to send it is up to you
  -h, --help         Print help
```

## `berth skill`

```text
Install the skill that teaches agents to use berth (writes ~/.claude/skills/berth/SKILL.md etc.)

Usage: berth skill <COMMAND>

Commands:
  install  Install (claude by default, plus codex if configured)
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth skill install`

```text
Install (claude by default, plus codex if configured)

Usage: berth skill install [OPTIONS]

Options:
      --agent <AGENT>  
  -h, --help           Print help
```

## `berth inbox`

```text
Inbox: list (newest first); subcommands mark read / unread

Usage: berth inbox [OPTIONS] [COMMAND]

Commands:
  read    Mark as read
  unread  Mark as unread (back one turn)
  help    Print this message or the help of the given subcommand(s)

Options:
      --unread  Only unread
      --json    
      --follow  After listing, keep printing new items
  -h, --help    Print help
```

## `berth inbox read`

```text
Mark as read

Usage: berth inbox read <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth inbox unread`

```text
Mark as unread (back one turn)

Usage: berth inbox unread <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth notify`

```text
Add a notification to the inbox (--pane defaults to $BERTH_PANE_ID)

Usage: berth notify [OPTIONS] [TITLE] [BODY]

Arguments:
  [TITLE]  
  [BODY]   

Options:
      --pane <PANE>  
      --test         Instead of notifying: run the configured `[notify] command` once with a fake notification and report whether it worked
  -h, --help         Print help
```

## `berth open`

```text
Open a link with Berth (BROWSER in panes points here); without a Berth window only http(s) is opened

Usage: berth open <URLS>...

Arguments:
  <URLS>...  

Options:
  -h, --help  Print help
```

## `berth claude-teams`

```text
Start Claude Code in agent teams mode: each teammate opens as a Berth pane (only inside a Berth pane)

Usage: berth claude-teams [ARGS]...

Arguments:
  [ARGS]...  Arguments passed to claude as they are

Options:
  -h, --help  Print help
```

## `berth ls`

```text
List panes

Usage: berth ls [OPTIONS]

Options:
      --json                 
      --worktree <WORKTREE>  Only this worktree's (id, path or branch name)
  -h, --help                 Print help
```

## `berth pane`

```text
Manage panes

Usage: berth pane <COMMAND>

Commands:
  new         Create a pane (runs $SHELL / %COMSPEC% by default) and print its id
  close       Close a pane (ends its process tree)
  undo-close  Restore a just-closed pane (closed in a window or with `close --undo`); without a name, the most recent
  sleep       Put an idle agent to rest: stop the process to save memory, keeping the screen; waking resumes the session. Refused when there are unread items, queued text, listening ports, or a window showing it
  wake        Wake a resting pane
  rename      Name a pane (shown in the sidebar, over the program's title); "" clears it
  send        Send input to a pane
  prompt      Hand text to the agent in a pane (paste and Enter); --wait returns when the turn is done (turn, state, last lines)
  capture     Text on the current screen
  resize      Resize a pane
  help        Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth pane new`

```text
Create a pane (runs $SHELL / %COMSPEC% by default) and print its id

Usage: berth pane new [OPTIONS] [-- <CMD>...]

Arguments:
  [CMD]...  

Options:
      --cwd <CWD>            
      --worktree <WORKTREE>  Open in this worktree (id, path or branch name)
      --size <SIZE>          COLSxROWS; defaults to the current terminal size
      --tab <TAB>            Put it in this terminal tab (split right of its current pane); without it, a new tab
  -h, --help                 Print help
```

## `berth pane close`

```text
Close a pane (ends its process tree)

Usage: berth pane close [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --grace <GRACE>  Grace period, e.g. 500ms, 2s [default: 2s]
      --undo           Keep it for a while ([pane] undo_close_secs) so `berth pane undo-close` can restore it
  -h, --help           Print help
```

## `berth pane undo-close`

```text
Restore a just-closed pane (closed in a window or with `close --undo`); without a name, the most recent

Usage: berth pane undo-close [PANE]

Arguments:
  [PANE]  

Options:
  -h, --help  Print help
```

## `berth pane sleep`

```text
Put an idle agent to rest: stop the process to save memory, keeping the screen; waking resumes the session. Refused when there are unread items, queued text, listening ports, or a window showing it

Usage: berth pane sleep <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth pane wake`

```text
Wake a resting pane

Usage: berth pane wake <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth pane rename`

```text
Name a pane (shown in the sidebar, over the program's title); "" clears it

Usage: berth pane rename <PANE> <NAME>

Arguments:
  <PANE>  
  <NAME>  

Options:
  -h, --help  Print help
```

## `berth pane send`

```text
Send input to a pane

Usage: berth pane send [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --text <TEXT>  
      --stdin        Send after reading standard input
      --raw <RAW>    Hex bytes
      --enter        Append Enter at the end
  -h, --help         Print help
```

## `berth pane prompt`

```text
Hand text to the agent in a pane (paste and Enter); --wait returns when the turn is done (turn, state, last lines)

Usage: berth pane prompt [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --text <TEXT>        
      --stdin              Send after reading standard input
      --wait               Wait for the agent to finish the turn (done, error, or stopped for confirmation)
      --timeout <TIMEOUT>  Seconds to wait at most (default 600) [default: 600]
      --json               
  -h, --help               Print help
```

## `berth pane capture`

```text
Text on the current screen

Usage: berth pane capture [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --lines <LINES>  Only the last N lines (0 = the whole screen) [default: 0]
  -h, --help           Print help
```

## `berth pane resize`

```text
Resize a pane

Usage: berth pane resize <PANE> <SIZE>

Arguments:
  <PANE>  
  <SIZE>  

Options:
  -h, --help  Print help
```

## `berth cp`

```text
Copy files or directories between this machine and a remote: berth cp ./a dev:~/x, berth cp dev:~/log ./

Usage: berth cp <ARGS> <ARGS>...

Arguments:
  <ARGS> <ARGS>...  Sources… target; remote ones are <remote>:<path> (relative to the remote HOME)

Options:
  -h, --help  Print help
```

## `berth forward`

```text
Forward a remote port to this machine: berth forward dev 3000[:8080] (runs in the foreground, Ctrl-C to stop)

Usage: berth forward <NAME> <PORT>

Arguments:
  <NAME>  name of a [[remote]] in the config
  <PORT>  <remote port>[:<local port>]

Options:
  -h, --help  Print help
```

## `berth remote`

```text
Remote machine ([[remote]] in the config)

Usage: berth remote <COMMAND>

Commands:
  install  Install the same version of Berth on a remote over SSH (~/.local/share/berth/bin/<version>/)
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth remote install`

```text
Install the same version of Berth on a remote over SSH (~/.local/share/berth/bin/<version>/)

Usage: berth remote install [OPTIONS] <NAME>

Arguments:
  <NAME>  name of a [[remote]] in the config

Options:
      --from <FROM>  Remote package (berth-<version>-<arch>-linux.tar.gz); defaults to the one bundled with the app
  -h, --help         Print help
```
