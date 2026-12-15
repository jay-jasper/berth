//! 读回终端状态的查询（S4a 规格 6.4）。esctest2 的每个用例都靠这三个：文字区大小、光标位置、
//! 一块矩形的校验和（见 `tools/esctest/README.md`）。

use term_core::{TermEngine, Terminal};

/// 喂进去，取应答。
fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    assert_eq!(ask(&mut t, s), "");
    t
}

/// 单格的校验和（esctest2 的 `AssertScreenCharsInRectEqual` 就是这么读屏幕的）。
fn cell_sum(t: &mut Terminal, x: u16, y: u16) -> u32 {
    let (r, c) = (y + 1, x + 1);
    let reply = ask(t, &format!("\x1b[7;1;{r};{c};{r};{c}*y"));
    let hex = reply
        .strip_prefix("\x1bP7!~")
        .and_then(|s| s.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("{reply:?}"));
    assert_eq!(hex.len(), 4, "{reply:?}");
    u32::from_str_radix(hex, 16).unwrap()
}

// esctest2: escutil.GetScreenSize（每个用例的 reset() 里）、XtermWinopsTests.test_XtermWinops_ReportTextAreaChars
#[test]
fn text_area_size_in_characters() {
    assert_eq!(ask(&mut Terminal::new(80, 25), "\x1b[18t"), "\x1b[8;25;80t");
    assert_eq!(ask(&mut Terminal::new(3, 1), "\x1b[18t"), "\x1b[8;1;3t");
    let mut t = Terminal::new(80, 24);
    t.resize(132, 50);
    assert_eq!(ask(&mut t, "\x1b[18t"), "\x1b[8;50;132t");
}

// 会动窗口的操作与还不会答的报告：不应答、不改状态。
#[test]
fn other_window_operations_are_ignored() {
    let mut t = Terminal::new(10, 3);
    for op in [
        "\x1b[8;40;100t",
        "\x1b[3;10;10t",
        "\x1b[1t",
        "\x1b[2t",
        "\x1b[t",
        "\x1b[14t",
    ] {
        assert_eq!(ask(&mut t, op), "", "{op:?}");
    }
    assert_eq!(t.size(), (10, 3));
}

// esctest2: DSRTests.test_DSR_DSRCPR、DECDSRTests.test_DECDSR_DECXCPR
#[test]
fn cursor_position_reports() {
    let mut t = term(20, 10, "\x1b[5;6H");
    assert_eq!(ask(&mut t, "\x1b[6n"), "\x1b[5;6R");
    // DECXCPR：带 `?`。VT400 起最后多一个页号——DA2 现在报的级别低于它，所以不带；
    // 计划 3 改 DA2 的时候两处一起改。
    assert_eq!(ask(&mut t, "\x1b[?6n"), "\x1b[?5;6R");
}

// esctest2: DECRQCRATests.test_DECRQCRA_*、escutil.GetChecksumOfRect
#[test]
fn checksum_of_single_cells_is_the_character() {
    let mut t = term(10, 3, "ab\r\n Z");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'a'));
    assert_eq!(cell_sum(&mut t, 1, 0), u32::from(b'b'));
    assert_eq!(cell_sum(&mut t, 1, 1), u32::from(b'Z'));
    // 写过的空格、没写过的格、擦掉的格都算一个空格（xterm 334 起的算法）。
    assert_eq!(cell_sum(&mut t, 0, 1), 32);
    assert_eq!(cell_sum(&mut t, 5, 2), 32);
    let mut t = term(10, 3, "abc\x1b[1;2H\x1b[X");
    assert_eq!(cell_sum(&mut t, 1, 0), 32);
}

#[test]
fn checksum_ignores_attributes_and_is_not_negated() {
    let mut t = term(10, 2, "\x1b[1;4;7;31;42mQ\x1b[0mQ");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'Q'));
    assert_eq!(cell_sum(&mut t, 0, 0), cell_sum(&mut t, 1, 0));
}

#[test]
fn checksum_of_a_rectangle_sums_every_cell() {
    let mut t = term(4, 3, "ab\r\ncd");
    // 整屏：4 个字母 + 8 个空白。
    let whole = u32::from(b'a') + u32::from(b'b') + u32::from(b'c') + u32::from(b'd') + 8 * 32;
    assert_eq!(
        ask(&mut t, "\x1b[1;1;1;1;3;4*y"),
        format!("\x1bP1!~{whole:04X}\x1b\\")
    );
    // 省略矩形 = 整屏；省略页号也行。
    assert_eq!(
        ask(&mut t, "\x1b[2*y"),
        format!("\x1bP2!~{whole:04X}\x1b\\")
    );
    assert_eq!(
        ask(&mut t, "\x1b[3;;1;1*y"),
        format!("\x1bP3!~{whole:04X}\x1b\\")
    );
    // 左上 2×2。
    let block = u32::from(b'a') + u32::from(b'b') + u32::from(b'c') + u32::from(b'd');
    assert_eq!(
        ask(&mut t, "\x1b[4;1;1;1;2;2*y"),
        format!("\x1bP4!~{block:04X}\x1b\\")
    );
    // 超出屏幕的边夹到屏幕上。
    assert_eq!(
        ask(&mut t, "\x1b[5;1;1;1;99;99*y"),
        format!("\x1bP5!~{whole:04X}\x1b\\")
    );
}

#[test]
fn checksum_of_an_empty_or_inverted_rectangle_is_zero() {
    let mut t = term(4, 3, "ab");
    // 上 > 下、左 > 右：没有格子。
    assert_eq!(ask(&mut t, "\x1b[1;1;3;1;2;4*y"), "\x1bP1!~0000\x1b\\");
    assert_eq!(ask(&mut t, "\x1b[1;1;1;3;3;2*y"), "\x1bP1!~0000\x1b\\");
    // 整个在屏幕外：坐标一个个夹回屏幕（xterm 的 xtermParseRect；esctest2 的
    // DECFRA_outsideMarginsInOriginMode 靠这一条），落在右下角那一格上——一个空格。
    assert_eq!(ask(&mut t, "\x1b[1;1;10;10;12;12*y"), "\x1bP1!~0020\x1b\\");
}

#[test]
fn checksum_counts_wide_and_combining_characters_once() {
    // 宽字符算在头一格；后半格不另算。组合字符的码点也加进去。
    let mut t = term(10, 2, "中e\u{301}");
    assert_eq!(cell_sum(&mut t, 0, 0), 0x4E2D);
    assert_eq!(cell_sum(&mut t, 1, 0), 0);
    assert_eq!(cell_sum(&mut t, 2, 0), u32::from(b'e') + 0x301);
    // 16 位回绕。
    let mut t = term(10, 1, "😀");
    assert_eq!(cell_sum(&mut t, 0, 0), 0x1F600 & 0xFFFF);
}

#[test]
fn checksum_reads_the_screen_that_is_showing() {
    let mut t = term(10, 2, "m\x1b[?1049h\x1b[Ha");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'a'));
    assert_eq!(ask(&mut t, "\x1b[?1049l"), "");
    assert_eq!(cell_sum(&mut t, 0, 0), u32::from(b'm'));
}

#[test]
fn replies_come_back_in_the_order_asked() {
    let mut t = term(8, 4, "x");
    let reply = ask(&mut t, "\x1b[18t\x1b[6n\x1b[9;1;1;1;1;1*y\x1b[?6n");
    assert_eq!(reply, "\x1b[8;4;8t\x1b[1;2R\x1bP9!~0078\x1b\\\x1b[?1;2R");
}

#[test]
fn queries_do_not_disturb_the_screen() {
    let mut t = term(8, 2, "ab\x1b[1;31m");
    let before = t.snapshot();
    let _ = ask(&mut t, "\x1b[18t\x1b[1;1;1;1;2;8*y\x1b[?6n");
    assert_eq!(t.snapshot(), before);
    // 画笔也没变：接着写的字还是红的粗体。
    t.feed(b"c", &mut Vec::new());
    assert!(t.snapshot().cell(2, 0).bold());
}

// ---- 设备身份（S4a 计划 3）----

// esctest2: DATests、DECIDTests.test_DECID_Basic。
// 属性位只列真的有的：6 = 选择性擦除（DECSED / DECSEL），22 = ANSI 颜色。
// （esctest2 期望 xterm 的 VT525 那一整套——132 列、打印机、定位器、矩形编辑……——我们没有，不声称。）
#[test]
fn primary_device_attributes_claim_only_what_exists() {
    let mut t = Terminal::new(20, 5);
    for q in ["\x1b[c", "\x1b[0c", "\x1bZ"] {
        assert_eq!(ask(&mut t, q), "\x1b[?62;6;22c", "{q:?}");
    }
    // 别的参数不是这个查询。
    assert_eq!(ask(&mut t, "\x1b[1c"), "");
}

// esctest2: DA2Tests。第一个参数是终端的类别（1 = VT220 一类），第二个是「相当于 xterm 的哪个补丁级别」：
// vim 等程序拿它决定要不要用 SGR 鼠标（要求 >= 277）、要不要发 XTGETTCAP（要求 >= 141）。
#[test]
fn secondary_and_tertiary_device_attributes() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(ask(&mut t, "\x1b[>c"), "\x1b[>1;277;0c");
    assert_eq!(ask(&mut t, "\x1b[>0c"), "\x1b[>1;277;0c");
    assert_eq!(ask(&mut t, "\x1b[>1c"), "");
    // DA3：单元号，固定全零。
    assert_eq!(ask(&mut t, "\x1b[=c"), "\x1bP!|00000000\x1b\\");
    assert_eq!(ask(&mut t, "\x1b[=0c"), "\x1bP!|00000000\x1b\\");
}

// XTVERSION：程序认终端的首选办法（Kitty 键盘协议的文档也推荐它）。
#[test]
fn terminal_name_and_version() {
    let mut t = Terminal::new(20, 5);
    let reply = ask(&mut t, "\x1b[>q");
    assert_eq!(
        reply,
        format!("\x1bP>|Berth {}\x1b\\", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(ask(&mut t, "\x1b[>0q"), reply);
    assert_eq!(ask(&mut t, "\x1b[>1q"), "");
    // 不带 `>` 的 `CSI q` 是别的东西（DECLL），不应答。
    assert_eq!(ask(&mut t, "\x1b[q"), "");
}

// esctest2: DECDSRTests.test_DECDSR_DSRPrinterPort / _DSRUDKLocked / _DSRKeyboard / _DSRDECLocatorStatus /
// _LocatorType / _DECMSR / _DECCKSR / _DSRDataIntegrity / _DSRMultipleSessionStatus。
// 都是「如实报没有 / 就绪」。
#[test]
fn device_status_reports() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(ask(&mut t, "\x1b[5n"), "\x1b[0n");
    for (q, want) in [
        ("\x1b[?15n", "\x1b[?13n"),   // 打印机：没有
        ("\x1b[?25n", "\x1b[?20n"),   // 用户自定义键：没锁
        ("\x1b[?26n", "\x1b[?27;0n"), // 键盘：布局不明；VT220 一类的应答只有这两个参数
        ("\x1b[?53n", "\x1b[?53n"),   // 定位器：没有
        ("\x1b[?55n", "\x1b[?53n"),
        ("\x1b[?56n", "\x1b[?57;0n"), // 定位器类型：没有
        ("\x1b[?62n", "\x1b[0*{"),    // 宏空间：0
        ("\x1b[?75n", "\x1b[?70n"),   // 数据完整性：就绪、没有错
        ("\x1b[?85n", "\x1b[?83n"),   // 多会话：没有配置
    ] {
        assert_eq!(ask(&mut t, q), want, "{q:?}");
    }
    // 内存校验和带着请求里的编号。
    assert_eq!(ask(&mut t, "\x1b[?63;123n"), "\x1bP123!~0000\x1b\\");
    assert_eq!(ask(&mut t, "\x1b[?63n"), "\x1bP0!~0000\x1b\\");
    // 不认识的不答。
    assert_eq!(ask(&mut t, "\x1b[?99n\x1b[7n"), "");
}

// esctest2: XtermWinopsTests.test_XtermWinops_ReportTextAreaChars / _ReportScreenSizeChars /
// _ReportTextAreaPixels / _ReportCharacterSizePixels（xterm ctlseqs 的 XTWINOPS）
#[test]
fn window_size_reports() {
    let mut t = Terminal::new(80, 25);
    // 字符数：文字区（18）与屏幕（19）对我们是一回事。
    assert_eq!(ask(&mut t, "\x1b[18t"), "\x1b[8;25;80t");
    assert_eq!(ask(&mut t, "\x1b[19t"), "\x1b[9;25;80t");
    // 像素：宿主没告诉过单元格多大时不答（不编数字）。
    assert_eq!(ask(&mut t, "\x1b[14t\x1b[16t"), "");
    t.set_cell_pixels(9, 18);
    assert_eq!(ask(&mut t, "\x1b[16t"), "\x1b[6;18;9t");
    assert_eq!(ask(&mut t, "\x1b[14t"), "\x1b[4;450;720t");
    // 改了尺寸之后跟着变。
    t.resize(100, 30);
    assert_eq!(ask(&mut t, "\x1b[14t"), "\x1b[4;540;900t");
    // 0 = 不知道了：又不答。
    t.set_cell_pixels(0, 0);
    assert_eq!(ask(&mut t, "\x1b[14t\x1b[16t"), "");
}

#[test]
fn window_reports_that_would_leak_or_move_things_stay_silent() {
    let mut t = Terminal::new(80, 25);
    t.feed(b"\x1b]2;secret title\x07", &mut Vec::new());
    // 标题报告（20 / 21）会把程序写进来的文字送回输入：不答。窗口状态、位置、屏幕像素：不答。
    for q in [
        "\x1b[20t",
        "\x1b[21t",
        "\x1b[11t",
        "\x1b[13t",
        "\x1b[13;2t",
        "\x1b[15t",
    ] {
        assert_eq!(ask(&mut t, q), "", "{q:?}");
    }
    // 会动窗口的：不做，尺寸不变。
    for q in [
        "\x1b[1t",
        "\x1b[2t",
        "\x1b[3;5;5t",
        "\x1b[4;100;100t",
        "\x1b[8;10;10t",
        "\x1b[9;1t",
        "\x1b[10;1t",
    ] {
        assert_eq!(ask(&mut t, q), "", "{q:?}");
    }
    assert_eq!(t.size(), (80, 25));
}

// DECXCPR 带不带页号跟着 DA2 的级别走：我们报的类别是 VT220 一类（< VT400），不带。
#[test]
fn extended_cursor_report_matches_the_reported_level() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(ask(&mut t, "\x1b[2;3H\x1b[?6n"), "\x1b[?2;3R");
}

#[test]
fn full_reset_keeps_the_cell_size_the_host_reported() {
    // 单元格多大是宿主的事实，不是程序的状态：全复位不清它。
    let mut t = Terminal::new(10, 2);
    t.set_cell_pixels(8, 16);
    assert_eq!(ask(&mut t, "\x1bc\x1b[16t"), "\x1b[6;16;8t");
}

// ---- DECRQSS 与 XTGETTCAP（S4a 计划 3）----

/// DECRQSS：`DCS $ q <请求> ST`。
fn setting(t: &mut Terminal, request: &str) -> String {
    ask(t, &format!("\x1bP$q{request}\x1b\\"))
}

// esctest2: DECRQSSTests.test_DECRQSS_SGR / _DECSTBM / _DECSCUSR / _DECSCA。
// 应答 `DCS 1 $ r <当前的设置><请求> ST`（xterm 的写法：1 = 有效）。
#[test]
fn current_settings_can_be_requested() {
    let mut t = Terminal::new(20, 10);
    // 默认状态。
    assert_eq!(setting(&mut t, "m"), "\x1bP1$r0m\x1b\\");
    assert_eq!(setting(&mut t, "r"), "\x1bP1$r1;10r\x1b\\");
    assert_eq!(setting(&mut t, " q"), "\x1bP1$r2 q\x1b\\");
    assert_eq!(setting(&mut t, "\"q"), "\x1bP1$r0\"q\x1b\\");
    // 改过之后。
    t.feed(
        b"\x1b[1;4:3;38:5:200m\x1b[5;6r\x1b[4 q\x1b[1\"q",
        &mut Vec::new(),
    );
    assert_eq!(setting(&mut t, "m"), "\x1bP1$r0;1;4:3;38:5:200m\x1b\\");
    assert_eq!(setting(&mut t, "r"), "\x1bP1$r5;6r\x1b\\");
    assert_eq!(setting(&mut t, " q"), "\x1bP1$r4 q\x1b\\");
    assert_eq!(setting(&mut t, "\"q"), "\x1bP1$r1\"q\x1b\\");
    // 六种光标样式都能读回。
    for style in 1..=6 {
        t.feed(format!("\x1b[{style} q").as_bytes(), &mut Vec::new());
        assert_eq!(setting(&mut t, " q"), format!("\x1bP1$r{style} q\x1b\\"));
    }
    // 一致性级别：和 DA1 报的一致（62），7 位控制。
    assert_eq!(setting(&mut t, "\"p"), "\x1bP1$r62;1\"p\x1b\\");
}

// esctest2: DECRQSSTests.test_DECRQSS_DECSLRM 等（没实现的设置）。
#[test]
fn unknown_settings_are_refused_without_echoing_the_request() {
    let mut t = Terminal::new(20, 10);
    // 左右边距、每页行数等没实现的，和乱写的请求：一律「无效」，应答里不带请求的原文——
    // 把程序给的任意文字送回输入是经典的注入面（CVE-2008-2383 就出在 DECRQSS 的回显上）。
    for request in [
        "s",
        "t",
        "$|",
        "*|",
        "$}",
        "$~",
        "zz",
        "",
        "\n; rm -rf ~ #",
        "m;evil",
    ] {
        assert_eq!(setting(&mut t, request), "\x1bP0$r\x1b\\", "{request:?}");
    }
    // 不是 DECRQSS 的 DCS 不应答。
    assert_eq!(ask(&mut t, "\x1bPq#0;1;2\x1b\\"), "");
    assert_eq!(ask(&mut t, "\x1bP1$qm\x1b\\"), "");
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

/// XTGETTCAP：`DCS + q <十六进制的名字;…> ST`。
fn capability(t: &mut Terminal, names: &[&str]) -> String {
    let list: Vec<String> = names.iter().map(|n| hex(n)).collect();
    ask(t, &format!("\x1bP+q{}\x1b\\", list.join(";")))
}

// xterm ctlseqs 的 XTGETTCAP。只答我们确定为真的那几个；vim 会一口气问几十个按键的 termcap，都答「没有」。
#[test]
fn termcap_queries_answer_only_what_is_certain() {
    let mut t = Terminal::new(20, 10);
    let yes = |name: &str, value: &str| format!("\x1bP1+r{}={}\x1b\\", hex(name), hex(value));
    assert_eq!(capability(&mut t, &["TN"]), yes("TN", "xterm-256color"));
    assert_eq!(capability(&mut t, &["name"]), yes("name", "xterm-256color"));
    assert_eq!(capability(&mut t, &["Co"]), yes("Co", "256"));
    assert_eq!(capability(&mut t, &["colors"]), yes("colors", "256"));
    assert_eq!(capability(&mut t, &["RGB"]), yes("RGB", "8/8/8"));
    // 小写的十六进制也认。
    assert_eq!(
        ask(&mut t, "\x1bP+q544e\x1b\\"),
        yes("TN", "xterm-256color")
    );
    // 不知道的：无效，不带名字。
    assert_eq!(capability(&mut t, &["k1"]), "\x1bP0+r\x1b\\");
    assert_eq!(capability(&mut t, &["Ms"]), "\x1bP0+r\x1b\\");
    // 一次问几个：逐个答，顺序不变。
    assert_eq!(
        capability(&mut t, &["Co", "kb", "TN"]),
        format!(
            "{}\x1bP0+r\x1b\\{}",
            yes("Co", "256"),
            yes("TN", "xterm-256color")
        )
    );
}

#[test]
fn malformed_termcap_queries_are_refused_and_bounded() {
    let mut t = Terminal::new(20, 10);
    // 不是十六进制、奇数位、空名字。
    for data in ["zz", "544", "", ";", "54 4e"] {
        let reply = ask(&mut t, &format!("\x1bP+q{data}\x1b\\"));
        assert!(
            reply.is_empty()
                || reply
                    .split("\x1b\\")
                    .all(|r| r.is_empty() || r == "\x1bP0+r"),
            "{data:?}: {reply:?}"
        );
    }
    // 一条请求里塞很多名字：应答的总量有上限（放不下的整条丢弃，不截半条）。
    let many = vec!["544E"; 800].join(";");
    let reply = ask(&mut t, &format!("\x1bP+q{many}\x1b\\"));
    assert!(reply.len() <= 4096, "{}", reply.len());
    assert!(reply.is_empty() || reply.ends_with("\x1b\\"));
    // 之后照常应答。
    assert_eq!(ask(&mut t, "\x1b[5n"), "\x1b[0n");
}
