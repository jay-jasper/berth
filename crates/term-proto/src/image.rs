//! 附上的图片（`PutFile`）：两头用同一套规矩。只按内容认，不信文件名。

/// 单张上限。整帧上限是 `MAX_FRAME`（16 MiB）。
pub const MAX_IMAGE: usize = 10 * 1024 * 1024;

/// 是哪种图片：扩展名。不是我们收的四种之一：没有。
pub fn kind(data: &[u8]) -> Option<&'static str> {
    match data {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("webp"),
        _ => None,
    }
}

/// 收不收；收的话是哪种。`Err` 是给用户看的话。
pub fn check(data: &[u8]) -> Result<&'static str, String> {
    let kind = kind(data).ok_or("只能附 PNG、JPEG、GIF、WebP 图片")?;
    match data.len() <= MAX_IMAGE {
        true => Ok(kind),
        false => Err("图片太大：单张最多 10 MB".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_told_by_content() {
        assert_eq!(kind(b"\x89PNG\r\n\x1a\n..."), Some("png"));
        assert_eq!(kind(b"\xff\xd8\xff\xe0"), Some("jpg"));
        assert_eq!(kind(b"GIF89a"), Some("gif"));
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        for not in [
            &b""[..],
            b"\x89PNG",
            b"RIFF\0\0\0\0WAVE",
            b"<svg/>",
            b"%PDF",
        ] {
            assert_eq!(kind(not), None);
        }
        let mut big = b"GIF89a".to_vec();
        big.resize(MAX_IMAGE, 0);
        assert!(check(&big).is_ok());
        big.push(0);
        assert!(check(&big).is_err());
    }
}
