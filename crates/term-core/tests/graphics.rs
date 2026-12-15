//! 终端图片（Kitty 图形协议）的内核一侧。宿主是假的：它记着手里有哪些句柄，载入时只核对尺寸。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use term_core::graphics::{
    ImageError, ImageFormat, ImageHost, ImageSource, LoadRequest, LoadedImage,
};
use term_core::{TermEngine, Terminal};

#[derive(Default)]
struct Shared {
    next: u64,
    /// 句柄 → 占用字节。
    live: BTreeMap<u64, usize>,
    /// 最近一次请求的 (数据长度或路径, 是不是文件, 压缩)。
    last: Option<(Vec<u8>, bool, bool)>,
    files: bool,
}

struct Fake(Arc<Mutex<Shared>>);

impl ImageHost for Fake {
    fn load(&mut self, r: &LoadRequest<'_>) -> Result<LoadedImage, ImageError> {
        let mut s = self.0.lock().unwrap();
        let (data, file) = match r.source {
            ImageSource::Direct(d) => (d.to_vec(), false),
            ImageSource::File { path, .. } => (path.to_vec(), true),
        };
        s.last = Some((data.clone(), file, r.compressed));
        if file && data != b"/ok" {
            return Err(ImageError::File);
        }
        let (width, height, bytes) = match r.format {
            // 假的「PNG」：数据是 `宽x高`。
            ImageFormat::Png => {
                let text = if file {
                    "8x8".into()
                } else {
                    String::from_utf8_lossy(&data).into_owned()
                };
                let (w, h) = text.split_once('x').ok_or(ImageError::BadData)?;
                let side = |s: &str| s.trim().parse().map_err(|_| ImageError::BadData);
                (side(w)?, side(h)?, data.len())
            }
            f => {
                let px = if f == ImageFormat::Rgb { 3 } else { 4 };
                let want = r.width as usize * r.height as usize * px;
                if !r.compressed && data.len() != want {
                    return Err(ImageError::BadData);
                }
                (r.width, r.height, want)
            }
        };
        s.next += 1;
        let handle = s.next;
        s.live.insert(handle, bytes);
        Ok(LoadedImage {
            handle,
            width,
            height,
            bytes,
        })
    }

    fn free(&mut self, handle: u64) {
        let gone = self.0.lock().unwrap().live.remove(&handle);
        assert!(
            gone.is_some(),
            "handle {handle} freed twice or never loaded"
        );
    }

    fn files_allowed(&self) -> bool {
        self.0.lock().unwrap().files
    }
}

struct T {
    t: Terminal,
    host: Arc<Mutex<Shared>>,
}

const QUOTA: usize = 64 * 1024 * 1024;

/// 20×10 的屏幕，一格 10×20 像素。
fn term() -> T {
    sized(20, 10, QUOTA)
}

fn sized(cols: u16, rows: u16, quota: usize) -> T {
    let host = Arc::new(Mutex::new(Shared::default()));
    let mut t = Terminal::new(cols, rows);
    t.set_cell_pixels(10, 20);
    t.set_image_host(Some(Box::new(Fake(host.clone()))), quota);
    T { t, host }
}

fn b64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = u32::from(c[0]) << 16
            | u32::from(*c.get(1).unwrap_or(&0)) << 8
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// 一条图片命令；数据在这里编码。
fn g(keys: &str, data: &str) -> String {
    format!("\x1b_G{keys};{}\x1b\\", b64(data.as_bytes()))
}

impl T {
    fn feed(&mut self, s: &str) -> &mut T {
        self.t.feed(s.as_bytes(), &mut Vec::new());
        self.check();
        self
    }

    /// 喂进去，取应答（去掉 `ESC _ G` 与 `ESC \`，几条用空格隔开）。
    fn ask(&mut self, s: &str) -> String {
        self.feed(s);
        String::from_utf8(self.t.take_replies())
            .unwrap()
            .replace("\x1b_G", " ")
            .replace("\x1b\\", "")
            .trim()
            .to_string()
    }

    /// 宿主手里的与账本上的一致。
    fn check(&self) {
        let (bytes, count) = self.t.image_usage();
        let live = &self.host.lock().unwrap().live;
        assert_eq!(count, live.len());
        assert_eq!(bytes, live.values().map(|b| b + 1024).sum::<usize>());
        for p in self.t.images() {
            assert!(live.contains_key(&p.handle));
        }
    }

    /// 看得见的放置的 (列, 行)。
    fn at(&self) -> Vec<(u16, i32)> {
        self.t.images().iter().map(|p| (p.col, p.row)).collect()
    }

    fn count(&self) -> usize {
        self.t.image_usage().1
    }
}

#[test]
fn without_a_host_nothing_is_answered_or_kept() {
    let mut t = Terminal::new(20, 10);
    t.set_cell_pixels(10, 20);
    let probe = format!("{}\x1b[c", g("i=31,s=1,v=1,a=q,f=24", "abc"));
    t.feed(probe.as_bytes(), &mut Vec::new());
    t.feed(g("a=T,f=100,i=1", "10x20").as_bytes(), &mut Vec::new());
    // 只有 DA1 的应答：程序判定不支持。
    assert_eq!(t.take_replies(), b"\x1b[?62;6;21;22;28c");
    assert!(t.images().is_empty() && t.cursor() == (0, 0));
}

#[test]
fn the_support_probe_is_answered_before_da1() {
    let mut t = term();
    let reply = t.ask(&format!("{}\x1b[c", g("i=31,s=1,v=1,a=q,t=d,f=24", "abc")));
    assert!(reply.starts_with("i=31;OK\x1b[?62"), "{reply:?}");
    // 查询不留下图，也不动同编号的图；没有编号的查询不应答。
    assert_eq!(t.count(), 0);
    t.ask(&g("i=31,f=100", "5x5"));
    assert_eq!(t.ask(&g("i=31,s=1,v=1,a=q,f=24", "abc")), "i=31;OK");
    assert_eq!(t.count(), 1);
    assert_eq!(t.ask(&g("s=1,v=1,a=q,f=24", "abc")), "");
    assert_eq!(
        t.ask(&g("i=3,s=2,v=1,a=q,f=24", "abc")),
        "i=3;EINVAL:Invalid image data"
    );
}

#[test]
fn transmit_then_place_by_id_and_number() {
    let mut t = term();
    assert_eq!(t.ask(&g("i=10,f=100", "30x40")), "i=10;OK");
    assert!(t.at().is_empty());
    assert_eq!(t.ask("\x1b[3;4H\x1b_Ga=p,i=10,p=7\x1b\\"), "i=10,p=7;OK");
    assert_eq!(t.at(), [(3, 2)]);
    assert_eq!(t.ask("\x1b_Ga=p,i=11\x1b\\"), "i=11;ENOENT:No such image");
    // 序号：编号由我们分配；之后按序号引用的是最新的那张。
    let first = t.ask(&g("I=13,f=100", "1x1"));
    let second = t.ask(&g("I=13,f=100", "2x2"));
    assert!(first.starts_with("i=") && first.ends_with(",I=13;OK") && first != second);
    let placed = t.ask("\x1b_Ga=p,I=13\x1b\\");
    assert_eq!(placed, second);
    assert_eq!(t.t.images().last().unwrap().source, [0, 0, 2, 2]);
    // 两个都给是错的。
    assert_eq!(
        t.ask(&g("i=1,I=2,f=100", "1x1")),
        "i=1,I=2;EINVAL:Both image id and image number given"
    );
}

#[test]
fn quiet_levels_and_anonymous_commands() {
    let mut t = term();
    assert_eq!(t.ask(&g("i=1,f=100,q=1", "1x1")), "");
    assert_eq!(
        t.ask(&g("i=1,f=100,q=1", "bad")),
        "i=1;EINVAL:Invalid image data"
    );
    assert_eq!(t.ask(&g("i=1,f=100,q=2", "bad")), "");
    // 没有编号的：画，但不答。
    assert_eq!(t.ask(&g("a=T,f=100", "10x20")), "");
    assert_eq!(t.at().len(), 1);
    // 没有编号、又没放的图留着也指不到：不留。
    t.feed(&g("a=t,f=100", "10x20"));
    assert_eq!(t.count(), 1);
}

#[test]
fn chunks_are_joined_and_interruptions_drop_them() {
    let mut t = term();
    // 后续块只带 m；中间的块不应答。
    assert_eq!(t.ask("\x1b_Ga=T,f=24,s=2,v=1,i=5,m=1;YWJj\x1b\\"), "");
    assert_eq!(t.ask("\x1b_Gm=0;ZGVm\x1b\\"), "i=5;OK");
    assert_eq!(t.host.lock().unwrap().last.as_ref().unwrap().0, b"abcdef");
    // 每一块都把键重写一遍的客户端。
    t.feed("\x1b_Gf=24,s=2,v=1,i=6,m=1;YWJj\x1b\\");
    assert_eq!(t.ask("\x1b_Gf=24,s=2,v=1,i=6,m=0;ZGVm\x1b\\"), "i=6;OK");
    // 传到一半来了删除、放置、或者另一张图：前一张作废，剩下的块不起作用。
    for other in ["\x1b_Ga=d,d=i,i=99\x1b\\", "\x1b_Ga=p,i=5,q=2\x1b\\"] {
        t.feed("\x1b_Gf=24,s=2,v=1,i=8,m=1;YWJj\x1b\\").feed(other);
        assert_eq!(t.ask("\x1b_Gm=0;ZGVm\x1b\\"), "");
        assert_eq!(t.ask("\x1b_Ga=p,i=8\x1b\\"), "i=8;ENOENT:No such image");
    }
    t.feed("\x1b_Gf=24,s=2,v=1,i=8,m=1;YWJj\x1b\\");
    assert_eq!(t.ask(&g("i=9,f=100", "1x1")), "i=9;OK");
    // 特性查询不打断。
    t.feed("\x1b_Gf=24,s=2,v=1,i=8,m=1;YWJj\x1b\\");
    assert_eq!(t.ask("\x1b_Ga=q,i=1,e=t\x1b\\"), "i=1,e=t;OK");
    assert_eq!(t.ask("\x1b_Gm=0;ZGVm\x1b\\"), "i=8;OK");
    // 一条超长的命令被丢掉：拼不成了。
    t.feed("\x1b_Gf=24,s=2,v=1,i=12,m=1;YWJj\x1b\\");
    let huge = format!("\x1b_Gm=1;{}\x1b\\", "A".repeat(1 << 20));
    assert_eq!(t.ask(&huge), "i=12;EFBIG:Image too large");
    assert_eq!(t.ask("\x1b_Gm=0;ZGVm\x1b\\"), "");
}

#[test]
fn unchunked_data_up_to_a_megabyte_and_wrapped_base64() {
    let mut t = term();
    let data = "x".repeat(300 * 300 * 4);
    assert_eq!(t.ask(&g("i=1,s=300,v=300", &data)), "i=1;OK");
    // GNU base64 的输出每 76 个字符一个换行。
    assert_eq!(t.ask("\x1b_Gi=2,f=24,s=2,v=1;YWJj\nZGVm\n\x1b\\"), "i=2;OK");
}

#[test]
fn unsupported_features_are_refused_and_files_look_unreadable() {
    let mut t = term();
    for keys in [
        "i=1,t=s,s=1,v=1",
        "i=1,f=8,s=1,v=1",
        "i=1,f=16,s=1,v=1",
        "i=1,a=f,s=1,v=1",
        "i=1,a=a",
        "i=1,a=c",
        "i=1,a=T,f=100,U=1",
        "i=1,a=T,f=100,P=3",
        "i=1,a=T,f=100,C=2",
    ] {
        assert_eq!(
            t.ask(&g(keys, "1x1")),
            "i=1;EINVAL:Unsupported graphics feature",
            "{keys}"
        );
    }
    t.ask(&g("i=2,f=100", "1x1"));
    assert_eq!(
        t.ask("\x1b_Ga=p,i=2,U=1\x1b\\"),
        "i=2;EINVAL:Unsupported graphics feature"
    );
    // 文件传输关着：和读不到一样，宿主根本没被问。
    t.host.lock().unwrap().last = None;
    let bad = "i=1;EBADF:Failed to read image file";
    assert_eq!(t.ask(&g("i=1,f=100,t=f", "/ok")), bad);
    assert!(t.host.lock().unwrap().last.is_none());
    t.host.lock().unwrap().files = true;
    assert_eq!(t.ask(&g("i=1,f=100,t=f", "/nope")), bad);
    assert_eq!(t.ask(&g("i=1,f=100,t=f", "/ok")), "i=1;OK");
    // 太大、尺寸没给。
    assert_eq!(
        t.ask(&g("i=1,s=10001,v=1", "")),
        "i=1;EFBIG:Image too large"
    );
    assert_eq!(t.ask(&g("i=1", "abcd")), "i=1;EINVAL:Invalid image data");
    assert_eq!(
        t.ask("\x1b_Gi=1,f=100;!!!\x1b\\"),
        "i=1;EINVAL:Invalid image data"
    );
}

#[test]
fn feature_queries_report_exactly_what_is_accepted() {
    let mut t = term();
    assert_eq!(t.ask("\x1b_Ga=q,i=31,e=T,U=1,C=1\x1b\\"), "i=31,e=T,C=1;OK");
    assert_eq!(t.ask("\x1b_Ga=q,i=31,e=f,r=1,X=1\x1b\\"), "i=31;OK");
    assert_eq!(
        t.ask("\x1b_Ga=q,i=31,e=t,t=f,f=100\x1b\\"),
        "i=31,e=t,f=100;OK"
    );
    t.host.lock().unwrap().files = true;
    assert_eq!(
        t.ask("\x1b_Ga=q,i=31,e=t,t=f,o=z\x1b\\"),
        "i=31,e=t,t=f,o=z;OK"
    );
    t.host.lock().unwrap().files = false;
    // 逐键：查询说支持的，真发时不被拒；说不支持的，真发时被拒或者这个动作本来就不看它。
    t.feed(&g("i=1,f=100", "50x50"));
    for pair in [
        "C=1", "U=1", "P=1", "H=1", "V=-1", "Q=1", "c=3", "r=3", "z=-5", "x=1", "w=3", "X=2",
    ] {
        let says = t
            .ask(&format!("\x1b_Ga=q,i=9,e=p,{pair}\x1b\\"))
            .contains(pair);
        let works = t.ask(&format!("\x1b_Ga=p,i=1,{pair}\x1b\\")) == "i=1;OK";
        assert_eq!(says, works, "{pair}");
    }
    for pair in ["f=24", "f=100", "f=8", "f=16", "t=s", "t=f", "t=t", "o=z"] {
        let says = t
            .ask(&format!("\x1b_Ga=q,i=9,e=t,{pair}\x1b\\"))
            .contains(pair);
        let data = if pair == "f=100" { "1x1" } else { "abc" };
        let works = t.ask(&g(&format!("a=q,i=9,s=1,v=1,f=24,{pair}"), data)) == "i=9;OK";
        assert_eq!(says, works, "{pair}");
    }
}

/// 占的大小与偏移，单位是格，保留两位小数。
fn geometry(keys: &str, image: &str) -> Option<[f32; 4]> {
    let mut t = term();
    t.feed(&g(&format!("a=T,f=100,{keys}"), image));
    let p = *t.t.images().first()?;
    Some([p.x, p.y, p.width, p.height].map(|v| (v * 100.0).round() / 100.0))
}

#[test]
fn placements_are_sized_like_the_spec_says() {
    // 一格 10×20。原大小。
    assert_eq!(geometry("", "30x40"), Some([0.0, 0.0, 3.0, 2.0]));
    assert_eq!(geometry("X=5,Y=10", "30x40"), Some([0.5, 0.5, 3.0, 2.0]));
    // 只给列或行：另一个按比例。
    assert_eq!(geometry("c=6", "30x40"), Some([0.0, 0.0, 6.0, 4.0]));
    assert_eq!(geometry("r=4", "30x40"), Some([0.0, 0.0, 6.0, 4.0]));
    // 两个都给：不拉伸，居中留边。
    assert_eq!(geometry("c=6,r=2", "30x40"), Some([1.5, 0.0, 3.0, 2.0]));
    assert_eq!(geometry("c=3,r=4", "30x40"), Some([0.0, 1.0, 3.0, 2.0]));
    // 源矩形与图片求交；落在图片外面的不画。
    assert_eq!(
        geometry("x=10,y=20,w=99,h=10", "30x40"),
        Some([0.0, 0.0, 2.0, 0.5])
    );
    assert_eq!(geometry("x=30", "30x40"), None);
    assert_eq!(geometry("c=4000", "30x40"), None);
    // 不知道单元格多大：不能放。
    let mut t = term();
    t.t.set_cell_pixels(0, 0);
    assert_eq!(
        t.ask(&g("a=T,f=100,i=1", "1x1")),
        "i=1;EINVAL:Cell size unknown"
    );
}

#[test]
fn the_cursor_moves_past_the_image_and_scrolls_when_needed() {
    let mut t = term();
    t.feed(&format!("\x1b[2;3H{}", g("a=T,f=100", "30x40")));
    assert_eq!(t.t.cursor(), (5, 2));
    // C=1：不动。
    t.feed(&g("a=T,f=100,C=1", "30x40"));
    assert_eq!(t.t.cursor(), (5, 2));
    // 占满右边：到下一行行首。
    t.feed(&format!("\x1b[1;18H{}", g("a=T,f=100", "30x40")));
    assert_eq!(t.t.cursor(), (0, 2));
    // 屏幕底放不下：上滚，图片整个看得见（占 4 行，最后一行是第 9 行）。
    let mut t = term();
    t.feed(&format!("top\x1b[10;1H{}", g("a=T,f=100", "30x80")));
    assert_eq!((t.at(), t.t.cursor()), (vec![(0, 6)], (3, 9)));
    assert_eq!(t.t.scrollback().rows, 3);
    // 比屏幕还高：滚进历史的部分行号是负的。
    let mut t = term();
    t.feed(&g("a=T,f=100", "30x300"));
    assert_eq!((t.at(), t.t.cursor()), (vec![(0, -5)], (3, 9)));
}

#[test]
fn replacing_images_and_placements() {
    let mut t = term();
    t.feed(&g("a=T,f=100,i=1,p=1", "10x20"));
    // 同图同编号的放置互相替换；不给编号的各是各的。
    t.feed("\x1b[5;5H\x1b_Ga=p,i=1,p=1\x1b\\");
    assert_eq!(t.at(), [(4, 4)]);
    t.feed("\x1b[1;1H\x1b_Ga=p,i=1,C=1\x1b\\\x1b_Ga=p,i=1,C=1\x1b\\");
    assert_eq!(t.at().len(), 3);
    // 重发同一个编号：旧图和它的放置都没了，哪怕新的还没传完。
    t.feed("\x1b_Gi=1,f=24,s=2,v=1,m=1;YWJj\x1b\\");
    assert_eq!((t.at().len(), t.count()), (0, 0));
    t.feed("\x1b_Gm=0;ZGVm\x1b\\");
    assert_eq!((t.at().len(), t.count()), (0, 1));
}

#[test]
fn stacking_order() {
    let mut t = term();
    t.feed(&g("f=100,i=2", "2x2")).feed(&g("f=100,i=1", "1x1"));
    for keys in ["i=2,z=5", "i=2", "i=1", "i=1,z=-1"] {
        t.feed(&format!("\x1b_Ga=p,{keys}\x1b\\"));
    }
    let order: Vec<(i32, u32)> = t.t.images().iter().map(|p| (p.z, p.source[2])).collect();
    // 图 2 先传：同 z 时它在图 1 下面（按先后，不按编号）。
    assert_eq!(order, [(-1, 1), (0, 2), (0, 1), (5, 2)]);
    // 没有编号的、按序号分配编号的：后画的总在上面。
    let mut t = term();
    for (keys, size) in [("i=1", "1x1"), ("", "2x2"), ("I=1", "3x3"), ("I=2", "4x4")] {
        t.feed(&g(&format!("a=T,f=100,C=1,{keys}"), size));
    }
    let order: Vec<u32> = t.t.images().iter().map(|p| p.source[2]).collect();
    assert_eq!(order, [1, 2, 3, 4]);
}

#[test]
fn every_way_to_delete() {
    // 三张图：1 在 (0,0) 占 2×1；2 在 (4,0) z=3；3 在 (0,4)。光标停在 (0,0)。
    let setup = |t: &mut T| {
        for (id, pos, extra) in [(1, "1;1", ""), (2, "1;5", ",z=3"), (3, "5;1", ",p=9")] {
            let put = g(&format!("a=T,f=100,i={id}{extra}"), "20x20");
            t.feed(&format!("\x1b[{pos}H{put}"));
        }
        t.feed("\x1b[1;1H");
    };
    // (命令, 剩下的放置, 剩下的图)
    let rest = [(0, 0), (4, 0), (0, 4)];
    for (keys, left, images) in [
        ("", vec![], 3),
        ("d=A", vec![], 0),
        ("d=i,i=1", vec![rest[1], rest[2]], 3),
        ("d=I,i=1", vec![rest[1], rest[2]], 2),
        ("d=I,i=3,p=8", rest.to_vec(), 3),
        ("d=I,i=3,p=9", vec![rest[0], rest[1]], 2),
        ("d=c", vec![rest[1], rest[2]], 3),
        ("d=P,x=2,y=1", vec![rest[1], rest[2]], 2),
        ("d=p,x=3,y=1", rest.to_vec(), 3),
        ("d=q,x=5,y=1,z=0", rest.to_vec(), 3),
        ("d=Q,x=5,y=1,z=3", vec![rest[0], rest[2]], 2),
        ("d=R,x=1,y=2", vec![rest[2]], 1),
        ("d=X,x=1", vec![rest[1]], 1),
        ("d=Y,y=1", vec![rest[2]], 1),
        ("d=Z,z=3", vec![rest[0], rest[2]], 2),
        ("d=k", rest.to_vec(), 3),
    ] {
        let mut t = term();
        setup(&mut t);
        t.t.take_replies();
        let cmd = if keys.is_empty() {
            "a=d".into()
        } else {
            format!("a=d,{keys}")
        };
        assert_eq!(t.ask(&format!("\x1b_G{cmd}\x1b\\")), "", "{keys}");
        let mut at = t.at();
        at.sort_by_key(|(x, y)| (*y, *x));
        assert_eq!((at, t.count()), (left, images), "{keys}");
    }
    // 按序号删最新的；没有放置的图点名删。
    let mut t = term();
    t.feed(&g("I=7,f=100", "1x1")).feed(&g("I=7,f=100", "2x2"));
    t.feed("\x1b_Ga=d,d=n,I=7\x1b\\");
    assert_eq!(t.count(), 2);
    t.feed("\x1b_Ga=d,d=N,I=7\x1b\\");
    assert_eq!(t.count(), 1);
}

#[test]
fn images_scroll_with_the_text() {
    let mut t = term();
    t.feed(&format!("\x1b[5;1H{}", g("a=T,f=100,i=1,C=1", "10x40")));
    t.feed("\x1b[10;1H\n\n");
    assert_eq!(t.at(), [(0, 2)]);
    // 滚进历史：看不见了，图还在；下滚（不取历史）不把它带回来。
    t.feed("\n\n\n");
    assert_eq!(t.at(), [(0, -1)]);
    t.feed("\n");
    assert_eq!((t.at().len(), t.count()), (0, 1));
    t.feed("\x1b[T");
    assert!(t.at().is_empty());
    // 屏幕变高，从历史取回行：跟着回来。
    t.t.resize(20, 12);
    assert_eq!(t.at(), [(0, 0)]);
    // 反向滚动把它推出屏幕底：没了。
    t.feed("\x1b[99T");
    t.t.resize(20, 30);
    assert!(t.at().is_empty());
}

#[test]
fn placements_die_with_their_history_rows() {
    let host = Arc::new(Mutex::new(Shared::default()));
    let mut t = T {
        t: Terminal::with_scrollback(20, 4, 2000),
        host: host.clone(),
    };
    t.t.set_cell_pixels(10, 20);
    t.t.set_image_host(Some(Box::new(Fake(host))), QUOTA);
    t.feed(&g("a=T,f=100", "10x20"));
    t.feed(&"some text\r\n".repeat(200));
    assert_eq!(t.count(), 0);
}

#[test]
fn region_scrolling_moves_only_images_inside() {
    let img = |pos: &str| format!("\x1b[{pos}H{}", g("a=T,f=100,C=1", "10x40"));
    // 区域 3–8 行：里面的动，外面的、跨边界的不动。
    let mut t = term();
    t.feed(&(img("1;1") + &img("2;3") + &img("5;5") + "\x1b[3;8r\x1b[8;1H\n"));
    assert_eq!(t.at(), [(0, 0), (2, 1), (4, 3)]);
    // 伸出去的部分裁掉：剩下的是原图的下半截；全出去了就没了。
    t.feed("\n\n");
    assert_eq!(t.at(), [(0, 0), (2, 1), (4, 2)]);
    let p = t.t.images()[2];
    assert_eq!((p.y, p.height, p.source), (0.0, 1.0, [0, 20, 10, 20]));
    t.feed("\n");
    assert_eq!(t.at(), [(0, 0), (2, 1)]);
    // 一行一行地来回滚，和一次滚到位裁得一样（每次都从原图算）。
    let mut t = term();
    t.feed(&format!("\x1b[4;1H{}", g("a=T,f=100,C=1,i=1,r=3", "7x5")));
    t.feed("\x1b[3;8r\x1b[S\x1b[S\x1b[T\x1b[T\x1b[T\x1b[T");
    let p = t.t.images()[0];
    assert_eq!(
        (p.row, p.y, p.height, p.source),
        (6, 0.0, 2.0, [0, 2, 7, 3])
    );
    t.feed("\x1b[T");
    let p = t.t.images()[0];
    assert_eq!((p.row, p.height, p.source), (7, 1.0, [0, 2, 7, 1]));
    t.feed("\x1b[T");
    assert!(t.at().is_empty());
    // 左右边距也算。
    let mut t = term();
    t.feed(&(img("5;5") + &img("5;15") + "\x1b[?69h\x1b[3;10s\x1b[8;5H\x1b[S"));
    assert_eq!(t.at(), [(4, 3), (14, 4)]);
    // IL / DL 不带图片。
    let mut t = term();
    t.feed(&(img("5;5") + "\x1b[1;1H\x1b[L\x1b[M\x1b[M"));
    assert_eq!(t.at(), [(4, 4)]);
}

#[test]
fn what_clears_images_and_what_does_not() {
    let put = g("a=T,f=100,i=1", "30x40");
    for (seq, kept) in [
        ("\x1b[H\x1b[J", true),
        ("\x1b[H\x1b[2K", true),
        ("\x1b[Hover the image", true),
        ("\x1b[?2J", true),
        ("\x1b[3J", true),
        ("\x1b[2J", false),
        ("\x1bc", false),
    ] {
        let mut t = term();
        t.feed(&put).feed(seq);
        assert_eq!(t.at().len(), usize::from(kept), "{seq:?}");
        assert_eq!(t.count(), usize::from(kept), "{seq:?}");
        // 全复位之后仍然支持图片。
        assert_eq!(
            t.ask(&g("i=9,f=100,a=q", "1x1")).split(' ').next_back(),
            Some("i=9;OK")
        );
    }
    // ED 3 清掉历史里的。
    let mut t = term();
    t.feed(&put).feed(&"\r\n".repeat(20));
    assert_eq!(t.count(), 1);
    t.feed("\x1b[3J");
    assert_eq!(t.count(), 0);
}

#[test]
fn the_two_screens_have_their_own_images() {
    let mut t = term();
    t.feed(&g("a=T,f=100,i=1", "10x20")).feed("\x1b[?1049h");
    assert!(t.at().is_empty());
    assert_eq!(
        t.ask("\x1b_Ga=p,i=1\x1b\\").split(' ').next_back(),
        Some("image")
    );
    t.feed(&g("a=T,f=100,i=1", "20x20"));
    assert_eq!((t.at().len(), t.count()), (1, 2));
    // 离开时备用屏的图丢掉，主屏的还在。
    t.feed("\x1b[?1049l");
    assert_eq!((t.at(), t.count()), (vec![(0, 0)], 1));
}

#[test]
fn quota_evicts_unplaced_then_offscreen_then_old() {
    // 每张图 100×100×4 = 40000 + 1024；配额放得下 4 张多一点。
    let mut t = sized(20, 10, 170_000);
    let data = "x".repeat(40_000);
    let send = |a: &str, id: u32| g(&format!("a={a},i={id},s=100,v=100,c=1,r=1,C=1"), &data);
    let has = |t: &mut T, id: u32| {
        !t.ask(&format!("\x1b_Ga=p,i={id},c=1\x1b\\"))
            .contains("ENOENT")
    };
    t.feed(&send("T", 1)).feed(&"\r\n".repeat(12));
    t.feed(&send("T", 2))
        .feed(&send("t", 3))
        .feed(&send("T", 4));
    assert_eq!(t.count(), 4);
    t.feed(&send("T", 5));
    t.t.take_replies();
    assert!(!has(&mut t, 3), "unplaced goes first");
    t.feed(&send("T", 6));
    t.t.take_replies();
    assert!(!has(&mut t, 1), "then the one scrolled off");
    t.feed(&send("T", 7));
    t.t.take_replies();
    assert!(
        !has(&mut t, 2) && has(&mut t, 4),
        "then the oldest on screen"
    );
    // 一张图超过配额的四分之一：拒绝。
    let big = "x".repeat(120 * 100 * 4);
    assert_eq!(
        t.ask(&g("i=8,s=120,v=100", &big)),
        "i=8;ENOSPC:Image exceeds the storage quota"
    );
    // 正好四分之一的放得下（4096×4096 的 RGBA 对默认配额就是这样）。
    let mut t = sized(20, 10, 160_000);
    assert_eq!(t.ask(&g("i=8,s=100,v=100", &data)), "i=8;OK");
}

#[test]
fn counts_are_bounded() {
    let mut t = term();
    t.feed(&g("i=1,f=100,q=2", "1x1"));
    t.feed(&"\x1b_Ga=p,i=1,q=2,C=1\x1b\\".repeat(3000));
    assert_eq!(t.at().len(), 1024);
    let many: String = (1..=5000)
        .map(|i| g(&format!("i={i},f=100,q=2"), "1x1"))
        .collect();
    t.feed(&many);
    assert_eq!(t.count(), 4096);
}

#[test]
fn removing_the_host_frees_everything() {
    let mut t = term();
    t.feed(&g("a=T,f=100", "1x1")).feed(&g("i=3,f=100", "1x1"));
    t.t.set_image_host(None, QUOTA);
    assert!(t.host.lock().unwrap().live.is_empty() && !t.t.images_enabled());
    let mut t = term();
    t.feed(&g("a=T,f=100", "1x1"));
    let host = t.host.clone();
    drop(t);
    assert!(host.lock().unwrap().live.is_empty());
}

#[test]
fn attach_in_the_middle_of_a_long_command_swallows_the_rest() {
    let mut t = term();
    t.feed(&format!("hi\x1b_Gf=100,a=T;{}", "A".repeat(100_000)));
    let mut outer = Terminal::new(20, 10);
    outer.feed(&term_core::attach::attach_sequence(&t.t), &mut Vec::new());
    outer.feed(b"AAAA\x1b\\ok", &mut Vec::new());
    assert_eq!(outer.row_text(0), "hiok");
}

// ---- 终审的修正 ----

#[test]
fn rerunning_an_interrupted_upload_starts_over() {
    // 客户端的后续块只带 m：传到一半被 Ctrl-C，再从头来一遍。
    for id in ["i=5,", ""] {
        let mut t = term();
        let first = format!("\x1b_Ga=T,{id}f=24,s=3,v=1,m=1;YWJj\x1b\\");
        t.feed(&first).feed("\x1b_Gm=1;ZGVm\x1b\\");
        t.feed(&first)
            .feed("\x1b_Gm=1;ZGVm\x1b\\")
            .feed("\x1b_Gm=0;Z2hp\x1b\\");
        assert_eq!(t.at().len(), 1, "{id}");
        assert_eq!(
            t.host.lock().unwrap().last.as_ref().unwrap().0,
            b"abcdefghi"
        );
    }
}

#[test]
fn dropped_and_malformed_chunks_end_the_upload() {
    let start = "\x1b_Gf=24,s=2,v=1,i=5,m=1;YWJj\x1b\\";
    // 中间一块被 CAN、或者被别的转义序列打断：拼不成，后面的块不起作用。
    for cut in ["\x1b_Gm=1;ZG\x18", "\x1b_Gm=1;ZG\x1b[m"] {
        let mut t = term();
        t.feed(start).feed(cut);
        assert_eq!(t.ask("\x1b_Gm=0;ZGVm\x1b\\"), "", "{cut:?}");
        assert_eq!(t.count(), 0);
    }
    // 写错了的后续块、太大的命令：有编号的要答一声。
    let mut t = term();
    assert_eq!(
        t.feed(start).ask("\x1b_Gm=x;ZGVm\x1b\\"),
        "i=5;EINVAL:Invalid graphics command"
    );
    let huge = "A".repeat(1 << 20);
    assert_eq!(
        t.ask(&format!("\x1b_Gi=1,f=100;{huge}\x1b\\")),
        "i=1;EFBIG:Image too large"
    );
    assert_eq!(
        t.feed(start).ask(&format!("\x1b_Gm=1;{huge}\x1b\\")),
        "i=5;EFBIG:Image too large"
    );
    assert_eq!(t.ask(&format!("\x1b_Gq=2,i=1;{huge}\x1b\\")), "");
}

#[test]
fn ids_stay_unique_when_the_screen_switches_during_an_upload() {
    let mut t = term();
    t.feed("\x1b[?47h")
        .feed(&g("i=5,f=100", "1x1"))
        .feed("\x1b[?47l");
    t.feed("\x1b_Gf=24,s=2,v=1,i=5,m=1;YWJj\x1b\\\x1b[?47h\x1b_Gm=0;ZGVm\x1b\\");
    assert_eq!(t.count(), 1);
}

#[test]
fn images_stay_with_their_lines_when_only_the_bottom_is_reserved() {
    // 状态行在底下（区域 1–9）：滚出去的行进历史，图片跟着；窗口变高时和它的行一起回来。
    let mut t = term();
    t.feed(&format!("{}text", g("a=T,f=100,C=1", "10x40")));
    t.feed("\x1b[1;9r\x1b[9;1H\n");
    assert_eq!(t.at(), [(0, -1)]);
    t.feed("\n\n\n");
    assert!(t.at().is_empty() && t.count() == 1);
    t.t.resize(20, 14);
    assert_eq!(
        (t.at(), t.t.row_text(0)),
        (vec![(0, 0)], "text".to_string())
    );
    // 跨在区域底边上的不动。
    let mut t = term();
    t.feed(&format!("\x1b[9;1H{}", g("a=T,f=100,C=1", "10x40")));
    t.feed("\x1b[1;9r\x1b[9;1H\n");
    assert_eq!(t.at(), [(0, 8)]);
}

#[test]
fn uploads_do_not_repaint_the_screen() {
    let mut t = term();
    t.t.take_delta();
    t.feed("\x1b_Gf=24,s=2,v=1,i=5,m=1;YWJj\x1b\\\x1b_Gm=0;ZGVm\x1b\\");
    t.feed("\x1b_Ga=q,i=1,s=1,v=1,f=24;YWJj\x1b\\");
    assert!(t.t.take_delta().is_none());
    t.feed("\x1b_Ga=p,i=5,C=1\x1b\\");
    assert!(t.t.take_delta().is_some());
}

#[test]
fn attach_between_the_escape_and_the_backslash() {
    let mut t = term();
    t.feed(&format!("hi\x1b_Gf=100,a=T;{}\x1b", "A".repeat(100_000)));
    let mut outer = Terminal::new(20, 10);
    outer.feed(&term_core::attach::attach_sequence(&t.t), &mut Vec::new());
    outer.feed(b"\\ok", &mut Vec::new());
    assert_eq!(outer.row_text(0), "hiok");
}

#[test]
fn a_png_upload_interrupted_after_its_first_chunk_can_be_rerun() {
    let mut t = term();
    // PNG 的签名（base64 以它开头）：第二次的第一块不是上一次的后续块。
    let first = "\x1b_Ga=T,i=5,f=100,m=1;iVBORw0KGgoA\x1b\\";
    t.feed(first).feed(first).feed("\x1b_Gm=0;YWJj\x1b\\");
    let sent = t.host.lock().unwrap().last.as_ref().unwrap().0.clone();
    assert_eq!(sent, b"\x89PNG\r\n\x1a\n\0abc");
}

#[test]
fn history_hands_out_the_images_that_left_the_screen() {
    let mut t = term();
    // 三行高的图；滚走 4 行：整个在历史里。再放一张只滚走一半的。
    t.feed(&g("a=T,f=100,C=1,i=1", "10x60"))
        .feed("\x1b[10;1H\n\n\n\n");
    t.feed(&format!("\x1b[1;1H{}", g("a=T,f=100,C=1,i=2", "10x60")));
    t.feed("\x1b[10;1H\n");
    let range = t.t.history_range();
    assert_eq!((range.first, range.end), (0, 5));
    let rows = |a: u64, b: u64| -> Vec<(i32, u32)> {
        let images = t.t.history_images(a..b);
        images.iter().map(|p| (p.row, p.source[3])).collect()
    };
    assert_eq!(rows(0, 5), [(0, 60)]);
    // 相对要的那一段；只要重叠一行也给。
    assert_eq!(rows(2, 5), [(-2, 60)]);
    assert!(rows(3, 5).is_empty());
    // 历史里的图被删了：给出去的行作废。
    t.feed("\x1b_Ga=d,d=i,i=1\x1b\\");
    assert_eq!(t.t.history_range().epoch, range.epoch + 1);
    assert!(t.t.history_images(0..5).is_empty());
}
