//! 阻塞读写（CLI 与测试用；daemon 在异步层自己用 `FrameReader`）。

use std::io::{ErrorKind, Read, Write};

use crate::frame::{FrameError, FrameReader};
use crate::frame_msg::Frame;

pub fn write_frame<W: Write>(w: &mut W, f: &Frame) -> Result<(), FrameError> {
    w.write_all(&f.encode()?)?;
    w.flush()?;
    Ok(())
}

pub struct FrameStream<R> {
    inner: R,
    reader: FrameReader,
    buf: Vec<u8>,
}

impl<R: Read> FrameStream<R> {
    pub fn new(inner: R) -> FrameStream<R> {
        FrameStream {
            inner,
            reader: FrameReader::new(),
            buf: vec![0; 8 * 1024],
        }
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// 下一个认识的帧；`Ok(None)` = 对端在帧边界上正常关闭。未知与保留种类的帧跳过。
    pub fn read(&mut self) -> Result<Option<Frame>, FrameError> {
        loop {
            while let Some(raw) = self.reader.next_frame()? {
                if let Some(frame) = Frame::decode(&raw)? {
                    return Ok(Some(frame));
                }
            }
            let n = match self.inner.read(&mut self.buf) {
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            if n == 0 {
                return if self.reader.has_partial() {
                    Err(FrameError::Decode("truncated".into()))
                } else {
                    Ok(None)
                };
            }
            self.reader.push(&self.buf[..n]);
        }
    }
}
