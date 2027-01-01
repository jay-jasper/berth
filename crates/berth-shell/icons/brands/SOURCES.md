# 供应商标记的来源筛查（2027-01-01）

Berth 的设置页、侧栏给每个 AI 供应商画一个**带色圆角方块 + 字母**（颜色、字母在 `crates/berth-client/src/ai/catalog.rs` 的 `tile`）。
不用各家的官方标志：下面是筛查结果——几乎每家都要求事先授权，或者没有写明第三方软件能不能用它的标志来标明「兼容 / 集成」。
只用名字（文字）标明是哪一家，不暗示背书。以后某家的条款明确允许、且拿到了官方素材，再换上并在这里记一行。

| id | 品牌 | 品牌 / 条款页 | 结论 |
|---|---|---|---|
| `claude` `claude-bedrock` `claude-vertex` `claude-foundry` `claude-code` | Anthropic / Claude | https://www.anthropic.com/legal（Trademark guidelines） | 需事先批准：不用 |
| `openai` `codex` | OpenAI | https://openai.com/brand/ | 用标志一般需许可：不用 |
| `gemini` `gemini-cli` | Google | https://about.google/brand-resource-center/rules/ | 需明确许可：不用 |
| `deepseek` | DeepSeek | https://cdn.deepseek.com/policies/en-US/deepseek-terms-of-use.html | 条款要求许可：不用 |
| `moonshot` `kimi` | Moonshot AI | https://www.kimi.ai/policies/logo-usage-terms | 限编辑 / 非商业：不用 |
| `dashscope` `qwen-code` | Alibaba Cloud / Qwen | https://qwen.ai/termsservice | 需书面同意：不用 |
| `zhipu` | 智谱 / Z.ai | https://docs.z.ai/legal-agreement/terms-of-use | 需书面同意：不用 |
| `ark` | 火山引擎 / 豆包 | https://www.volcengine.com/docs/82379/2120894 | 仅授权伙伴：不用 |
| `xai` | xAI | https://x.ai/legal/terms-of-service | 需许可：不用 |
| `mistral` | Mistral AI | https://mistral.ai/brand/ | 有素材包，兼容用途未写明：不用 |
| `groq` | Groq | https://console.groq.com/docs/badge | 只有「Powered by Groq」徽章：不用 |
| `openrouter` | OpenRouter | https://openrouter.ai/brand | 有素材包，兼容用途未写明：不用 |
| `ollama` | Ollama | https://ollama.com/terms | 需事先许可：不用 |
| `lmstudio` | LM Studio | https://lmstudio.ai/brand | 有素材包，不得暗示背书：暂不用 |
| `opencode` | OpenCode | https://opencode.ai/brand | 有素材包，不得暗示背书：暂不用 |
| `goose` | Goose（AAIF） | https://github.com/aaif-goose/goose | 未找到标志条款：不用 |
| `cursor` | Cursor | https://cursor.com/brand | 兼容用途未写明：不用 |
| `copilot` | GitHub Copilot | https://brand.github.com/ | Copilot 标志用途不清：不用 |
| `amp` | Sourcegraph Amp | https://ampcode.com/press-kit | 未写条款：不用 |
| `aider` | Aider | https://aider.chat/ | 未找到品牌条款：不用 |
| `crush` | Charm Crush | https://github.com/charmbracelet/crush/blob/main/LICENSE.md | 不授予商标权：不用 |
| `auggie` | Augment Code | https://www.augmentcode.com/ | 未找到素材与条款：不用 |
