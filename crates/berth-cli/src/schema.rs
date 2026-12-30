//! `berth schema [CMD…]`：机器可读的命令说明（JSON）——每个子命令的名字、说明、参数（长名、是否必填、
//! 取不取值、可选值、默认值）。由 clap 的命令定义导出，和真实的命令行一致；agent、外部脚本据此调用。

use serde_json::{Value, json};

/// 一个命令（连同它的子命令）的说明。
pub fn describe(cmd: &clap::Command) -> Value {
    let args: Vec<Value> = cmd
        .get_arguments()
        .filter(|a| !matches!(a.get_id().as_str(), "help" | "version"))
        .map(|a| {
            let takes_value = a.get_action().takes_values();
            json!({
                "name": a.get_id().as_str(),
                "long": a.get_long(),
                "short": a.get_short().map(String::from),
                "positional": a.is_positional(),
                "required": a.is_required_set(),
                "takes_value": takes_value,
                "multiple": matches!(a.get_action(), clap::ArgAction::Append),
                "values": a.get_possible_values().iter().map(|v| v.get_name().to_string()).collect::<Vec<_>>(),
                "default": a.get_default_values().iter().map(|v| v.to_string_lossy().into_owned()).collect::<Vec<_>>(),
                "help": a.get_help().map(|h| h.to_string()),
            })
        })
        .collect();
    let subcommands: Vec<Value> = cmd
        .get_subcommands()
        .filter(|s| s.get_name() != "help")
        .map(describe)
        .collect();
    json!({
        "name": cmd.get_name(),
        "about": cmd.get_about().map(|h| h.to_string()),
        "args": args,
        "subcommands": subcommands,
    })
}

/// 沿 `path`（如 `["pane", "prompt"]`）找到那个子命令；找不到是 None。
pub fn find<'a>(root: &'a clap::Command, path: &[String]) -> Option<&'a clap::Command> {
    path.iter()
        .try_fold(root, |c, name| c.find_subcommand(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn schema_describes_real_commands() {
        let root = crate::cli::Cli::command();
        let all = describe(&root);
        assert_eq!(all["name"], "berth");
        let names: Vec<&str> = all["subcommands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert!(
            names.contains(&"pane") && names.contains(&"events"),
            "{names:?}"
        );
        let prompt = find(&root, &["pane".into(), "prompt".into()]).expect("pane prompt");
        let d = describe(prompt);
        let args = d["args"].as_array().unwrap();
        let wait = args.iter().find(|a| a["name"] == "wait").expect("--wait");
        assert_eq!(wait["long"], "wait");
        assert_eq!(wait["takes_value"], false);
        let timeout = args.iter().find(|a| a["name"] == "timeout").unwrap();
        assert_eq!(timeout["default"], json!(["600"]));
        assert!(find(&root, &["nope".into()]).is_none());
    }
}
