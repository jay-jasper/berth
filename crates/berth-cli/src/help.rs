//! 命令行帮助的中英两种：clap 的说明来自 cli.rs 的文档注释（中文）；英文时按 en-cli.toml 换掉。

use clap::Command;

/// 命令树里每一条说明换成当前语言的。
pub fn translate(cmd: Command) -> Command {
    let mut cmd = cmd.mut_args(|a| {
        let help = a.get_help().map(|h| h.to_string());
        let long = a.get_long_help().map(|h| h.to_string());
        let a = match help {
            Some(h) => a.help(berth_i18n::lookup(&h)),
            None => a,
        };
        match long {
            Some(h) => a.long_help(berth_i18n::lookup(&h)),
            None => a,
        }
    });
    if let Some(about) = cmd.get_about().map(|s| s.to_string()) {
        cmd = cmd.about(berth_i18n::lookup(&about));
    }
    if let Some(long) = cmd.get_long_about().map(|s| s.to_string()) {
        cmd = cmd.long_about(berth_i18n::lookup(&long));
    }
    cmd.mut_subcommands(translate)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use clap::CommandFactory;

    fn collect(cmd: &clap::Command, out: &mut BTreeSet<String>) {
        for s in [cmd.get_about(), cmd.get_long_about()]
            .into_iter()
            .flatten()
        {
            out.insert(s.to_string());
        }
        for a in cmd.get_arguments() {
            for s in [a.get_help(), a.get_long_help()].into_iter().flatten() {
                out.insert(s.to_string());
            }
        }
        for sub in cmd.get_subcommands() {
            collect(sub, out);
        }
    }

    #[test]
    fn every_help_text_has_english() {
        let mut used = BTreeSet::new();
        collect(&crate::cli::Cli::command(), &mut used);
        let table: std::collections::BTreeMap<String, String> =
            berth_i18n::cli_table().into_iter().collect();
        let missing: Vec<&String> = used.iter().filter(|k| !table.contains_key(*k)).collect();
        let esc = |s: &str| {
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
        };
        let shown: Vec<String> = missing.iter().map(|k| format!("\"{}\"", esc(k))).collect();
        assert!(missing.is_empty(), "no English for:\n{}", shown.join("\n"));
        let stale: Vec<&String> = table.keys().filter(|k| !used.contains(*k)).collect();
        assert!(stale.is_empty(), "unused entries in en-cli.toml: {stale:?}");
    }
}
