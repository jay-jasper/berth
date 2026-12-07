use term_core::parser::{MAX_INTERMEDIATES, MAX_OSC, MAX_PARAMS, Params, Parser, Perform};

#[derive(Debug, PartialEq)]
enum Ev {
    Print(char),
    Exec(u8),
    /// 参数按组记录：每组第一个是主参数，其余是冒号子参数。
    Csi(Vec<Vec<u16>>, Option<u8>, Vec<u8>, char),
    Esc(Vec<u8>, char),
    Osc(Vec<u8>),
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
    fn osc_dispatch(&mut self, data: &[u8]) {
        self.evs.push(Ev::Osc(data.to_vec()));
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
        fn osc_dispatch(&mut self, _: &[u8]) {}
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

#[test]
fn dcs_and_apc_are_ignored() {
    assert_eq!(parse(&[b"\x1bPq#0;1;2\x1b\\a"]), vec![Ev::Print('a')]);
    assert_eq!(parse(&[b"\x1b_Gf=24\x1b\\b"]), vec![Ev::Print('b')]);
}
