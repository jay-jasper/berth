use berth_rec::{
    DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Finding, Header, Kind, MAX_RECORD_LEN, Probe, RecWriter,
    Record, public_env, read_all, scan, summarize,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::{self, BufWriter, Cursor, Write};
use std::rc::Rc;

fn header() -> Header {
    Header {
        app: "claude-code".into(),
        version: "1.2.3".into(),
        cols: 120,
        rows: 40,
        platform: "macos".into(),
        env: vec![("TERM".into(), "xterm-ghostty".into())],
    }
}

fn out(t_ms: u32, bytes: &[u8]) -> Record {
    Record {
        t_ms,
        dir: DIR_OUTPUT,
        bytes: bytes.to_vec(),
    }
}

fn inp(t_ms: u32, bytes: &[u8]) -> Record {
    Record {
        t_ms,
        dir: DIR_INPUT,
        bytes: bytes.to_vec(),
    }
}

fn finding(t_ms: u32, kind: Kind, payload: &str) -> Finding {
    Finding {
        t_ms,
        kind,
        payload: payload.into(),
    }
}

fn osc9(t_ms: u32, payload: &str) -> Finding {
    finding(t_ms, Kind::Osc("9"), payload)
}

/// 一份合法文件的字节：头 + 一条 5 字节的输出记录。
fn valid_file() -> Vec<u8> {
    let mut buf = Vec::new();
    RecWriter::new(&mut buf, &header())
        .unwrap()
        .record(DIR_OUTPUT, b"hello")
        .unwrap();
    buf
}

/// 只有 flush 过的字节才会出现在 `0` 里（外面套 `BufWriter` 使用）。
#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn write_then_read_roundtrip() {
    let mut buf = Vec::new();
    {
        let mut w = RecWriter::new(&mut buf, &header()).unwrap();
        w.record(DIR_OUTPUT, b"hello").unwrap();
        w.record(DIR_INPUT, b"\r").unwrap();
        w.record(DIR_RESIZE, &[100, 0, 30, 0]).unwrap();
    }
    let (head, records) = read_all(Cursor::new(buf)).unwrap();
    assert_eq!(head["v"], 1);
    assert_eq!(head["app"], "claude-code");
    assert_eq!(head["version"], "1.2.3");
    assert_eq!(head["cols"], 120);
    assert_eq!(head["rows"], 40);
    assert_eq!(head["platform"], "macos");
    assert_eq!(head["env"], serde_json::json!({ "TERM": "xterm-ghostty" }));
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].dir, DIR_OUTPUT);
    assert_eq!(records[0].bytes, b"hello");
    assert_eq!(records[2].bytes, vec![100, 0, 30, 0]);
    assert!(records[0].t_ms <= records[2].t_ms);
}

#[test]
fn header_and_every_record_reach_the_sink_immediately() {
    let sink = Shared::default();
    let mut w = RecWriter::new(BufWriter::new(sink.clone()), &header()).unwrap();
    let after_header = sink.0.borrow().len();
    assert!(after_header > 0, "header must be flushed by RecWriter::new");
    assert_eq!(sink.0.borrow().last(), Some(&b'\n'));
    w.record(DIR_OUTPUT, b"hello").unwrap();
    assert_eq!(sink.0.borrow().len(), after_header + 9 + 5);
    w.record(DIR_INPUT, b"\r").unwrap();
    assert_eq!(sink.0.borrow().len(), after_header + 9 + 5 + 9 + 1);
    let (_, records) = read_all(Cursor::new(sink.0.borrow().clone())).unwrap();
    assert_eq!(records.len(), 2);
}

#[test]
fn public_env_keeps_only_the_allow_list() {
    let vars = [
        ("TERM_PROGRAM", "ghostty"),
        ("ANTHROPIC_API_KEY", "sk-secret"),
        ("TERM", "xterm-ghostty"),
        ("HOME", "/Users/someone"),
        ("LC_ALL", "en_US.UTF-8"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    assert_eq!(
        public_env(vars),
        vec![
            ("LC_ALL".to_string(), "en_US.UTF-8".to_string()),
            ("TERM".to_string(), "xterm-ghostty".to_string()),
            ("TERM_PROGRAM".to_string(), "ghostty".to_string()),
        ]
    );
}

#[test]
fn truncated_record_is_an_error() {
    let mut buf = valid_file();
    buf.truncate(buf.len() - 2);
    assert!(read_all(Cursor::new(buf)).is_err());
}

#[test]
fn oversized_length_field_is_an_error_not_an_allocation() {
    let mut buf = valid_file();
    let len_at = buf.len() - 5 - 4;
    buf[len_at..len_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let err = read_all(Cursor::new(buf)).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("exceeds limit"), "{err}");

    let mut sink = Vec::new();
    let mut w = RecWriter::new(&mut sink, &header()).unwrap();
    assert!(
        w.record(DIR_OUTPUT, &vec![0u8; MAX_RECORD_LEN + 1])
            .is_err()
    );
}

#[test]
fn unknown_direction_is_an_error() {
    let mut buf = valid_file();
    let dir_at = buf.len() - 5 - 5;
    buf[dir_at] = 7;
    let err = read_all(Cursor::new(buf)).unwrap_err();
    assert!(err.to_string().contains("unknown direction 7"), "{err}");
}

#[test]
fn header_must_be_version_1() {
    for head in [
        "{\"v\":2,\"app\":\"x\"}\n",
        "{\"app\":\"x\"}\n",
        "[1]\n",
        "not json\n",
        "",
        "{\"v\":1}",
    ] {
        let err = read_all(Cursor::new(head.as_bytes().to_vec())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{head:?}");
    }
    assert!(read_all(Cursor::new(b"{\"v\":1}\n".to_vec())).is_ok());
}

#[test]
fn scan_finds_agent_signals_in_output_only() {
    let records = vec![
        out(10, b"\x1b]7501;state=working:app=claude\x1b\\"),
        out(20, b"\x1b]9;Task done\x07"),
        out(30, b"\x1b]777;notify;Title;Body\x07\x1b]99;i=1;hi\x1b\\"),
        out(40, b"\x1b]133;A\x07\x1b]2;my title\x07\x1b]0;icon\x07"),
        out(50, b"\x1b[?2026h...\x1b[?2026l"),
        out(60, b"\x1b]8;;https://example.com\x07\x1b[?25l\x1b[1;31m"),
        inp(70, b"\x1b]9;typed by user\x07\x1b[?2026h"),
    ];
    assert_eq!(
        scan(&records),
        vec![
            finding(10, Kind::Osc("7501"), "state=working:app=claude"),
            finding(20, Kind::Osc("9"), "Task done"),
            finding(30, Kind::Osc("777"), "notify;Title;Body"),
            finding(30, Kind::Osc("99"), "i=1;hi"),
            finding(40, Kind::Osc("133"), "A"),
            finding(40, Kind::Osc("2"), "my title"),
            finding(40, Kind::Osc("0"), "icon"),
            finding(50, Kind::SyncOutput, "on"),
            finding(50, Kind::SyncOutput, "off"),
        ]
    );
}

#[test]
fn scan_handles_sequences_split_across_records() {
    let records = vec![
        out(1, b"\x1b]75"),
        out(2, b"01;state=done\x1b"),
        inp(3, b"\x1b[?62"),
        out(4, b"\\\x1b"),
        out(5, b"[?20"),
        inp(6, b";4c"),
        out(7, b"26h\x1b"),
        out(8, b"]9;a"),
        out(9, b"\x07"),
    ];
    assert_eq!(
        scan(&records),
        vec![
            finding(4, Kind::Osc("7501"), "state=done"),
            finding(6, Kind::Reply(Probe::Da1), "?62;4c"),
            finding(7, Kind::SyncOutput, "on"),
            osc9(9, "a"),
        ]
    );
}

#[test]
fn scan_resyncs_after_an_unterminated_osc() {
    // 没有终结符的 OSC：下一个 ESC 开始新序列。
    let records = vec![
        out(1, b"\x1b]9;lost\r\nplain text\r\n"),
        out(2, b"\x1b]9;real\x07"),
    ];
    assert_eq!(scan(&records), vec![osc9(2, "real")]);

    // 一直没有 ESC：超过长度上限后报告一次并回到 Ground，后面的序列照常识别。
    let mut long = b"\x1b]9;lost".to_vec();
    long.extend(std::iter::repeat_n(b'x', 5000));
    long.extend_from_slice(b"\x07tail\x1b]9;real\x07\x1b[?2026h");
    let found = scan(&[out(3, &long)]);
    assert_eq!(found.len(), 3, "{found:?}");
    assert_eq!(found[0].kind, Kind::OscOverlong);
    assert!(found[0].payload.starts_with("9;lost"), "{found:?}");
    assert_eq!(
        found[1..],
        [osc9(3, "real"), finding(3, Kind::SyncOutput, "on")]
    );

    // 文件结束时仍未终结：不报告。
    assert_eq!(scan(&[out(4, b"\x1b]9;never finished")]), vec![]);
}

#[test]
fn scan_does_not_let_a_stray_osc_swallow_the_next_one() {
    let records = vec![
        out(1, b"\x1b]\x1b]9;real\x07"),
        out(2, b"\x1b]2;junk\x1b\x1b]9;again\x1b\\"),
    ];
    assert_eq!(scan(&records), vec![osc9(1, "real"), osc9(2, "again")]);
}

#[test]
fn scan_aborts_osc_and_csi_on_can_and_sub() {
    let records = vec![
        out(1, b"\x1b]9;aborted\x18\x1b]9;one\x07"),
        out(2, b"\x1b]9;aborted\x1atext\x07\x1b]9;two\x07"),
        out(3, b"\x1b[?2026\x18h\x1b[?2026\x1al"),
    ];
    assert_eq!(scan(&records), vec![osc9(1, "one"), osc9(2, "two")]);
}

#[test]
fn scan_finds_dec_2026_among_multiple_params() {
    let records = vec![
        out(1, b"\x1b[?2026;1004h"),
        out(2, b"\x1b[?1004;2026l"),
        out(3, b"\x1b[?25;2026;1049h"),
        out(4, b"\x1b[?12026h\x1b[?20260l\x1b[2026h\x1b[?1004h"),
    ];
    assert_eq!(
        scan(&records),
        vec![
            finding(1, Kind::SyncOutput, "on"),
            finding(2, Kind::SyncOutput, "off"),
            finding(3, Kind::SyncOutput, "on"),
        ]
    );
}

#[test]
fn scan_reports_terminal_queries_and_replies() {
    let records = vec![
        out(1, b"\x1b]7501;?\x1b\\\x1b[c"),
        inp(
            2,
            b"\x1b]7501;?:states=idle,working:kinds=permission\x1b\\\x1b[?62;4c",
        ),
        out(3, b"\x1b[0c\x1b[>c\x1b[>0c\x1b[>q\x1b[>0q"),
        inp(4, b"\x1b[>1;10;0c\x1bP>|ghostty 1.2.0\x1b\\"),
        out(5, b"\x1b[?2026$p\x1b[?u"),
        inp(6, b"\x1b[?2026;2$y\x1b[?1u"),
        out(7, b"\x1b]10;?\x07\x1b]11;?\x1b\\\x1b]12;?\x07"),
        inp(8, b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\"),
        out(9, b"\x1b[5n\x1b[6n"),
        inp(10, b"\x1b[0n\x1b[12;40R"),
        // 不是查询 / 应答的相似序列。
        out(
            11,
            b"\x1b[1c\x1b[?1u\x1b[>1u\x1b[4n\x1b]11;#000000\x07\x1bP+q544e\x1b\\",
        ),
        inp(12, b"\x1b[A\x1b[97;5u\x1b[R\x1bOP"),
    ];
    let found = scan(&records);
    assert_eq!(
        found,
        vec![
            finding(1, Kind::Query(Probe::Osc7501), "7501;?"),
            finding(1, Kind::Query(Probe::Da1), "c"),
            finding(
                2,
                Kind::Reply(Probe::Osc7501),
                "7501;?:states=idle,working:kinds=permission"
            ),
            finding(2, Kind::Reply(Probe::Da1), "?62;4c"),
            finding(3, Kind::Query(Probe::Da1), "0c"),
            finding(3, Kind::Query(Probe::Da2), ">c"),
            finding(3, Kind::Query(Probe::Da2), ">0c"),
            finding(3, Kind::Query(Probe::XtVersion), ">q"),
            finding(3, Kind::Query(Probe::XtVersion), ">0q"),
            finding(4, Kind::Reply(Probe::Da2), ">1;10;0c"),
            finding(4, Kind::Reply(Probe::XtVersion), ">|ghostty 1.2.0"),
            finding(5, Kind::Query(Probe::Decrqm), "?2026$p"),
            finding(5, Kind::Query(Probe::KittyKeyboard), "?u"),
            finding(6, Kind::Reply(Probe::Decrqm), "?2026;2$y"),
            finding(6, Kind::Reply(Probe::KittyKeyboard), "?1u"),
            finding(7, Kind::Query(Probe::OscColor), "10;?"),
            finding(7, Kind::Query(Probe::OscColor), "11;?"),
            finding(7, Kind::Query(Probe::OscColor), "12;?"),
            finding(8, Kind::Reply(Probe::OscColor), "11;rgb:1e1e/1e1e/2e2e"),
            finding(9, Kind::Query(Probe::Dsr), "5n"),
            finding(9, Kind::Query(Probe::Dsr), "6n"),
            finding(10, Kind::Reply(Probe::Dsr), "0n"),
            finding(10, Kind::Reply(Probe::Dsr), "12;40R"),
        ]
    );

    let summary: Vec<(&str, usize, usize)> = summarize(&found)
        .iter()
        .map(|s| (s.probe.name(), s.queries, s.replies))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("osc-7501", 1, 1),
            ("da1", 2, 1),
            ("da2", 2, 1),
            ("xtversion", 2, 1),
            ("decrqm", 1, 1),
            ("kitty-keyboard", 1, 1),
            ("osc-color", 3, 1),
            ("dsr", 2, 2),
        ]
    );
}

#[test]
fn finding_display_is_one_tab_separated_line() {
    assert_eq!(
        finding(1234, Kind::Osc("7501"), "state=done").to_string(),
        "1234\tosc-7501\tstate=done"
    );
    assert_eq!(
        finding(5, Kind::SyncOutput, "on").to_string(),
        "5\tdec-2026\ton"
    );
    assert_eq!(
        finding(6, Kind::Query(Probe::XtVersion), ">0q").to_string(),
        "6\tquery-xtversion\t>0q"
    );
    assert_eq!(
        finding(7, Kind::Reply(Probe::Da1), "?62;4c").to_string(),
        "7\treply-da1\t?62;4c"
    );
    assert_eq!(
        finding(8, Kind::OscOverlong, "52;c;AAAA").to_string(),
        "8\tosc-overlong\t52;c;AAAA"
    );
    assert_eq!(
        finding(9, Kind::Osc("2"), "a\tb\r\nc 标题").to_string(),
        "9\tosc-2\ta\\tb\\r\\nc 标题"
    );
}
