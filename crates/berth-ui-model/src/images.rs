//! 取图片的字节（S4c 计划 3）：哪张图在取、取到哪了。只算要发什么，不碰 IO。
//!
//! 一张图走过：要（`want`）→ 一块一块收（`data`）→ 取完，交给调用方解码 → `decoded`。
//! 同时最多有 `MAX_BUSY` 张在取或在解码，画面外的图不取。句柄只在一个 daemon 进程里不重复，所以连接一断
//! 就整个换成新的（`ImageLoader::default()`）。

use std::collections::HashSet;

use term_proto::msg::{ImageData, ImageFetch, ImageFormat};

const MAX_BUSY: usize = 2;
/// 一张图最多这么多字节（daemon 的上限也是它）。
pub const MAX_IMAGE_BYTES: u64 = 64 << 20;

/// 取完了、还没解码的图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawImage {
    pub handle: u64,
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

/// 收到一块之后该做什么。
#[derive(Clone, Debug, PartialEq)]
pub enum Got {
    /// 不是在等的那一块：忽略。
    Ignored,
    /// 接着要下一块。
    More(ImageFetch),
    /// 取完了：解码，完了调 `decoded`。
    Done(RawImage),
    /// 图已经不在 daemon 里了，或者回的东西对不上：不再取它。腾出了位置，该再看看还要取什么。
    Gone,
}

#[derive(Debug, Default)]
pub struct ImageLoader {
    loading: Vec<(ImageFetch, Vec<u8>)>,
    decoding: HashSet<u64>,
    /// daemon 说没有的：不再问（每帧都会问到）。
    gone: HashSet<u64>,
}

impl ImageLoader {
    /// 画面上有 `handles` 这些图，`have` 说哪些已经有了：要开始取哪些。
    pub fn want(
        &mut self,
        pane: &str,
        handles: impl IntoIterator<Item = u64>,
        have: impl Fn(u64) -> bool,
    ) -> Vec<ImageFetch> {
        let mut out = Vec::new();
        for handle in handles {
            if self.loading.len() + self.decoding.len() >= MAX_BUSY {
                break;
            }
            if have(handle)
                || self.gone.contains(&handle)
                || self.decoding.contains(&handle)
                || self.loading.iter().any(|(f, _)| f.handle == handle)
            {
                continue;
            }
            let fetch = ImageFetch {
                pane: pane.into(),
                handle,
                offset: 0,
            };
            self.loading.push((fetch.clone(), Vec::new()));
            out.push(fetch);
        }
        out
    }

    pub fn data(&mut self, d: ImageData) -> Got {
        let Some(i) = self
            .loading
            .iter()
            .position(|(f, _)| f.handle == d.handle && f.pane == d.pane)
        else {
            return Got::Ignored;
        };
        let (fetch, bytes) = &mut self.loading[i];
        let format = ImageFormat::try_from(d.format).unwrap_or(ImageFormat::Missing);
        let end = d.offset + d.bytes.len() as u64;
        // 一块字节都没有的也算对不上：否则会一直问下去。
        if format == ImageFormat::Missing
            || d.offset != fetch.offset
            || d.bytes.is_empty()
            || d.total > MAX_IMAGE_BYTES
            || end > d.total
        {
            self.loading.remove(i);
            self.gone.insert(d.handle);
            return Got::Gone;
        }
        bytes.extend_from_slice(&d.bytes);
        if end < d.total {
            fetch.offset = end;
            return Got::More(fetch.clone());
        }
        let (_, bytes) = self.loading.remove(i);
        self.decoding.insert(d.handle);
        Got::Done(RawImage {
            handle: d.handle,
            format,
            width: d.width,
            height: d.height,
            bytes,
        })
    }

    /// `Done` 交出去的那张解码完了（成不成都要调）。
    pub fn decoded(&mut self, handle: u64) {
        self.decoding.remove(&handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(handle: u64, offset: u64, bytes: &[u8], total: u64) -> ImageData {
        ImageData {
            pane: "p".into(),
            handle,
            format: ImageFormat::Rgb as i32,
            width: 2,
            height: 1,
            total,
            offset,
            bytes: bytes.to_vec(),
        }
    }

    fn handles(f: &[ImageFetch]) -> Vec<u64> {
        f.iter().map(|f| f.handle).collect()
    }

    #[test]
    fn an_image_is_pulled_piece_by_piece_and_two_at_a_time() {
        let mut l = ImageLoader::default();
        let none = |_| false;
        // 同一张图放了两次只取一次；最多两张；已经有的不取。
        assert_eq!(handles(&l.want("p", [1, 1, 2, 3], none)), [1, 2]);
        assert!(l.want("p", [1, 2, 3], none).is_empty());
        let Got::More(next) = l.data(chunk(1, 0, b"abcd", 6)) else {
            panic!()
        };
        assert_eq!((next.handle, next.offset), (1, 4));
        let Got::Done(raw) = l.data(chunk(1, 4, b"ef", 6)) else {
            panic!()
        };
        assert_eq!((raw.handle, &raw.bytes[..]), (1, &b"abcdef"[..]));
        // 解码中也占着位置。
        assert!(l.want("p", [1, 3], none).is_empty());
        l.decoded(1);
        assert_eq!(handles(&l.want("p", [1, 3], |h| h == 1)), [3]);
        // 丢掉的纹理可以再取。
        l.data(chunk(2, 0, b"abcdef", 6));
        l.decoded(2);
        assert_eq!(handles(&l.want("p", [1], none)), [1]);
    }

    #[test]
    fn missing_and_inconsistent_answers_end_the_load() {
        let missing = ImageData {
            pane: "p".into(),
            handle: 1,
            ..Default::default()
        };
        for bad in [
            missing,
            chunk(1, 3, b"abc", 6),
            chunk(1, 0, b"", 6),
            chunk(1, 0, b"abcdefg", 6),
            chunk(1, 0, b"abc", MAX_IMAGE_BYTES + 1),
        ] {
            let mut l = ImageLoader::default();
            l.want("p", [1], |_| false);
            assert_eq!(l.data(bad.clone()), Got::Gone, "{bad:?}");
            // 不再问它；迟到的块也不理。
            assert!(l.want("p", [1], |_| false).is_empty());
            assert_eq!(l.data(chunk(1, 0, b"abcdef", 6)), Got::Ignored);
        }
    }
}
