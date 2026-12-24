//! 终端图片的存储（S4c 规格 5.4）：term-core 的 `ImageHost`。
//!
//! 每个 pane 一份，字节只在内存里。数据来自 pane 里的程序，全都不可信：解压边解边限，尺寸先核对再分配，
//! PNG 只看签名与头、不解码（解码在窗口里）。读文件的任何失败对程序都是同一个说法，原因只进日志。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use term_core::graphics::{
    ImageError, ImageFormat, ImageHost, ImageSource, LoadRequest, LoadedImage, MAX_IMAGE_BYTES,
    MAX_IMAGE_SIDE,
};

/// 打开文件传输（`t=f` / `t=t`）的环境变量。默认关：它让 pane 里的程序（包括沙箱里的 agent）能叫 daemon
/// 去读用户读得到的文件。
pub const FILES_ENV: &str = "BERTH_IMAGE_FILES";

#[derive(Debug)]
pub struct StoredImage {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

type Map = HashMap<u64, Arc<StoredImage>>;

/// 一个 pane 的图片。克隆共用同一份：一个交给终端内核当宿主，一个留着答窗口的取图请求。
#[derive(Clone, Default)]
pub struct PaneImages {
    images: Arc<Mutex<Map>>,
    files: bool,
}

/// 句柄在整个 daemon 里不重复：窗口拿它当缓存的键。
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

impl PaneImages {
    pub fn new(files: bool) -> PaneImages {
        PaneImages {
            images: Arc::default(),
            files,
        }
    }

    pub fn get(&self, handle: u64) -> Option<Arc<StoredImage>> {
        self.lock().get(&handle).cloned()
    }

    fn lock(&self) -> MutexGuard<'_, Map> {
        self.images.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ImageHost for PaneImages {
    fn load(&mut self, request: &LoadRequest<'_>) -> Result<LoadedImage, ImageError> {
        let mut image = match request.source {
            ImageSource::Direct(data) => decode(request, data.to_vec())?,
            ImageSource::File {
                path,
                offset,
                size,
                temporary,
            } => {
                // 文件读到了、但里面不是图：也只说「读不到」，不告诉程序这个文件存在。
                let data = file::read(path, offset, size, temporary).map_err(|why| {
                    log::info!("image file refused: {why}");
                    ImageError::File
                })?;
                decode(request, data).map_err(|e| {
                    log::info!("image file is not a valid image: {e:?}");
                    ImageError::File
                })?
            }
        };
        // 解压、读文件时是翻倍着长的：多占的还回去，配额才和真占的内存对得上。
        image.data.shrink_to_fit();
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        let loaded = LoadedImage {
            handle,
            width: image.width,
            height: image.height,
            bytes: image.data.len(),
        };
        self.lock().insert(handle, Arc::new(image));
        Ok(loaded)
    }

    fn free(&mut self, handle: u64) {
        self.lock().remove(&handle);
    }

    fn files_allowed(&self) -> bool {
        self.files
    }
}

fn decode(r: &LoadRequest<'_>, data: Vec<u8>) -> Result<StoredImage, ImageError> {
    let channels = match r.format {
        ImageFormat::Rgb => 3,
        ImageFormat::Rgba => 4,
        ImageFormat::Png => return png(r, data),
    };
    let want = pixels(r.width, r.height)?
        .checked_mul(channels)
        .filter(|n| *n <= MAX_IMAGE_BYTES)
        .ok_or(ImageError::TooBig)?;
    let data = if r.compressed {
        inflate(&data, want)?
    } else {
        data
    };
    if data.len() != want {
        return Err(ImageError::BadData);
    }
    Ok(StoredImage {
        format: r.format,
        width: r.width,
        height: r.height,
        data,
    })
}

fn pixels(width: u32, height: u32) -> Result<usize, ImageError> {
    if width == 0 || height == 0 {
        return Err(ImageError::BadData);
    }
    if width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE {
        return Err(ImageError::TooBig);
    }
    Ok(width as usize * height as usize)
}

/// PNG：核对签名，从 IHDR（规范要求它是第一个块）读宽高。坏在后面的 PNG 这里看不出来，窗口解码时才知道。
fn png(r: &LoadRequest<'_>, data: Vec<u8>) -> Result<StoredImage, ImageError> {
    let data = if r.compressed {
        inflate(&data, MAX_IMAGE_BYTES)?
    } else {
        data
    };
    let header = data
        .strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")
        .and_then(|rest| rest.first_chunk::<8>())
        .ok_or(ImageError::BadData)?;
    let [a, b, c, d, e, f, g, h] = *header;
    let (width, height) = (
        u32::from_be_bytes([a, b, c, d]),
        u32::from_be_bytes([e, f, g, h]),
    );
    // 窗口解码成 RGBA 要用这么多内存。
    if pixels(width, height)? > MAX_IMAGE_BYTES / 4 {
        return Err(ImageError::TooBig);
    }
    Ok(StoredImage {
        format: ImageFormat::Png,
        width,
        height,
        data,
    })
}

/// 解 zlib，解出来超过 `limit` 立刻停。
fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, ImageError> {
    use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_zlib_with_limit};
    decompress_to_vec_zlib_with_limit(data, limit).map_err(|e| match e.status {
        TINFLStatus::HasMoreOutput => ImageError::TooBig,
        _ => ImageError::BadData,
    })
}

#[cfg(unix)]
mod file {
    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use rustix::fs::{AtFlags, FileType, Mode, OFlags};
    use term_core::graphics::MAX_IMAGE_BYTES;

    /// 名字里有这个字样的临时文件才可以删（规范说的是路径里有；发临时文件的程序都放在文件名里）。
    const TEMP_MARK: &str = "tty-graphics-protocol";

    /// 一个文件：打开着的目录与目录里的名字。从检查、读到删都相对同一个目录，
    /// 中途把路径上的某一级换成符号链接也指不到别处去。
    pub struct Located {
        dir: OwnedFd,
        /// `dir` 真正的路径（打开之后问系统的）。
        dir_path: PathBuf,
        name: OsString,
    }

    /// 读程序指的那个文件。错误的文字只给日志看。
    pub fn read(path: &[u8], offset: u32, size: u32, temporary: bool) -> Result<Vec<u8>, String> {
        locate(path)?.read(offset, size, temporary)
    }

    pub fn locate(path: &[u8]) -> Result<Located, String> {
        let path = Path::new(OsStr::from_bytes(path));
        if !path.is_absolute() {
            return Err("not an absolute path".into());
        }
        // 先跟完符号链接，再判断真正的那个文件。
        let real = path.canonicalize().map_err(|e| e.to_string())?;
        let (Some(parent), Some(name)) = (real.parent(), real.file_name()) else {
            return Err("not a file".into());
        };
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let dir = rustix::fs::open(parent, flags, Mode::empty())
            .map_err(|e| format!("{}: {e}", parent.display()))?;
        let dir_path = path_of(&dir).map_err(|e| e.to_string())?;
        let found = Located {
            dir,
            dir_path,
            name: name.to_owned(),
        };
        let at = found.dir_path.join(name);
        if !at.starts_with("/dev/shm")
            && ["/proc", "/sys", "/dev"].iter().any(|d| at.starts_with(d))
        {
            return Err(format!("{}: sensitive location", at.display()));
        }
        Ok(found)
    }

    #[cfg(target_vendor = "apple")]
    fn path_of(dir: &OwnedFd) -> std::io::Result<PathBuf> {
        let path = rustix::fs::getpath(dir)?;
        Ok(OsStr::from_bytes(path.as_bytes()).into())
    }

    #[cfg(not(target_vendor = "apple"))]
    fn path_of(dir: &OwnedFd) -> std::io::Result<PathBuf> {
        use std::os::fd::AsRawFd;
        std::fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd()))
    }

    impl Located {
        pub fn read(&self, offset: u32, size: u32, temporary: bool) -> Result<Vec<u8>, String> {
            let shown = self.dir_path.join(&self.name);
            let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", shown.display());
            // 打开之前先看是不是普通文件（打开设备本身就可能有副作用）；打开之后再看一遍，
            // 免得中间被换成管道之类：不跟符号链接、不阻塞。
            let stat = rustix::fs::statat(&self.dir, &self.name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|e| fail(&e))?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                return Err(fail(&"not a regular file"));
            }
            let flags = OFlags::RDONLY
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::NOCTTY
                | OFlags::CLOEXEC;
            let mut f: File = rustix::fs::openat(&self.dir, &self.name, flags, Mode::empty())
                .map_err(|e| fail(&e))?
                .into();
            let meta = f.metadata().map_err(|e| fail(&e))?;
            if !meta.is_file() {
                return Err(fail(&"not a regular file"));
            }
            let want = match (meta.len().checked_sub(u64::from(offset)), u64::from(size)) {
                (Some(left), 0) => left,
                (Some(left), size) if size <= left => size,
                _ => return Err(fail(&"smaller than claimed")),
            };
            if want > MAX_IMAGE_BYTES as u64 {
                return Err(fail(&format_args!("{want} bytes is too large")));
            }
            f.seek(SeekFrom::Start(u64::from(offset)))
                .map_err(|e| fail(&e))?;
            let mut data = Vec::new();
            f.take(want).read_to_end(&mut data).map_err(|e| fail(&e))?;
            if data.len() as u64 != want {
                return Err(fail(&"truncated while reading"));
            }
            if temporary && self.may_delete() {
                let _ = rustix::fs::unlinkat(&self.dir, &self.name, AtFlags::empty());
            }
            Ok(data)
        }

        /// 只删系统临时目录下、名字对得上的：别的照读不误，但不删。
        fn may_delete(&self) -> bool {
            let in_temp = ["/tmp", "/var/tmp", "/dev/shm"]
                .iter()
                .map(PathBuf::from)
                .chain([std::env::temp_dir()])
                .filter_map(|d| d.canonicalize().ok())
                .any(|d| self.dir_path.starts_with(d));
            in_temp && self.name.to_string_lossy().contains(TEMP_MARK)
        }
    }
}

/// Windows：图片直接传（`t=d`）照常；按文件、临时文件传的不读。
// shortcut: Windows 上不读程序指的文件（设备名、`\\.\` 路径、重解析点要另外防）；有人要时再做。待 Windows 实机验收。
#[cfg(not(unix))]
mod file {
    pub fn read(_: &[u8], _: u32, _: u32, _: bool) -> Result<Vec<u8>, String> {
        Err("reading image files is not supported on this platform".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniz_oxide::deflate::compress_to_vec_zlib;

    fn request(source: ImageSource<'_>, format: ImageFormat, size: (u32, u32)) -> LoadRequest<'_> {
        LoadRequest {
            source,
            format,
            compressed: false,
            width: size.0,
            height: size.1,
        }
    }

    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut d = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        d.extend(w.to_be_bytes());
        d.extend(h.to_be_bytes());
        d.extend([8, 6, 0, 0, 0]);
        d
    }

    fn load(
        data: &[u8],
        f: ImageFormat,
        size: (u32, u32),
        z: bool,
    ) -> Result<LoadedImage, ImageError> {
        let mut host = PaneImages::default();
        let mut r = request(ImageSource::Direct(data), f, size);
        r.compressed = z;
        host.load(&r)
    }

    #[test]
    fn sizes_are_checked_and_bytes_come_back() {
        use ImageFormat::*;
        let mut host = PaneImages::default();
        let a = host
            .load(&request(ImageSource::Direct(b"abcdef"), Rgb, (2, 1)))
            .unwrap();
        assert_eq!((a.width, a.height, a.bytes), (2, 1, 6));
        assert_eq!(host.get(a.handle).unwrap().data, b"abcdef");
        host.free(a.handle);
        assert!(host.get(a.handle).is_none());
        assert_eq!(load(b"abcde", Rgb, (2, 1), false), Err(ImageError::BadData));
        assert_eq!(load(b"", Rgba, (0, 5), false), Err(ImageError::BadData));
        assert_eq!(
            load(b"", Rgba, (10_000, 10_000), false),
            Err(ImageError::TooBig)
        );
        assert_eq!(load(b"", Rgb, (10_001, 1), false), Err(ImageError::TooBig));
    }

    #[test]
    fn zlib_is_bounded_by_the_expected_size() {
        use ImageFormat::*;
        let z = |d: &[u8]| compress_to_vec_zlib(d, 6);
        assert_eq!(load(&z(b"abcdef"), Rgb, (2, 1), true).unwrap().bytes, 6);
        // 解出来比说的多（炸弹）、少、不是 zlib。
        assert_eq!(
            load(&z(&vec![0; 10 << 20]), Rgb, (2, 1), true),
            Err(ImageError::TooBig)
        );
        assert_eq!(
            load(&z(b"abc"), Rgb, (2, 1), true),
            Err(ImageError::BadData)
        );
        assert_eq!(
            load(b"not zlib", Rgb, (2, 1), true),
            Err(ImageError::BadData)
        );
        assert_eq!(
            load(&z(&png_header(3, 4)), Png, (0, 0), true)
                .unwrap()
                .height,
            4
        );
    }

    #[test]
    fn png_dimensions_come_from_the_header() {
        use ImageFormat::Png;
        let l = load(&png_header(30, 40), Png, (0, 0), false).unwrap();
        assert_eq!((l.width, l.height), (30, 40));
        for (data, why) in [
            (b"GIF89a".to_vec(), ImageError::BadData),
            (png_header(0, 4), ImageError::BadData),
            (png_header(3, 4)[..20].to_vec(), ImageError::BadData),
            (png_header(9000, 9000), ImageError::TooBig),
            (png_header(u32::MAX, u32::MAX), ImageError::TooBig),
        ] {
            assert_eq!(load(&data, Png, (0, 0), false), Err(why));
        }
    }

    #[cfg(unix)]
    #[test]
    fn files_follow_the_rules_and_fail_alike() {
        use std::os::unix::ffi::OsStrExt;
        let dir = std::env::temp_dir().join(format!("berth-img-{}", std::process::id()));
        let marked = dir.join("sub");
        std::fs::create_dir_all(&marked).unwrap();
        let write = |p: &std::path::Path| std::fs::write(p, b"xxabcdef").unwrap();
        let read = |p: &std::path::Path, offset, size, temporary| {
            let mut host = PaneImages::new(true);
            host.load(&request(
                ImageSource::File {
                    path: p.as_os_str().as_bytes(),
                    offset,
                    size,
                    temporary,
                },
                ImageFormat::Rgb,
                (2, 1),
            ))
            .map(|l| host.get(l.handle).unwrap().data.clone())
        };
        let plain = dir.join("plain");
        write(&plain);
        let link = dir.join("link");
        std::os::unix::fs::symlink(&plain, &link).unwrap();
        assert_eq!(read(&plain, 2, 6, false).unwrap(), b"abcdef");
        assert_eq!(read(&link, 2, 0, false).unwrap(), b"abcdef");
        // 临时文件：名字对得上才删。
        assert!(read(&plain, 2, 0, true).is_ok() && plain.exists());
        let temp = marked.join("tty-graphics-protocol-a");
        write(&temp);
        assert!(read(&temp, 2, 0, false).is_ok() && temp.exists());
        assert!(read(&temp, 2, 0, true).is_ok() && !temp.exists());
        // 找到文件之后目录被换成指向别处的符号链接：读的、删的仍是原来那个，别处的同名文件没事。
        write(&temp);
        let victim = dir.join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        let precious = victim.join("tty-graphics-protocol-a");
        std::fs::write(&precious, b"precious").unwrap();
        let found = file::locate(temp.as_os_str().as_bytes()).unwrap();
        let moved = dir.join("moved");
        std::fs::rename(&marked, &moved).unwrap();
        std::os::unix::fs::symlink(&victim, &marked).unwrap();
        assert_eq!(found.read(0, 0, true).unwrap(), b"xxabcdef");
        assert!(precious.exists() && !moved.join("tty-graphics-protocol-a").exists());
        // 各种失败都是同一个错误：不存在、目录、管道、设备、相对路径、比说的小、内容不是图。
        let fifo = dir.join("fifo");
        let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: 以 NUL 结尾的路径。
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let zero = dir.join("zero");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        for (p, offset, size) in [
            (dir.join("missing"), 0, 0),
            (dir.clone(), 0, 0),
            (fifo, 0, 0),
            (zero, 0, 6),
            ("/dev/null".into(), 0, 0),
            ("plain".into(), 2, 0),
            (plain.clone(), 2, 7),
            (plain.clone(), 9, 0),
            (plain.clone(), 0, 0),
        ] {
            assert_eq!(
                read(&p, offset, size, false),
                Err(ImageError::File),
                "{p:?}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
