#!/usr/bin/env python3
"""crates/berth-shell/icons/*.svg（Lucide，ISC）→ crates/berth-shell/src/nsh/icon_paths.rs：每个图标一组 SVG 路径数据。
nsh 的画布直接描这些路径（不开 nsh 的 svg 功能、不加依赖）。改了图标后重跑：python3 scripts/gen-icons.py"""
import re, pathlib
root = pathlib.Path(__file__).resolve().parent.parent
src = root / "crates/berth-shell/icons"
out = root / "crates/berth-shell/src/nsh/icon_paths.rs"
def attrs(tag):
    return dict(re.findall(r'([a-z0-9-]+)="([^"]*)"', tag))
def f(v): return float(v or 0)
def paths(svg):
    res = []
    for tag in re.findall(r'<(path|line|circle|rect|polyline|polygon)\b([^>]*)/?>', svg, re.S):
        kind, a = tag[0], attrs(tag[1])
        if kind == "path":
            res.append(a["d"])
        elif kind == "line":
            res.append(f"M{a['x1']} {a['y1']}L{a['x2']} {a['y2']}")
        elif kind == "circle":
            cx, cy, r = f(a["cx"]), f(a["cy"]), f(a["r"])
            res.append(f"M{cx-r} {cy}A{r} {r} 0 1 0 {cx+r} {cy}A{r} {r} 0 1 0 {cx-r} {cy}Z")
        elif kind == "rect":
            x, y, w, h = f(a.get("x")), f(a.get("y")), f(a["width"]), f(a["height"])
            rx = min(f(a.get("rx", a.get("ry"))), w / 2, h / 2)
            if rx:
                res.append(f"M{x+rx} {y}H{x+w-rx}A{rx} {rx} 0 0 1 {x+w} {y+rx}V{y+h-rx}A{rx} {rx} 0 0 1 {x+w-rx} {y+h}"
                           f"H{x+rx}A{rx} {rx} 0 0 1 {x} {y+h-rx}V{y+rx}A{rx} {rx} 0 0 1 {x+rx} {y}Z")
            else:
                res.append(f"M{x} {y}H{x+w}V{y+h}H{x}Z")
        else:
            pts = a["points"].replace(",", " ").split()
            d = "M" + " L".join(f"{pts[i]} {pts[i+1]}" for i in range(0, len(pts), 2))
            res.append(d + ("Z" if kind == "polygon" else ""))
    return res
lines = ["//! 生成的：scripts/gen-icons.py（Lucide 图标，ISC，见 crates/berth-shell/icons/LICENSE）。不要手改。", "",
         "/// (文件名, 路径数据)：24×24 的视框，描边 2、圆头圆角。", "pub const ICONS: &[(&str, &[&str])] = &["]
for p in sorted(src.glob("*.svg")):
    ds = paths(p.read_text())
    assert ds, p
    lines.append(f'    ("{p.stem}", &[' + ", ".join('"' + d.replace('"', '') + '"' for d in ds) + "]),")
lines.append("];")
out.write_text("\n".join(lines) + "\n")
print(out, len(list(src.glob("*.svg"))))
