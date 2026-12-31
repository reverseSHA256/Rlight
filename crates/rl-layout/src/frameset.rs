//! Sizes of the frames in a `<frameset>` page. They follow the `rows` and `cols` attributes, not CSS.
use rl_dom::{Document, NodeId};

enum Size { Px(i64), /** In thousandths */ Percent(i64), Part(i64) }
/// `rows` or `cols`: "100,*", "25%,2*,*". Without it there is one row or column.
fn sizes(s: Option<&str>) -> Vec<Size> {
    let Some(s) = s.filter(|s| !s.trim().is_empty()) else { return vec![Size::Part(1)] };
    s.trim_end().trim_end_matches(',').split(',').take(1000).map(|p| {
        let p = p.trim(); let n = p.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count(); let v: f64 = p[..n].parse().unwrap_or(0.0);
        match p[n..].trim_start().bytes().next() { Some(b'%') => Size::Percent((v * 1000.0) as i64), Some(b'*') => Size::Part(if n == 0 { 1 } else { (v as i64).min(1 << 20) }), _ => Size::Px(v as i64) }
    }).collect()
}
/// Shares `len` pixels between the rows or columns: pixels first, then percent, then the parts. What is left over or
/// missing changes the percent cells, or the pixel cells when there are none, in proportion.
fn share(l: &[Size], len: i64) -> Vec<i64> {
    let len = len.max(0); let of = |k: u8| l.iter().enumerate().filter(move |(_, s)| k == match s { Size::Px(_) => 0, Size::Percent(_) => 1, Size::Part(_) => 2 }).map(|(i, _)| i).collect::<Vec<_>>();
    let (px, pc, pt) = (of(0), of(1), of(2)); let mut out: Vec<i64> = l.iter().map(|s| match s { Size::Px(v) => (*v).min(1 << 20), Size::Percent(p) => len * (*p).min(1 << 30) / 100_000, Size::Part(_) => 0 }).collect();
    let sum = |out: &[i64], w: &[usize]| w.iter().map(|i| out[*i]).sum::<i64>();
    let scale = |out: &mut [i64], w: &[usize], to: i64| { let s = sum(out, w); if s > 0 { for i in w { out[*i] = out[*i] * to / s } } };
    let mut left = len;
    for w in [&px, &pc] { if sum(&out, w) > left { scale(&mut out, w, left) } left -= sum(&out, w); }
    if !pt.is_empty() {
        let weight = |i: usize| match l[i] { Size::Part(v) => v.max(1), _ => 0 }; let all: i64 = pt.iter().map(|i| weight(*i)).sum(); let have = left;
        for i in &pt { out[*i] = have * weight(*i) / all; left -= out[*i]; }
        out[pt[pt.len() - 1]] += left; return out;
    }
    let w = if sum(&out, &pc) > 0 { &pc } else { &px }; let s = sum(&out, w); scale(&mut out, w, s + left);
    // rounding, and frames that are all 0 wide
    left = len - out.iter().sum::<i64>(); let n = out.len() as i64; for x in &mut out { *x += left / n } if let Some(x) = out.last_mut() { *x += left % n }
    out
}
fn number(d: &Document, n: NodeId, a: &str) -> Option<i64> { let v = d.attr(n, a)?.trim(); v[..v.bytes().take_while(u8::is_ascii_digit).count()].parse().ok() }
/// Calls `set` with the rectangle of the root element, every frameset and every frame.
pub fn place(d: &Document, root: NodeId, win: [f32; 2], mut set: impl FnMut(NodeId, [f32; 4])) {
    set(root, [0.0, 0.0, win[0], win[1]]);
    let Some(top) = d.children(root).find(|c| d.tag(*c) == "frameset") else { return };
    let mut todo = vec![(top, [0, 0, win[0] as i64, win[1] as i64], 6)];
    while let Some((n, r, around)) = todo.pop() {
        set(n, r.map(|v| v as f32)); if d.tag(n) != "frameset" { continue; }
        let border = if d.attr(n, "frameborder").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "no")) { 0 } else { number(d, n, "border").map_or(around, |b| b.min(1000)) };
        let axis = |a: &str, at: i64, len: i64| { let l = sizes(d.attr(n, a)); let mut p = at; share(&l, len - border * (l.len() as i64 - 1)).into_iter().map(|s| { let r = (p, s); p += s + border; r }).collect::<Vec<_>>() };
        let (rows, cols) = (axis("rows", r[1], r[3]), axis("cols", r[0], r[2]));
        for (i, c) in d.children(n).filter(|c| matches!(d.tag(*c), "frameset" | "frame")).enumerate() {
            todo.push((c, match rows.get(i / cols.len()) { Some(y) => { let x = cols[i % cols.len()]; [x.0, y.0, x.1, y.1] } None => [0; 4] }, border));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn shares_like_chrome() {
        for (s, gap, want) in [("25%,*,2*", 12, vec![317, 317, 634]), ("200,300", 0, vec![512, 768]), ("1000,1000", 6, vec![637, 637]), ("80%,60%,*", 12, vec![724, 543, 1]), ("0,-5,50%,foo,*", 24, vec![0, 0, 628, 0, 628]), ("", 0, vec![1280]), ("50%,50%,", 0, vec![640, 640]), ("100,*", 6, vec![100, 1174])] {
            assert_eq!(share(&sizes(Some(s)), 1280 - gap), want, "{s}");
        }
        assert_eq!(share(&sizes(Some("*,3*")), 710), [177, 533]); assert_eq!(share(&sizes(Some("0,0")), 9), [4, 5]); assert_eq!(share(&sizes(Some("5,*")), -3), [0, 0]);
        // weights that add up to 0 or less in 64 bits
        assert_eq!(share(&sizes(Some("9223372036854775807*,9223372036854775807*,2*")), 100), [49, 49, 2]);
    }
    #[test] fn deep_framesets() {
        let mut d = Document::new(); let root = d.create_element("html"); d.append(rl_dom::DOC, root); let mut p = root;
        for _ in 0..50_000 { let f = d.create_element("frameset"); d.append(p, f); p = f; }
        let mut n = 0; place(&d, root, [800.0, 600.0], |_, r| { n += 1; assert_eq!(r, [0.0, 0.0, 800.0, 600.0]) }); assert_eq!(n, 50_001);
    }
}
