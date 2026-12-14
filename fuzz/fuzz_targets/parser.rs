//! 解析器：任意字节不 panic、不越过自己的上限，并且**怎么分块都得到同一串动作**——
//! PTY 的读取会把一个序列切在任何位置，解析的结果不能因此不同。
#![no_main]

use libfuzzer_sys::fuzz_target;
use term_core::parser::{
    MAX_APC, MAX_DCS, MAX_INTERMEDIATES, MAX_OSC, MAX_PARAMS, Params, Parser, Perform,
};

#[derive(Debug, PartialEq)]
enum Act {
    Print(char),
    Execute(u8),
    Csi(Vec<Vec<u16>>, bool, Option<u8>, Vec<u8>, u8),
    Esc(Vec<u8>, u8),
    Osc(Vec<u8>, bool),
    Dcs(Vec<Vec<u16>>, bool, Option<u8>, Vec<u8>, u8, Vec<u8>),
    Apc(Vec<u8>),
}

/// 解析器的每个出口都要记在这里：`Perform` 多了入口（DCS、APC……）而这里没记，「怎么分块都一样」
/// 对那一类序列就悄悄不成立了。以后要是为了性能加批量打印，先在这里把连续的 Print 合并再比。
#[derive(Default)]
struct Log(Vec<Act>);

impl Perform for Log {
    fn print(&mut self, c: char) {
        self.0.push(Act::Print(c));
    }

    fn execute(&mut self, byte: u8) {
        self.0.push(Act::Execute(byte));
    }

    fn csi_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
    ) {
        let groups: Vec<Vec<u16>> = params.groups().map(<[u16]>::to_vec).collect();
        assert!(groups.iter().map(Vec::len).sum::<usize>() <= MAX_PARAMS);
        assert!(groups.iter().all(|g| !g.is_empty()));
        assert_eq!(groups.is_empty(), params.is_empty());
        assert!(intermediates.len() <= MAX_INTERMEDIATES);
        self.0.push(Act::Csi(
            groups,
            params.overflowed(),
            private,
            intermediates.to_vec(),
            action,
        ));
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        assert!(intermediates.len() <= MAX_INTERMEDIATES);
        self.0.push(Act::Esc(intermediates.to_vec(), byte));
    }

    fn osc_dispatch(&mut self, data: &[u8], bell: bool) {
        // 剪贴板（OSC 52）有自己更高的上限。
        let limit = if data.starts_with(b"52;") {
            term_core::parser::MAX_OSC_CLIPBOARD
        } else {
            MAX_OSC
        };
        assert!(data.len() <= limit);
        self.0.push(Act::Osc(data.to_vec(), bell));
    }

    fn dcs_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
        data: &[u8],
    ) {
        let groups: Vec<Vec<u16>> = params.groups().map(<[u16]>::to_vec).collect();
        assert!(groups.iter().map(Vec::len).sum::<usize>() <= MAX_PARAMS);
        assert!(intermediates.len() <= MAX_INTERMEDIATES);
        assert!((0x40..=0x7E).contains(&action));
        assert!(data.len() <= MAX_DCS);
        self.0.push(Act::Dcs(
            groups,
            params.overflowed(),
            private,
            intermediates.to_vec(),
            action,
            data.to_vec(),
        ));
    }

    fn apc_dispatch(&mut self, data: &[u8]) {
        assert!(data.len() <= MAX_APC);
        self.0.push(Act::Apc(data.to_vec()));
    }
}

fuzz_target!(|data: &[u8]| {
    // 头两个字节决定分块的大小，其余是喂给解析器的内容。
    let Some((head, body)) = data.split_first_chunk::<2>() else {
        return;
    };
    let (mut whole, mut whole_log) = (Parser::new(), Log::default());
    whole.feed(&mut whole_log, body);

    let step = 1 + usize::from(head[0]) % 17;
    let (mut split, mut split_log) = (Parser::new(), Log::default());
    for chunk in body.chunks(step) {
        split.feed(&mut split_log, chunk);
    }
    assert_eq!(whole_log.0, split_log.0, "chunks of {step}");
    assert_eq!(whole.in_flight(), split.in_flight(), "chunks of {step}");

    // 再在任意一个位置切成两块对一次（逐字节的情况上面 step = 1 时已经覆盖）。
    let cut = usize::from(head[1]).min(body.len());
    let (mut two, mut two_log) = (Parser::new(), Log::default());
    two.feed(&mut two_log, &body[..cut]);
    two.feed(&mut two_log, &body[cut..]);
    assert_eq!(whole_log.0, two_log.0, "cut at {cut}");
});
