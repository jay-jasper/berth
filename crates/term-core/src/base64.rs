//! base64 解码（OSC 52 的剪贴板、终端图片的数据）。

/// base64（标准字母表；末尾的 `=` 可有可无）。有别的字符、长度不对：`None`。
pub(crate) fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let pad = text.iter().rev().take_while(|&&b| b == b'=').count();
    let digits = &text[..text.len() - pad];
    if pad > 2 || digits.len() % 4 == 1 {
        return None;
    }
    let value = |b: u8| -> Option<u32> {
        Some(u32::from(match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    };
    let mut out = Vec::with_capacity(digits.len() / 4 * 3 + 2);
    for chunk in digits.chunks(4) {
        let mut n = 0u32;
        for &b in chunk {
            n = n << 6 | value(b)?;
        }
        // 不足四个字符的一组：补齐位数，只取完整的字节。
        n <<= 6 * (4 - chunk.len());
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..chunk.len() - 1]);
    }
    Some(out)
}
