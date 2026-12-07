//! 字形图集：架子（shelf）装箱。每个矩形四周留 1 像素间隙，避免采样时串到邻居。

#[derive(Clone, Copy, Debug)]
struct Shelf {
    /// 架子顶边。
    y: u32,
    /// 架子高度（含上方 1 像素间隙）。
    height: u32,
    /// 已用到的最右像素（不含间隙）。
    end_x: u32,
}

pub struct ShelfPacker {
    width: u32,
    height: u32,
    shelves: Vec<Shelf>,
}

impl ShelfPacker {
    pub fn new(width: u32, height: u32) -> ShelfPacker {
        ShelfPacker {
            width,
            height,
            shelves: Vec::new(),
        }
    }

    /// 放一个 w×h 的矩形（四周各留 1 像素间隙）；返回左上角。放不下返回 None。
    ///
    /// 复用已有架子的条件：高度放得下，且不低于架子高度的一半（矮矩形不占高架子，避免浪费）。
    pub fn insert(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 {
            return Some((0, 0));
        }
        let need = h + 1;
        let (width, height) = (self.width, self.height);
        for shelf in &mut self.shelves {
            let x = shelf.end_x + 1;
            if need <= shelf.height && need * 2 > shelf.height && x + w < width {
                shelf.end_x = x + w;
                return Some((x, shelf.y + 1));
            }
        }
        let y = self.shelves.last().map_or(0, |s| s.y + s.height);
        if y + need >= height || 1 + w >= width {
            return None;
        }
        self.shelves.push(Shelf {
            y,
            height: need,
            end_x: 1 + w,
        });
        Some((1, y + 1))
    }

    pub fn clear(&mut self) {
        self.shelves.clear();
    }
}
