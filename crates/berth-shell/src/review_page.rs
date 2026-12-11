//! 审查窗口要画的内容（S3b）：与平台无关的纯数据。应用层从 `berth_ui_model::review::Page` 照搬过来，
//! 外壳只管画、把点击变成 [`ReviewAction`]。

/// 发送按钮的样子。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SendButton {
    /// 「发送给 agent (K)」
    Send(usize),
    /// 「等 agent 空闲后发送…」与「取消」
    Pending,
    #[default]
    Nothing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub base: String,
    pub can_prev: bool,
    pub can_next: bool,
    pub branch: String,
    pub send: SendButton,
    pub can_undo: bool,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub path: String,
    pub label: String,
    pub selected: bool,
    pub uncaptured: bool,
}

/// diff 行的底色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Add,
    Del,
    Ctx,
    /// `\ No newline at end of file`
    Meta,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyRow {
    FileTitle {
        path: String,
    },
    HunkTitle {
        index: usize,
        header: String,
        reverted: bool,
    },
    Line {
        key: String,
        old: String,
        new: String,
        sign: char,
        text: String,
        tone: Tone,
        new_line: Option<u32>,
    },
    Input {
        key: String,
        seed: String,
    },
    Card {
        id: u64,
        place: String,
        text: String,
        state: String,
        resolved: bool,
    },
    Others,
    Snippet(String),
    Note(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub header: Header,
    pub files: Vec<FileRow>,
    pub body: Vec<BodyRow>,
}

/// 基准按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewBase {
    Latest,
    Uncommitted,
    Branch,
}

/// 审查窗口里的点击与输入。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewAction {
    SelectFile(String),
    SetBase(ReviewBase),
    PrevTurn,
    NextTurn,
    Refresh,
    ClickLine { path: String, new_line: u32 },
    AnnotateFile(String),
    EditAnnotation(u64),
    Save(String),
    Cancel,
    Remove(u64),
    Resolve(u64, bool),
    Send,
    CancelSend,
    Revert { path: String, hunk: usize },
    Undo,
}

/// 一行 diff 的文字：`旧行号 新行号 符号 内容`（行号右对齐）。
pub fn line_text(old: &str, new: &str, sign: char, text: &str) -> String {
    format!("{old:>5} {new:>5} {sign} {text}")
}

#[cfg(test)]
mod tests {
    use super::line_text;

    #[test]
    fn line_numbers_are_right_aligned() {
        assert_eq!(line_text("", "12", '+', "x"), "         12 + x");
        assert_eq!(line_text("3", "3", ' ', ""), "    3     3   ");
    }
}
