//! 图片命令 `APC G <控制键> ; <base64> ST` 的解析。纯解析：键的含义在 `mod.rs`。

/// 一条命令最多认这么多个键（规范里一共三十来个）；更多的算写错了。
const MAX_KEYS: usize = 64;

/// 控制键 → 数值。字符值（`a=T` 这一类）存成它的 ASCII 码。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Command {
    keys: Vec<(u8, i64)>,
}

/// 写错了的命令。`Command` 里是读懂了的那些键：应答要用编号。
pub(super) struct Malformed(pub Command);

impl Command {
    /// `data` 是 `G` 之后的内容。返回命令与（还没解码的）数据。不认识的键忽略；键不是单个字母、
    /// 值不合法的是写错了。同一个键写了两遍时后一个算数。
    pub fn parse(data: &[u8]) -> (Result<Command, Malformed>, &[u8]) {
        let (control, payload) = match data.iter().position(|&b| b == b';') {
            Some(i) => (&data[..i], &data[i + 1..]),
            None => (data, &[][..]),
        };
        let mut command = Command::default();
        let mut bad = false;
        for pair in control.split(|&b| b == b',').filter(|p| !p.is_empty()) {
            let [key, b'=', value @ ..] = pair else {
                bad = true;
                continue;
            };
            let value = match key {
                b'a' | b'd' | b'e' | b'o' | b't' => match value {
                    [c] if c.is_ascii_alphabetic() => Some(i64::from(*c)),
                    _ => None,
                },
                b'z' | b'H' | b'V' => number::<i32>(value).map(i64::from),
                b'f' | b's' | b'v' | b'S' | b'O' | b'i' | b'I' | b'p' | b'm' | b'q' | b'N'
                | b'x' | b'y' | b'w' | b'h' | b'X' | b'Y' | b'c' | b'r' | b'C' | b'U' | b'P'
                | b'Q' => number::<u32>(value).map(i64::from),
                _ => continue,
            };
            let Some(value) = value else {
                bad = true;
                continue;
            };
            command.keys.retain(|(k, _)| k != key);
            if command.keys.len() == MAX_KEYS {
                bad = true;
                break;
            }
            command.keys.push((*key, value));
        }
        let parsed = if bad {
            Err(Malformed(command))
        } else {
            Ok(command)
        };
        (parsed, payload)
    }

    pub fn has(&self, key: u8) -> bool {
        self.keys.iter().any(|(k, _)| *k == key)
    }

    pub fn get(&self, key: u8) -> Option<i64> {
        self.keys.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    /// 无符号的键；没给是 0（规范里它们的默认值都是 0）。
    pub fn num(&self, key: u8) -> u32 {
        self.get(key)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0)
    }

    /// 字符键。
    pub fn letter(&self, key: u8, default: u8) -> u8 {
        self.get(key)
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(default)
    }

    pub fn set(&mut self, key: u8, value: u32) {
        self.keys.retain(|(k, _)| *k != key);
        self.keys.push((key, i64::from(value)));
    }

    /// 这条命令是 `start` 那张图的后续块吗？规范要后续块只带 `m`（和 `q`）；有的客户端每一块都把第一块的
    /// 键重写一遍，也认。带了别的东西的是一条新命令（上一个程序传到一半被打断了）。
    pub fn continues(&self, start: &Command) -> bool {
        self.keys
            .iter()
            .all(|(k, v)| matches!(k, b'm' | b'q') || start.get(*k) == Some(*v))
    }

    /// 只带了 `m` / `q`。
    pub fn is_bare(&self) -> bool {
        self.keys.iter().all(|(k, _)| matches!(k, b'm' | b'q'))
    }

    pub fn iter(&self) -> impl Iterator<Item = (u8, i64)> {
        self.keys.iter().copied()
    }
}

fn number<T: std::str::FromStr>(value: &[u8]) -> Option<T> {
    // `+5` 能被 FromStr 认出来，规范里没有这种写法。
    if value.first() == Some(&b'+') {
        return None;
    }
    std::str::from_utf8(value).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Option<Command> {
        Command::parse(s.as_bytes()).0.ok()
    }

    #[test]
    fn spec_examples_parse() {
        let (c, payload) = Command::parse(b"f=24,s=10,v=20,o=z;QUJD");
        let c = c.ok().unwrap();
        assert_eq!((c.num(b'f'), c.num(b's'), c.num(b'v')), (24, 10, 20));
        assert_eq!((c.letter(b'o', 0), c.letter(b'a', b't')), (b'z', b't'));
        assert_eq!(payload, b"QUJD");
        let c = parse("a=d,d=Z,z=-1").unwrap();
        assert_eq!((c.letter(b'd', b'a'), c.get(b'z')), (b'Z', Some(-1)));
        assert_eq!(parse("i=4294967295").unwrap().num(b'i'), u32::MAX);
        // 没有数据、没有键、尾巴上的逗号。
        assert!(parse("m=1").is_some() && parse("").is_some() && parse("a=p,i=1,").is_some());
        // 不认识的键忽略；写两遍后一个算数。
        let c = parse("j=abc,i=1,i=2").unwrap();
        assert_eq!((c.has(b'j'), c.num(b'i')), (false, 2));
    }

    #[test]
    fn malformed_values_are_reported_with_the_ids_that_were_readable() {
        for bad in [
            "i=1,s=x",
            "i=1,s=-1",
            "i=1,s=+1",
            "i=1,s=4294967296",
            "i=1,s=",
            "i=1,a=TT",
            "i=1,a=1",
            "i=1,foo",
            "i=1,ab=1",
            "i=1,z=2147483648",
        ] {
            let Err(Malformed(c)) = Command::parse(bad.as_bytes()).0 else {
                panic!("{bad} accepted");
            };
            assert_eq!(c.num(b'i'), 1, "{bad}");
        }
    }

    #[test]
    fn continuation_chunks() {
        let start = parse("a=T,f=100,i=7,m=1").unwrap();
        for (next, want) in [
            ("m=1", true),
            ("m=0,q=2", true),
            ("a=T,f=100,i=7,m=0", true),
            ("a=T,f=100,i=8,m=1", false),
            ("a=p,i=7", false),
            ("s=1,v=1", false),
        ] {
            assert_eq!(parse(next).unwrap().continues(&start), want, "{next}");
        }
    }
}
