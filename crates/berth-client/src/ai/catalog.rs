//! 供应商目录：agent 命令行（Berth 启动的程序）与模型 API（内置 agent 直接调）。

/// 哪一类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Agent,
    Api,
}

/// 模型 API 走哪条线路。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wire {
    Anthropic,
    /// Claude 在云平台上：`bedrock`、`vertex`、`foundry`。
    AnthropicPlatform(&'static str),
    OpenAi,
}

#[derive(Clone, Copy, Debug)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub class: Class,
    /// agent 命令行的可执行文件名（按顺序找第一个）。
    pub exe: &'static [&'static str],
    /// 认这家的其它程序名前缀（ACP 适配器之类，如 `claude-code-acp`）。
    pub aliases: &'static [&'static str],
    pub version_args: &'static [&'static str],
    /// 进 Chat 的 ACP 启动命令（None = 只能在终端 pane 里用）。
    pub acp: Option<&'static [&'static str]>,
    pub wire: Option<Wire>,
    /// OpenAI 兼容的接口地址（到 `/chat/completions` 之前）。
    pub base_url: &'static str,
    /// 认的 key 环境变量（按顺序）。
    pub env: &'static [&'static str],
    /// 本机的模型服务（不要 key）。
    pub local: bool,
    /// 怎么安装 / 登录（给人看的一句，命令原样）。
    pub login_hint: &'static str,
    pub docs: &'static str,
    /// 没有品牌图标时的方块：颜色、首字母。
    pub tile: (u32, char),
}

#[allow(clippy::too_many_arguments)] // 表格一行一家，按位置读最清楚
const fn agent(
    id: &'static str,
    name: &'static str,
    exe: &'static [&'static str],
    aliases: &'static [&'static str],
    version_args: &'static [&'static str],
    acp: Option<&'static [&'static str]>,
    login_hint: &'static str,
    docs: &'static str,
    tile: (u32, char),
) -> Provider {
    Provider {
        id,
        name,
        class: Class::Agent,
        exe,
        aliases,
        version_args,
        acp,
        wire: None,
        base_url: "",
        env: &[],
        local: false,
        login_hint,
        docs,
        tile,
    }
}

#[allow(clippy::too_many_arguments)]
const fn api(
    id: &'static str,
    name: &'static str,
    wire: Wire,
    base_url: &'static str,
    env: &'static [&'static str],
    local: bool,
    login_hint: &'static str,
    docs: &'static str,
    tile: (u32, char),
) -> Provider {
    Provider {
        id,
        name,
        class: Class::Api,
        exe: &[],
        aliases: &[],
        version_args: &[],
        acp: None,
        wire: Some(wire),
        base_url,
        env,
        local,
        login_hint,
        docs,
        tile,
    }
}

// 2027-01-01 按各家官方文档核对（来源见每项的 docs；ACP 启动方式另见 agentclientprotocol.com 的 agent 列表）。
static PROVIDERS: &[Provider] = &[
    // —— 模型 API ——
    api(
        "claude",
        "Claude",
        Wire::Anthropic,
        "",
        &["ANTHROPIC_API_KEY"],
        false,
        "ant auth login",
        "https://platform.claude.com/docs",
        (0xd97757, 'C'),
    ),
    api(
        "claude-bedrock",
        "Claude on Amazon Bedrock",
        Wire::AnthropicPlatform("bedrock"),
        "",
        &[],
        false,
        "aws configure",
        "https://platform.claude.com/docs/en/build-with-claude/claude-on-amazon-bedrock",
        (0xd97757, 'C'),
    ),
    api(
        "claude-vertex",
        "Claude on Google Cloud Vertex AI",
        Wire::AnthropicPlatform("vertex"),
        "",
        &[],
        false,
        "gcloud auth application-default login",
        "https://platform.claude.com/docs/en/build-with-claude/claude-on-vertex-ai",
        (0xd97757, 'C'),
    ),
    api(
        "claude-foundry",
        "Claude in Microsoft Foundry",
        Wire::AnthropicPlatform("foundry"),
        "",
        &[],
        false,
        "az login",
        "https://platform.claude.com/docs/en/build-with-claude/claude-in-microsoft-foundry",
        (0xd97757, 'C'),
    ),
    api(
        "openai",
        "OpenAI",
        Wire::OpenAi,
        "https://api.openai.com/v1",
        &["OPENAI_API_KEY"],
        false,
        "",
        "https://developers.openai.com/api/reference",
        (0x10a37f, 'O'),
    ),
    api(
        "gemini",
        "Google Gemini",
        Wire::OpenAi,
        "https://generativelanguage.googleapis.com/v1beta/openai/",
        &["GEMINI_API_KEY"],
        false,
        "",
        "https://aistudio.google.com/docs/openai",
        (0x4285f4, 'G'),
    ),
    api(
        "deepseek",
        "DeepSeek",
        Wire::OpenAi,
        "https://api.deepseek.com",
        &["DEEPSEEK_API_KEY"],
        false,
        "",
        "https://api-docs.deepseek.com/",
        (0x4d6bfe, 'D'),
    ),
    api(
        "moonshot",
        "Moonshot (Kimi)",
        Wire::OpenAi,
        "https://api.moonshot.ai/v1",
        &["MOONSHOT_API_KEY"],
        false,
        "",
        "https://platform.kimi.ai/docs",
        (0x1f1f1f, 'K'),
    ),
    api(
        "dashscope",
        "阿里云百炼 (Qwen)",
        Wire::OpenAi,
        "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        &["DASHSCOPE_API_KEY"],
        false,
        "",
        "https://www.alibabacloud.com/help/en/model-studio/compatibility-of-openai-with-dashscope",
        (0x615ced, 'Q'),
    ),
    api(
        "zhipu",
        "智谱 (Z.ai)",
        Wire::OpenAi,
        "https://api.z.ai/api/paas/v4",
        &["ZAI_API_KEY", "ZHIPUAI_API_KEY"],
        false,
        "",
        "https://docs.z.ai/guides/develop/openai/python",
        (0x3859ff, 'Z'),
    ),
    api(
        "ark",
        "火山方舟 (Doubao)",
        Wire::OpenAi,
        "https://ark.cn-beijing.volces.com/api/v3",
        &["ARK_API_KEY"],
        false,
        "",
        "https://www.volcengine.com/docs/82379/1330626",
        (0x1664ff, 'D'),
    ),
    api(
        "xai",
        "xAI",
        Wire::OpenAi,
        "https://api.x.ai/v1",
        &["XAI_API_KEY"],
        false,
        "",
        "https://docs.x.ai/",
        (0x3a3a3a, 'X'),
    ),
    api(
        "mistral",
        "Mistral",
        Wire::OpenAi,
        "https://api.mistral.ai/v1",
        &["MISTRAL_API_KEY"],
        false,
        "",
        "https://docs.mistral.ai/api/",
        (0xfa520f, 'M'),
    ),
    api(
        "groq",
        "Groq",
        Wire::OpenAi,
        "https://api.groq.com/openai/v1",
        &["GROQ_API_KEY"],
        false,
        "",
        "https://console.groq.com/docs/api-reference",
        (0xf55036, 'G'),
    ),
    api(
        "openrouter",
        "OpenRouter",
        Wire::OpenAi,
        "https://openrouter.ai/api/v1",
        &["OPENROUTER_API_KEY"],
        false,
        "",
        "https://openrouter.ai/docs",
        (0x6467f2, 'R'),
    ),
    api(
        "ollama",
        "Ollama",
        Wire::OpenAi,
        "http://localhost:11434/v1",
        &[],
        true,
        "ollama serve",
        "https://docs.ollama.com/api/openai-compatibility",
        (0x5a5a5a, 'O'),
    ),
    api(
        "lmstudio",
        "LM Studio",
        Wire::OpenAi,
        "http://localhost:1234/v1",
        &[],
        true,
        "lms server start",
        "https://lmstudio.ai/docs/developer/openai-compat",
        (0x4f46e5, 'L'),
    ),
    // —— agent 命令行 ——
    agent(
        "claude-code",
        "Claude Code",
        &["claude"],
        &["claude-agent-acp", "claude-code-acp"],
        &["--version"],
        Some(&["npx", "-y", "@agentclientprotocol/claude-agent-acp"]),
        "npm install -g @anthropic-ai/claude-code",
        "https://code.claude.com/docs",
        (0xd97757, 'C'),
    ),
    agent(
        "codex",
        "Codex",
        &["codex"],
        &["codex-acp"],
        &["--version"],
        Some(&["npx", "-y", "@agentclientprotocol/codex-acp"]),
        "npm install -g @openai/codex",
        "https://github.com/openai/codex",
        (0x10a37f, 'X'),
    ),
    agent(
        "gemini-cli",
        "Gemini CLI",
        &["gemini"],
        &[],
        &["--version"],
        Some(&["gemini", "--acp"]),
        "npm install -g @google/gemini-cli",
        "https://geminicli.com/docs/cli/acp-mode/",
        (0x4285f4, 'G'),
    ),
    agent(
        "opencode",
        "OpenCode",
        &["opencode"],
        &[],
        &["--version"],
        Some(&["opencode", "acp"]),
        "npm install -g opencode-ai",
        "https://opencode.ai/docs/cli/acp/",
        (0x2d2d2d, 'O'),
    ),
    agent(
        "qwen-code",
        "Qwen Code",
        &["qwen"],
        &[],
        &["--version"],
        Some(&["qwen", "--acp"]),
        "npm install -g @qwen-code/qwen-code",
        "https://qwenlm.github.io/qwen-code-docs/",
        (0x615ced, 'Q'),
    ),
    // 不问版本：官方仓库提醒有的版本 `--version` 会出问题。
    agent(
        "kimi",
        "Kimi Code",
        &["kimi"],
        &[],
        &[],
        Some(&["kimi", "acp"]),
        "",
        "https://moonshotai.github.io/kimi-code/en/reference/kimi-acp.html",
        (0x1f1f1f, 'K'),
    ),
    agent(
        "goose",
        "Goose",
        &["goose"],
        &[],
        &["--version"],
        Some(&["goose", "acp"]),
        "",
        "https://goose-docs.ai/docs/guides/goose-cli-commands",
        (0x3a3a3a, 'G'),
    ),
    agent(
        "cursor",
        "Cursor CLI",
        &["cursor-agent"],
        &[],
        &["--version"],
        Some(&["cursor-agent", "acp"]),
        "curl https://cursor.com/install -fsS | bash",
        "https://cursor.com/docs/cli",
        (0x1a1a1a, 'C'),
    ),
    agent(
        "copilot",
        "GitHub Copilot CLI",
        &["copilot"],
        &[],
        &["--version"],
        Some(&["copilot", "--acp"]),
        "npm install -g @github/copilot",
        "https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server",
        (0x24292f, 'C'),
    ),
    // 没有官方 ACP（只有社区适配器）：只在终端 pane 里用。
    agent(
        "amp",
        "Amp",
        &["amp"],
        &[],
        &["version"],
        None,
        "",
        "https://ampcode.com/docs/cli",
        (0xf34e3f, 'A'),
    ),
    agent(
        "aider",
        "Aider",
        &["aider"],
        &[],
        &["--version"],
        None,
        "python -m pip install aider-install && aider-install",
        "https://aider.chat/docs/",
        (0x14b014, 'A'),
    ),
    agent(
        "crush",
        "Crush",
        &["crush"],
        &[],
        &["--version"],
        Some(&["crush", "acp"]),
        "",
        "https://github.com/charmbracelet/crush",
        (0x6b50ff, 'C'),
    ),
    agent(
        "auggie",
        "Auggie",
        &["auggie"],
        &[],
        &["--version"],
        Some(&["auggie", "--acp"]),
        "npm install -g @augmentcode/auggie",
        "https://docs.augmentcode.com/cli/acp",
        (0x111111, 'A'),
    ),
];

pub fn providers() -> &'static [Provider] {
    PROVIDERS
}

pub fn find(id: &str) -> Option<&'static Provider> {
    providers().iter().find(|p| p.id == id)
}

/// 命令行是哪一家的 agent：看程序名；`npx`、`bunx` 这类包装看它运行的包（第一个不是选项的参数）。
/// 别的参数不看（`berth acp-api --provider claude` 不是 Claude Code）。
pub fn of_argv(argv: &[String]) -> Option<&'static Provider> {
    let base = |a: &str| {
        let n = a.rsplit(['/', '\\']).next().unwrap_or(a);
        n.strip_suffix(".exe").unwrap_or(n).to_string()
    };
    let first = base(argv.first()?);
    let runner = ["npx", "bunx", "pnpx", "uvx", "pnpm", "yarn", "dlx"].contains(&first.as_str());
    let target = match runner {
        true => argv[1..]
            .iter()
            .find(|a| !a.starts_with('-') && *a != "dlx" && *a != "exec")
            .map(|a| base(a))?,
        false => first,
    };
    let name = target.as_str();
    providers().iter().find(|p| {
        p.class == Class::Agent
            && (p.exe.contains(&name) || p.aliases.iter().any(|x| name.starts_with(x)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn ids_are_unique_and_lowercase() {
        let mut seen = std::collections::HashSet::new();
        for p in providers() {
            assert!(seen.insert(p.id), "duplicate {}", p.id);
            assert!(
                p.id.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{}",
                p.id
            );
        }
        assert!(providers().len() >= 28);
    }

    #[test]
    fn every_agent_has_an_exe_and_every_api_a_wire() {
        for p in providers() {
            match p.class {
                Class::Agent => assert!(!p.exe.is_empty(), "{}", p.id),
                Class::Api => {
                    let wire = p.wire.unwrap_or_else(|| panic!("{} has no wire", p.id));
                    if wire == Wire::OpenAi {
                        let u = p.base_url;
                        assert!(
                            u.starts_with("https://")
                                || u.starts_with("http://127.0.0.1")
                                || u.starts_with("http://localhost"),
                            "{}: {u}",
                            p.id
                        );
                        assert!(p.local || !p.env.is_empty(), "{} has no env", p.id);
                    }
                }
            }
        }
    }

    #[test]
    fn argv_is_recognised_through_wrappers() {
        let id = |a: &[&str]| of_argv(&v(a)).map(|p| p.id);
        assert_eq!(
            id(&["npx", "@zed-industries/claude-code-acp"]),
            Some("claude-code")
        );
        assert_eq!(id(&["/usr/local/bin/codex-acp"]), Some("codex"));
        assert_eq!(id(&["gemini", "--experimental-acp"]), Some("gemini-cli"));
        assert_eq!(id(&["vim"]), None);
        assert_eq!(
            id(&["npx", "-y", "@agentclientprotocol/claude-agent-acp"]),
            Some("claude-code")
        );
        // 内置 API agent 的参数里有供应商名：不算那家的 agent 命令行。
        assert_eq!(id(&["berth", "acp-api", "--provider", "claude"]), None);
        assert_eq!(id(&["my-wrapper", "--use", "gemini"]), None);
    }
}
