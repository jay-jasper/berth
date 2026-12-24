//! Berth 的 git 引擎（S3a 规格 5.2–5.6）：给一个目录，找到它的 git 工作区，往 Berth 自己的影子仓库里
//! 拍快照、记录回合、算 diff。全部经 `git` 命令行；用户仓库只读。API 同步阻塞，调用方放进阻塞线程池。

mod blame;
mod cmd;
mod diff;
mod hunk;
mod include;
mod shadow;
mod snapshot;
pub mod testdirs;
mod turns;
mod worktree;
mod worktrees;

pub use blame::{BLAME_LINES, BLAME_TURNS, Origin};
pub use cmd::{Git, GitError, MIN_VERSION};
pub use diff::{Diff, EMPTY_TREE, FileDiff, FileStatus, MAX_PATCH};
pub use hunk::{FilePatch, Hunk, PatchKind, parse_file_patch, single_hunk_patch};
pub use include::{
    INCLUDE_MAX_BYTES, INCLUDE_MAX_ENTRIES, IncludePlan, changed_local_files, clone_dir,
    copy_included, hash_files, include_plan, link_shared,
};
pub use shadow::{Shadow, Worktree, locate};
pub use snapshot::{Capture, MAX_FILE, Reason, SECRET_PATTERNS, Snapshot, Uncaptured};
pub use turns::{KEEP_TURNS, Turn, TurnMeta, overlapping};
pub use worktrees::{
    WorktreeInfo, add_worktree, branch_exists, check_branch_name, default_branch,
    default_worktree_path, delete_branch, dirty_files, head_short, is_merged, list_files,
    list_worktrees, main_root, remove_worktree,
};
