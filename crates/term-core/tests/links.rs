//! 超链接（OSC 8）：单元格记着自己属于哪个链接，内核只存不点（打开时的协议白名单在窗口层）。

use term_core::{TermEngine, Terminal};

fn term(s: &str) -> Terminal {
    let mut t = Terminal::new(20, 4);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

/// (x, y) 那一格的链接地址。
fn uri_at(t: &Terminal, x: u16, y: u16) -> Option<String> {
    let id = t.snapshot().cell(x, y).link();
    t.link(id).map(|l| l.uri.to_string())
}

const OPEN: &str = "\x1b]8;;https://example.com/a\x1b\\";
const CLOSE: &str = "\x1b]8;;\x1b\\";

#[test]
fn text_between_open_and_close_is_linked() {
    let t = term(&format!("ab{OPEN}cd{CLOSE}ef"));
    assert_eq!(uri_at(&t, 0, 0), None);
    assert_eq!(uri_at(&t, 2, 0).as_deref(), Some("https://example.com/a"));
    assert_eq!(uri_at(&t, 3, 0).as_deref(), Some("https://example.com/a"));
    assert_eq!(uri_at(&t, 4, 0), None);
    // BEL 结束的也认；链接跨行、跨属性变化都连着。
    let t = term("\x1b]8;;http://x/\x07a\r\n\x1b[1mb\x1b[0mc\x1b]8;;\x07d");
    assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://x/"));
    assert_eq!(uri_at(&t, 0, 1).as_deref(), Some("http://x/"));
    // SGR 0 不关链接（它不是图形属性）。
    assert_eq!(uri_at(&t, 1, 1).as_deref(), Some("http://x/"));
    assert_eq!(uri_at(&t, 2, 1), None);
}

#[test]
fn same_address_is_one_link_and_ids_tell_links_apart() {
    // 同一个地址（没有 id）是同一个链接；带不同 id 的是不同的链接，哪怕地址一样。
    let t = term(&format!(
        "{OPEN}a{CLOSE}b{OPEN}c{CLOSE}\x1b]8;id=1;https://example.com/a\x1b\\d\x1b]8;id=2;https://example.com/a\x1b\\e"
    ));
    let snap = t.snapshot();
    let link = |x: u16| snap.cell(x, 0).link();
    assert_ne!(link(0), 0);
    assert_eq!(link(1), 0);
    assert_eq!(link(0), link(2));
    assert_ne!(link(3), link(0));
    assert_ne!(link(3), link(4));
    assert_eq!(t.link(link(3)).unwrap().id, "1");
    assert_eq!(t.link(link(0)).unwrap().id, "");
    // 别的参数忽略；id 在几个参数里的位置不限。
    let t = term("\x1b]8;foo=bar:id=k:x=y;http://x/\x1b\\a");
    assert_eq!(t.link(t.snapshot().cell(0, 0).link()).unwrap().id, "k");
}

#[test]
fn erased_and_overwritten_cells_lose_the_link() {
    let t = term(&format!("{OPEN}abcd{CLOSE}\x1b[1;2H\x1b[X\x1b[1;3HZ"));
    assert!(uri_at(&t, 0, 0).is_some());
    assert_eq!(uri_at(&t, 1, 0), None);
    assert_eq!(uri_at(&t, 2, 0), None);
    assert!(uri_at(&t, 3, 0).is_some());
    // 擦出来的空白不带链接，即使当前开着链接。
    let t = term(&format!("{OPEN}\x1b[2Kx"));
    assert_eq!(uri_at(&t, 5, 0), None);
    assert!(uri_at(&t, 0, 0).is_some());
}

#[test]
fn bad_links_are_ignored() {
    // 太长的地址（> 2048 字节）、带控制字符的地址、缺分号的：不开链接，文字照常写。
    let long = "x".repeat(2049);
    for open in [
        format!("\x1b]8;;http://h/{long}\x1b\\"),
        "\x1b]8;;http://h/\tq\x1b\\".to_string(),
        "\x1b]8;http://h/\x1b\\".to_string(),
        "\x1b]8\x1b\\".to_string(),
    ] {
        let t = term(&format!("{open}a"));
        assert_eq!(uri_at(&t, 0, 0), None, "{:?}", &open[..open.len().min(30)]);
        assert_eq!(t.row_text(0).trim_end(), "a");
    }
    // 正好 2048 字节的可以。
    let ok = format!("http://h/{}", "x".repeat(2048 - 9));
    let t = term(&format!("\x1b]8;;{ok}\x1b\\a"));
    assert_eq!(uri_at(&t, 0, 0).unwrap().len(), 2048);
    // 不存在的编号、0 号：没有链接。
    assert!(t.link(0).is_none());
    assert!(t.link(9999).is_none());
}

#[test]
fn the_table_is_bounded_and_unused_links_are_reclaimed() {
    // 一万个不同的链接，每个只写一个字、都被后面的盖掉：表不会无限长，最后一个仍然可用。
    let mut t = Terminal::new(20, 4);
    for i in 0..10_000 {
        t.feed(
            format!("\x1b[1;1H\x1b]8;;http://h/{i}\x1b\\x").as_bytes(),
            &mut Vec::new(),
        );
    }
    assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://h/9999"));
    assert!(t.link_count() <= 4096, "{}", t.link_count());
    // 屏幕上还在用的链接不会被回收：写满一屏不同的链接，再造一万个用完即弃的。
    let mut t = Terminal::new(20, 4);
    for i in 0..80 {
        t.feed(
            format!("\x1b]8;;http://keep/{i}\x1b\\k").as_bytes(),
            &mut Vec::new(),
        );
    }
    t.feed(b"\x1b]8;;\x1b\\", &mut Vec::new());
    let before: Vec<Option<String>> = (0..20).map(|x| uri_at(&t, x, 1)).collect();
    for i in 0..10_000 {
        t.feed(
            format!("\x1b]8;;http://tmp/{i}\x1b\\\x1b]8;;\x1b\\").as_bytes(),
            &mut Vec::new(),
        );
    }
    let after: Vec<Option<String>> = (0..20).map(|x| uri_at(&t, x, 1)).collect();
    assert_eq!(before, after);
    assert!(before.iter().all(Option::is_some));
}

#[test]
fn links_follow_the_alternate_screen_and_reset() {
    let mut t = term(&format!(
        "{OPEN}main{CLOSE}\x1b[?1049h\x1b[H\x1b]8;;http://alt/\x1b\\alt"
    ));
    assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("http://alt/"));
    t.feed(b"\x1b[?1049l", &mut Vec::new());
    assert_eq!(uri_at(&t, 0, 0).as_deref(), Some("https://example.com/a"));
    // 全复位：屏幕清了，开着的链接也关了。
    t.feed(format!("{OPEN}\x1bcx").as_bytes(), &mut Vec::new());
    assert_eq!(uri_at(&t, 0, 0), None);
    // 软复位也关掉开着的链接（画笔回到默认）。
    let t = term(&format!("{OPEN}\x1b[!px"));
    assert_eq!(uri_at(&t, 0, 0), None);
}
