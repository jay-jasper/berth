use term_core::parser::{
    MAX_APC, MAX_DCS, MAX_INTERMEDIATES, MAX_OSC, MAX_PARAMS, Params, Parser, Perform,
};

#[derive(Debug, PartialEq)]
enum Ev {
    Print(char),
    Exec(u8),
    /// 参数按组记录：每组第一个是主参数，其余是冒号子参数。
    Csi(Vec<Vec<u16>>, Option<u8>, Vec<u8>, char),
    Esc(Vec<u8>, char),
    Osc(Vec<u8>),
    /// 参数、私有标记、中间字节、终结字节、数据。
    Dcs(Vec<Vec<u16>>, Option<u8>, Vec<u8>, char, Vec<u8>),
    Apc(Vec<u8>),
}

#[derive(Default)]
struct Rec {
    evs: Vec<Ev>,
    overflowed: bool,
}

impl Perform for Rec {
    fn print(&mut self, c: char) {
        self.evs.push(Ev::Print(c));
    }
    fn execute(&mut self, byte: u8) {
        self.evs.push(Ev::Exec(byte));
    }
    fn csi_dispatch(&mut self, params: &Params, private: Option<u8>, inter: &[u8], action: u8) {
        self.overflowed |= params.overflowed();
        let groups = params.groups().map(<[u16]>::to_vec).collect();
        self.evs
            .push(Ev::Csi(groups, private, inter.to_vec(), action as char));
    }
    fn esc_dispatch(&mut self, inter: &[u8], byte: u8) {
        self.evs.push(Ev::Esc(inter.to_vec(), byte as char));
    }
    fn osc_dispatch(&mut self, data: &[u8], _bell: bool) {
        self.evs.push(Ev::Osc(data.to_vec()));
    }
    fn dcs_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        inter: &[u8],
        action: u8,
        data: &[u8],
    ) {
        let groups = params.groups().map(<[u16]>::to_vec).collect();
        self.evs.push(Ev::Dcs(
            groups,
            private,
            inter.to_vec(),
            action as char,
            data.to_vec(),
        ));
    }
    fn apc_dispatch(&mut self, data: &[u8]) {
        self.evs.push(Ev::Apc(data.to_vec()));
    }
}

fn record(chunks: &[&[u8]]) -> Rec {
    let mut p = Parser::new();
    let mut r = Rec::default();
    for c in chunks {
        p.feed(&mut r, c);
    }
    r
}

fn parse(chunks: &[&[u8]]) -> Vec<Ev> {
    record(chunks).evs
}

/// 每个参数各自成组的 CSI（没有冒号子参数）。
fn csi(params: &[u16], private: Option<u8>, inter: &[u8], action: char) -> Ev {
    let groups = params.iter().map(|&v| vec![v]).collect();
    Ev::Csi(groups, private, inter.to_vec(), action)
}

#[test]
fn prints_ascii_and_executes_c0() {
    assert_eq!(
        parse(&[b"a\r\n"]),
        vec![Ev::Print('a'), Ev::Exec(b'\r'), Ev::Exec(b'\n')]
    );
}

#[test]
fn utf8_split_across_chunks() {
    let bytes = "中".as_bytes();
    assert_eq!(parse(&[&bytes[..1], &bytes[1..]]), vec![Ev::Print('中')]);
}

#[test]
fn invalid_utf8_becomes_replacement_char() {
    assert_eq!(parse(&[b"\xff"]), vec![Ev::Print('\u{FFFD}')]);
    assert_eq!(
        parse(&[b"\xe4\x41"]),
        vec![Ev::Print('\u{FFFD}'), Ev::Print('A')]
    );
    assert_eq!(parse(&[b"\xed\xa0\x80"]), vec![Ev::Print('\u{FFFD}')]);
}

#[test]
fn c1_code_points_are_not_printed() {
    assert_eq!(
        parse(&[b"a\xc2\x9bb"]),
        vec![Ev::Print('a'), Ev::Print('b')]
    );
    assert_eq!(parse(&[b"\xc2\xa0"]), vec![Ev::Print('\u{A0}')]);
}

#[test]
fn csi_with_params() {
    assert_eq!(parse(&[b"\x1b[1;22H"]), vec![csi(&[1, 22], None, b"", 'H')]);
}

#[test]
fn csi_empty_params_are_zero() {
    assert_eq!(parse(&[b"\x1b[;5H"]), vec![csi(&[0, 5], None, b"", 'H')]);
    assert_eq!(parse(&[b"\x1b[5;H"]), vec![csi(&[5, 0], None, b"", 'H')]);
    assert_eq!(parse(&[b"\x1b[H"]), vec![csi(&[], None, b"", 'H')]);
}

#[test]
fn csi_private_marker_and_intermediate() {
    assert_eq!(
        parse(&[b"\x1b[?25l"]),
        vec![csi(&[25], Some(b'?'), b"", 'l')]
    );
    assert_eq!(parse(&[b"\x1b[2 q"]), vec![csi(&[2], None, b" ", 'q')]);
}

#[test]
fn colon_sub_parameters_stay_in_their_group() {
    assert_eq!(
        parse(&[b"\x1b[4:3m"]),
        vec![Ev::Csi(vec![vec![4, 3]], None, vec![], 'm')]
    );
    assert_eq!(
        parse(&[b"\x1b[1;38:2::10:20:30;7m"]),
        vec![Ev::Csi(
            vec![vec![1], vec![38, 2, 0, 10, 20, 30], vec![7]],
            None,
            vec![],
            'm'
        )]
    );
}

#[test]
fn params_main_reads_the_first_value_of_each_group() {
    struct Mains(Vec<Option<u16>>);
    impl Perform for Mains {
        fn print(&mut self, _: char) {}
        fn execute(&mut self, _: u8) {}
        fn csi_dispatch(&mut self, params: &Params, _: Option<u8>, _: &[u8], _: u8) {
            self.0 = (0..3).map(|i| params.main(i)).collect();
            assert!(!params.is_empty());
        }
        fn esc_dispatch(&mut self, _: &[u8], _: u8) {}
        fn osc_dispatch(&mut self, _: &[u8], _: bool) {}
        fn dcs_dispatch(&mut self, _: &Params, _: Option<u8>, _: &[u8], _: u8, _: &[u8]) {}
        fn apc_dispatch(&mut self, _: &[u8]) {}
    }
    let mut m = Mains(Vec::new());
    Parser::new().feed(&mut m, b"\x1b[4:3;9m");
    assert_eq!(m.0, vec![Some(4), Some(9), None]);
}

#[test]
fn csi_split_across_chunks() {
    assert_eq!(parse(&[b"\x1b[3", b"1m"]), vec![csi(&[31], None, b"", 'm')]);
}

#[test]
fn csi_numbers_saturate() {
    assert_eq!(
        parse(&[b"\x1b[99999999999999999999;65536H"]),
        vec![csi(&[65535, 65535], None, b"", 'H')]
    );
}

#[test]
fn osc_terminated_by_bel_and_st() {
    assert_eq!(parse(&[b"\x1b]2;hi\x07"]), vec![Ev::Osc(b"2;hi".to_vec())]);
    assert_eq!(
        parse(&[b"\x1b]0;yo\x1b\\"]),
        vec![Ev::Osc(b"0;yo".to_vec())]
    );
}

#[test]
fn can_and_sub_abort_csi() {
    assert_eq!(parse(&[b"\x1b[31\x18x"]), vec![Ev::Print('x')]);
    assert_eq!(parse(&[b"\x1b[31\x1ax"]), vec![Ev::Print('x')]);
}

#[test]
fn can_and_sub_abort_strings() {
    assert_eq!(parse(&[b"\x1b]2;a\x18b"]), vec![Ev::Print('b')]);
    assert_eq!(
        parse(&[b"\x1b]2;a\x1ab\x07"]),
        vec![Ev::Print('b'), Ev::Exec(7)]
    );
    assert_eq!(parse(&[b"\x1bPabc\x18x"]), vec![Ev::Print('x')]);
    assert_eq!(parse(&[b"\x1b]2;a\x1b\x18b"]), vec![Ev::Print('b')]);
}

#[test]
fn c0_inside_csi_is_executed() {
    assert_eq!(
        parse(&[b"\x1b[1\r2H"]),
        vec![Ev::Exec(b'\r'), csi(&[12], None, b"", 'H')]
    );
}

#[test]
fn del_is_ignored_inside_sequences() {
    assert_eq!(parse(&[b"\x1b[3\x7f1m"]), vec![csi(&[31], None, b"", 'm')]);
    assert_eq!(parse(&[b"\x1b\x7f7"]), vec![Ev::Esc(vec![], '7')]);
    assert_eq!(parse(&[b"a\x7fb"]), vec![Ev::Print('a'), Ev::Print('b')]);
}

#[test]
fn esc_dispatch() {
    assert_eq!(parse(&[b"\x1b7"]), vec![Ev::Esc(vec![], '7')]);
    assert_eq!(parse(&[b"\x1b(B"]), vec![Ev::Esc(vec![b'('], 'B')]);
}

#[test]
fn too_many_intermediates_drop_the_sequence() {
    let mut esc = b"\x1b".to_vec();
    esc.extend(std::iter::repeat_n(b'#', 100_000));
    esc.extend_from_slice(b"8x");
    assert_eq!(parse(&[&esc]), vec![Ev::Print('x')]);

    let mut seq = b"\x1b[1".to_vec();
    seq.extend(std::iter::repeat_n(b' ', MAX_INTERMEDIATES + 1));
    seq.extend_from_slice(b"qx");
    assert_eq!(parse(&[&seq]), vec![Ev::Print('x')]);

    assert_eq!(parse(&[b"\x1b[1 !q"]), vec![csi(&[1], None, b" !", 'q')]);
}

#[test]
fn params_are_capped() {
    let mut seq = b"\x1b[".to_vec();
    for _ in 0..40 {
        seq.extend_from_slice(b"1;");
    }
    seq.push(b'm');
    let rec = record(&[&seq]);
    assert!(rec.overflowed);
    match &rec.evs[0] {
        Ev::Csi(groups, ..) => assert_eq!(groups.len(), MAX_PARAMS),
        other => panic!("unexpected {other:?}"),
    }
    assert!(!record(&[b"\x1b[1;2m"]).overflowed);
}

#[test]
fn oversized_osc_is_dropped_whole() {
    let mut seq = b"\x1b]2;".to_vec();
    seq.extend(std::iter::repeat_n(b'a', MAX_OSC - 2));
    seq.push(0x07);
    match &parse(&[&seq])[..] {
        [Ev::Osc(data)] => assert_eq!(data.len(), MAX_OSC),
        other => panic!("unexpected {other:?}"),
    }

    let mut seq = b"\x1b]2;".to_vec();
    seq.extend(std::iter::repeat_n(b'a', MAX_OSC + 100));
    seq.extend_from_slice(b"\x07x");
    assert_eq!(parse(&[&seq]), vec![Ev::Print('x')]);
}

fn dcs(params: &[u16], private: Option<u8>, inter: &[u8], action: char, data: &[u8]) -> Ev {
    let groups = params.iter().map(|&v| vec![v]).collect();
    Ev::Dcs(groups, private, inter.to_vec(), action, data.to_vec())
}

// DCS：参数、中间字节、终结字节之后是数据，到 ST 为止（docs/01 第 2.2 节；vt100.net 的状态图）。
#[test]
fn dcs_carries_params_intermediates_and_data() {
    // DECRQSS：`DCS $ q m ST`
    assert_eq!(
        parse(&[b"\x1bP$qm\x1b\\a"]),
        vec![dcs(&[], None, b"$", 'q', b"m"), Ev::Print('a')]
    );
    // XTGETTCAP：`DCS + q 544e ST`
    assert_eq!(
        parse(&[b"\x1bP+q544e\x1b\\"]),
        vec![dcs(&[], None, b"+", 'q', b"544e")]
    );
    // 带参数与私有标记；数据可以是空的。
    assert_eq!(
        parse(&[b"\x1bP1;2|\x1b\\"]),
        vec![dcs(&[1, 2], None, b"", '|', b"")]
    );
    assert_eq!(
        parse(&[b"\x1bP>|x\x1b\\"]),
        vec![dcs(&[], Some(b'>'), b"", '|', b"x")]
    );
    // 数据里的 C0（除了 ESC / CAN / SUB）与高位字节原样留着。
    assert_eq!(
        parse(&[b"\x1bPqa\x07b\r\n\xe4\xb8\xad\x1b\\"]),
        vec![dcs(&[], None, b"", 'q', b"a\x07b\r\n\xe4\xb8\xad")]
    );
}

#[test]
fn dcs_is_the_same_however_it_is_chunked() {
    let whole = parse(&[b"\x1bP1$qm x\x1b\\z"]);
    assert_eq!(
        whole,
        vec![dcs(&[1], None, b"$", 'q', b"m x"), Ev::Print('z')]
    );
    let bytes = b"\x1bP1$qm x\x1b\\z";
    for cut in 1..bytes.len() {
        assert_eq!(
            parse(&[&bytes[..cut], &bytes[cut..]]),
            whole,
            "cut at {cut}"
        );
    }
}

#[test]
fn only_st_ends_dcs_and_apc() {
    // BEL 只结束 OSC（xterm）；在 DCS / APC 里它是数据。
    assert_eq!(
        parse(&[b"\x1bPqa\x07b\x1b\\"]),
        vec![dcs(&[], None, b"", 'q', b"a\x07b")]
    );
    assert_eq!(
        parse(&[b"\x1b_a\x07b\x1b\\"]),
        vec![Ev::Apc(b"a\x07b".to_vec())]
    );
    // SOS / PM：吞到 ST，不分派；BEL 也不结束它们。
    assert_eq!(parse(&[b"\x1bXsos\x07more\x1b\\a"]), vec![Ev::Print('a')]);
    assert_eq!(parse(&[b"\x1b^pm\x07more\x1b\\b"]), vec![Ev::Print('b')]);
}

#[test]
fn malformed_dcs_header_is_ignored_until_st() {
    // 参数之后又来私有标记、中间字节之后又来参数：整条忽略，但仍然吞到 ST。
    assert_eq!(parse(&[b"\x1bP1?qdata\x1b\\a"]), vec![Ev::Print('a')]);
    assert_eq!(parse(&[b"\x1bP$1qdata\x1b\\a"]), vec![Ev::Print('a')]);
    // 中间字节太多。
    let mut seq = b"\x1bP".to_vec();
    seq.extend(std::iter::repeat_n(b'$', MAX_INTERMEDIATES + 1));
    seq.extend_from_slice(b"qdata\x1b\\a");
    assert_eq!(parse(&[&seq]), vec![Ev::Print('a')]);
}

#[test]
fn escape_inside_a_string_aborts_it() {
    // 字符串里的 ESC 后面不是 `\`：字符串作废，从这个 ESC 开始是一条新序列。
    assert_eq!(
        parse(&[b"\x1bPqdata\x1b[1mA"]),
        vec![csi(&[1], None, b"", 'm'), Ev::Print('A')]
    );
    assert_eq!(
        parse(&[b"\x1b_apc\x1b[2mB"]),
        vec![csi(&[2], None, b"", 'm'), Ev::Print('B')]
    );
    assert_eq!(
        parse(&[b"\x1b]0;title\x1b[3mC"]),
        vec![csi(&[3], None, b"", 'm'), Ev::Print('C')]
    );
    // DCS 的头还没走完就来了 ESC。
    assert_eq!(
        parse(&[b"\x1bP1;2\x1b[4mD"]),
        vec![csi(&[4], None, b"", 'm'), Ev::Print('D')]
    );
}

#[test]
fn can_and_sub_abort_every_kind_of_string() {
    for abort in [0x18u8, 0x1A] {
        for start in [
            &b"\x1bPq"[..],
            b"\x1bP1;",
            b"\x1b_",
            b"\x1bX",
            b"\x1b^",
            b"\x1b]0;",
        ] {
            let mut seq = start.to_vec();
            seq.extend_from_slice(b"data");
            seq.push(abort);
            seq.push(b'z');
            assert_eq!(parse(&[&seq]), vec![Ev::Print('z')], "{start:?} {abort:#x}");
        }
    }
}

#[test]
fn string_limits_are_exact() {
    // 恰好到上限的整条分派，多一个字节的整条丢弃。
    let fill = |start: &[u8], n: usize| {
        let mut seq = start.to_vec();
        seq.extend(std::iter::repeat_n(b'a', n));
        seq.extend_from_slice(b"\x1b\\x");
        seq
    };
    match &parse(&[&fill(b"\x1bPq", MAX_DCS)])[..] {
        [Ev::Dcs(_, _, _, 'q', data), Ev::Print('x')] => assert_eq!(data.len(), MAX_DCS),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        parse(&[&fill(b"\x1bPq", MAX_DCS + 1)]),
        vec![Ev::Print('x')]
    );
    match &parse(&[&fill(b"\x1b_", MAX_APC)])[..] {
        [Ev::Apc(data), Ev::Print('x')] => assert_eq!(data.len(), MAX_APC),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(parse(&[&fill(b"\x1b_", MAX_APC + 1)]), vec![Ev::Print('x')]);
    // 很长的 SOS 不占内存也不卡住。
    assert_eq!(parse(&[&fill(b"\x1bX", 1 << 20)]), vec![Ev::Print('x')]);
}

#[test]
fn non_ascii_byte_inside_a_sequence_is_not_swallowed() {
    // 序列走到一半来了一个多字节字符：序列作废，字符照常显示（不吞掉它、也不留下半个）。
    assert_eq!(
        parse(&["\x1b[1中m".as_bytes()]),
        vec![Ev::Print('中'), Ev::Print('m')]
    );
    assert_eq!(parse(&["\x1b(é".as_bytes()]), vec![Ev::Print('é')]);
    assert_eq!(parse(&["\x1b中".as_bytes()]), vec![Ev::Print('中')]);
    // DCS 的头里也一样。
    assert_eq!(parse(&["\x1bP1中".as_bytes()]), vec![Ev::Print('中')]);
}

#[test]
fn utf8_errors_do_not_eat_what_follows() {
    // 截断的多字节序列后面跟 ASCII、跟另一个字符的开头、跟 ESC。
    assert_eq!(
        parse(&[b"\xe4\xb8A"]),
        vec![Ev::Print('\u{FFFD}'), Ev::Print('A')]
    );
    assert_eq!(
        parse(&[b"\xe4\xb8\xe4\xb8\xad"]),
        vec![Ev::Print('\u{FFFD}'), Ev::Print('中')]
    );
    assert_eq!(
        parse(&[b"\xe4\xb8\x1b[m"]),
        vec![Ev::Print('\u{FFFD}'), csi(&[], None, b"", 'm')]
    );
    // 过长编码、代理区、超出 Unicode 的值：替换，不当成合法字符。
    for bad in [
        &b"\xc0\xaf"[..],
        b"\xe0\x80\xaf",
        b"\xed\xa0\x80",
        b"\xf4\x90\x80\x80",
        b"\xff",
    ] {
        let mut seq = bad.to_vec();
        seq.push(b'k');
        let evs = parse(&[&seq]);
        assert_eq!(evs.last(), Some(&Ev::Print('k')), "{bad:?}");
        assert!(
            evs[..evs.len() - 1]
                .iter()
                .all(|e| *e == Ev::Print('\u{FFFD}'))
                && evs.len() > 1,
            "{bad:?}: {evs:?}"
        );
    }
    // 8 位的 C1（0x9B = CSI）在 UTF-8 下不是控制符。
    assert_eq!(
        parse(&[b"\x9b1mA"])[1..],
        [Ev::Print('1'), Ev::Print('m'), Ev::Print('A')]
    );
}

#[test]
fn csi_intermediates_and_private_markers_in_real_sequences() {
    // DECSCUSR `CSI 1 SP q`、DECSTR `CSI ! p`、DECRQM `CSI ? 1 $ p`、DECRQCRA `CSI 1;1 * y`、XTREPORTSGR `CSI 1;1;1;1 # |`
    assert_eq!(parse(&[b"\x1b[1 q"]), vec![csi(&[1], None, b" ", 'q')]);
    assert_eq!(parse(&[b"\x1b[!p"]), vec![csi(&[], None, b"!", 'p')]);
    assert_eq!(
        parse(&[b"\x1b[?1$p"]),
        vec![csi(&[1], Some(b'?'), b"$", 'p')]
    );
    assert_eq!(parse(&[b"\x1b[1;1*y"]), vec![csi(&[1, 1], None, b"*", 'y')]);
    assert_eq!(
        parse(&[b"\x1b[1;1;1;1#|"]),
        vec![csi(&[1, 1, 1, 1], None, b"#", '|')]
    );
    // 私有标记只在最前面有效；出现在参数之后整条忽略（吞到终结字节）。
    assert_eq!(parse(&[b"\x1b[1?hA"]), vec![Ev::Print('A')]);
    // 中间字节之后再来参数：忽略。
    assert_eq!(parse(&[b"\x1b[ 1qB"]), vec![Ev::Print('B')]);
}

#[test]
fn apc_is_collected() {
    assert_eq!(
        parse(&[b"\x1b_Gf=24\x1b\\b"]),
        vec![Ev::Apc(b"Gf=24".to_vec()), Ev::Print('b')]
    );
    assert_eq!(parse(&[b"\x1b_\x1b\\"]), vec![Ev::Apc(Vec::new())]);
}
