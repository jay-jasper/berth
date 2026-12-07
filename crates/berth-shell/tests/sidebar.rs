use berth_shell::layout::Layout;
use berth_shell::nsh_view::sidebar_width;
use berth_shell::types::SlotId;

#[test]
fn sidebar_shows_before_any_layout() {
    // GPU 初始化失败时 setup 不会下发布局；侧栏仍要显示，状态文字才看得见。
    assert_eq!(sidebar_width(None), Some(200.0));
}

#[test]
fn sidebar_follows_the_layout() {
    let mut l = Layout::two_panes(SlotId(1), SlotId(2));
    assert_eq!(sidebar_width(Some(&l)), Some(200.0));
    l.sidebar_pt = None;
    assert_eq!(sidebar_width(Some(&l)), None);
}
