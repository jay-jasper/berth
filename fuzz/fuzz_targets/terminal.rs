//! 整个终端：任意的输出、改尺寸、取应答交替进行，不 panic，并且每一步之后屏幕都是自洽的
//!（和 crates/term-core/tests/robustness.rs 同一组不变量）。
#![no_main]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use libfuzzer_sys::fuzz_target;
use term_core::graphics::{ImageError, ImageHost, ImageSource, LoadRequest, LoadedImage};
use term_core::{CellWidth, RenderCell, RenderGrid, TermEngine, Terminal};

/// 句柄 → 占用字节。
type Live = Arc<Mutex<BTreeMap<u64, usize>>>;

/// 假的图片宿主：尺寸与占用由数据的头几个字节决定（包括不合理的值）。
struct Host(Live, u64);

impl ImageHost for Host {
    fn load(&mut self, r: &LoadRequest<'_>) -> Result<LoadedImage, ImageError> {
        let data = match r.source {
            ImageSource::Direct(d) => d,
            ImageSource::File { path, .. } => path,
        };
        let &[w, h, size, ..] = data else {
            return Err(ImageError::BadData);
        };
        self.1 += 1;
        let bytes = usize::from(size) * 64;
        self.0.lock().unwrap().insert(self.1, bytes);
        Ok(LoadedImage {
            handle: self.1,
            width: u32::from(w) * 60,
            height: u32::from(h) * 60,
            bytes,
        })
    }

    fn free(&mut self, handle: u64) {
        assert!(self.0.lock().unwrap().remove(&handle).is_some());
    }

    fn files_allowed(&self) -> bool {
        true
    }
}

/// 几种图片命令；`{i}` `{v}` 换成输入里的数。模糊器自己拼出合法的命令太慢。
const GRAPHICS: &[&str] = &[
    "\x1b_Ga=T,f=100,i={i},p={v};AQEB\x1b\\",
    "\x1b_Ga=T,f=100,q=2,c={v};AwUB\x1b\\",
    "\x1b_Gf=24,s=1,v=1,I={i},m=1;AQEB\x1b\\",
    "\x1b_Gm=0;AQEB\x1b\\",
    "\x1b_Ga=p,i={i},r={v}\x1b\\",
    "\x1b_Ga=p,i={i},C=1,z=-{v}\x1b\\",
    "\x1b_Ga=p,I={i},x={v},Y={v}\x1b\\",
    "\x1b_Ga=d,d=I,i={i}\x1b\\",
    "\x1b_Ga=d,d=c\x1b\\",
    "\x1b_Ga=d,d=Y,y={v}\x1b\\",
    "\x1b_Ga=d\x1b\\",
    "\x1b_Ga=q,i={i},e=T,c={v}\x1b\\",
];

fn check_images(t: &Terminal, live: &Live) {
    let live = live.lock().unwrap();
    let (bytes, count) = t.image_usage();
    assert_eq!(count, live.len());
    assert_eq!(bytes, live.values().map(|b| b + 1024).sum::<usize>());
    let (cols, rows) = t.size();
    for p in t.images() {
        assert!(live.contains_key(&p.handle));
        assert!(p.col < cols.max(64) * 40 && p.row < i32::from(rows));
        assert!(p.width > 0.0 && p.height > 0.0 && p.width <= 1025.0 && p.height <= 1025.0);
        assert!(p.source[2] > 0 && p.source[3] > 0);
    }
}

fn row(g: &RenderGrid, y: u16) -> &[RenderCell] {
    let cols = g.cols as usize;
    &g.cells[y as usize * cols..(y as usize + 1) * cols]
}

fn check(t: &mut Terminal, prev: &mut RenderGrid) {
    let g = t.snapshot();
    assert_eq!((g.cols, g.rows), t.size());
    let history = t.scrollback();
    assert!(history.bytes <= history.limit, "{history:?}");
    assert_eq!(g.cells.len(), g.cols as usize * g.rows as usize);
    let (cx, cy) = t.cursor();
    assert!(
        cx < g.cols && cy < g.rows,
        "cursor ({cx},{cy}) in {}x{}",
        g.cols,
        g.rows
    );
    for y in 0..g.rows {
        let cells = row(&g, y);
        for (x, cell) in cells.iter().enumerate() {
            let ok = match cell.width() {
                CellWidth::Narrow => true,
                CellWidth::WideHead => {
                    cells.get(x + 1).map(RenderCell::width) == Some(CellWidth::WideTail)
                }
                CellWidth::WideTail => x > 0 && cells[x - 1].width() == CellWidth::WideHead,
            };
            assert!(ok, "orphan wide half at ({x},{y})");
            assert!(
                cell.link() == 0 || t.link(cell.link()).is_some(),
                "dangling link at ({x},{y})"
            );
        }
    }
    let dirty = t.take_delta().map(|d| d.dirty_rows).unwrap_or_default();
    assert!(dirty.iter().all(|&y| y < g.rows));
    if (g.cols, g.rows) == (prev.cols, prev.rows) {
        for y in 0..g.rows {
            assert!(
                row(&g, y) == row(prev, y) || dirty.contains(&y),
                "row {y} changed, not dirty"
            );
        }
        assert!(
            g.cursor == prev.cursor || !dirty.is_empty(),
            "cursor moved, no delta"
        );
    } else {
        assert_eq!(dirty.len(), g.rows as usize, "resize marks every row");
    }
    *prev = g;
}

fuzz_target!(|data: &[u8]| {
    let mut t = Terminal::with_scrollback(20, 6, 4096);
    let live = Live::default();
    t.set_cell_pixels(10, 20);
    t.set_image_host(Some(Box::new(Host(live.clone(), 0))), 64 * 1024);
    let mut events = Vec::new();
    let mut row_buf = Vec::new();
    let _ = t.take_delta();
    let mut prev = t.snapshot();
    let mut rest = data;
    // 输入是一串操作：0xFF c r = 改尺寸（包括 0 和很大的值），0xFE k i v = 一条图片命令，否则这个字节是接下来一块输出的长度。
    while let Some((&op, tail)) = rest.split_first() {
        rest = tail;
        if op == 0xFF {
            let Some((size, tail)) = rest.split_first_chunk::<2>() else {
                break;
            };
            rest = tail;
            // 大多数是小屏幕；最高的几个值放大，覆盖超过上限的尺寸。每一步都要整屏检查，
            // 所以宽和高不同时取大值（1024×512 的屏幕一步要 2 毫秒，模糊器会陷在里面）。
            let scale = |b: u8| match b {
                0..=0xF7 => u16::from(b % 62),
                _ => u16::from(b) * 40,
            };
            let (mut cols, mut rows) = (scale(size[0]), scale(size[1]));
            if cols > 64 {
                rows %= 9;
            } else if rows > 64 {
                cols %= 9;
            }
            t.resize(cols, rows);
        } else if op == 0xFE {
            let Some((&[k, i, v], tail)) = rest.split_first_chunk::<3>() else {
                break;
            };
            rest = tail;
            let command = GRAPHICS[usize::from(k) % GRAPHICS.len()]
                .replace("{i}", &(i % 8).to_string())
                .replace("{v}", &v.to_string());
            events.clear();
            t.feed(command.as_bytes(), &mut events);
        } else {
            let n = (usize::from(op) + 1).min(rest.len());
            let (chunk, tail) = rest.split_at(n);
            rest = tail;
            events.clear();
            t.feed(chunk, &mut events);
        }
        // 应答由程序的输出触发，不能无限长（一次最多喂 255 字节）。
        assert!(t.take_replies().len() <= 16 * 1024);
        check(&mut t, &mut prev);
        check_images(&t, &live);
        if prev.rows > 0 {
            let y = u16::from(op) % prev.rows;
            t.snapshot_row(y, &mut row_buf);
            assert!(row_buf == row(&prev, y));
        }
    }
    drop(t);
    assert!(live.lock().unwrap().is_empty(), "leaked images");
});
