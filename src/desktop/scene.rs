// [INPUT]: OCR区域和相对位置描述。
// [OUTPUT]: 匹配屏幕目标与重试区域。
// [POS]: 由 desktop/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Local layout inference in Vision coordinates (origin at the bottom left).
use objc2_foundation::NSRect;
#[derive(Debug)]
pub struct Region {
    pub text: String,
    pub rect: NSRect,
}
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}
#[derive(Debug, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Above,
    Below,
}
pub fn relation(s: &str) -> Option<(&str, Direction, &str)> {
    for (op, dir) in [
        ("右侧的", Direction::Right),
        ("右边的", Direction::Right),
        ("左侧的", Direction::Left),
        ("左边的", Direction::Left),
        ("上方的", Direction::Above),
        ("下方的", Direction::Below),
    ] {
        if let Some((a, b)) = s.split_once(op) {
            return Some((a.trim(), dir, b.trim()));
        }
    }
    None
}
pub fn target(query: &str) -> &str {
    if let Some((_, _, name)) = relation(query) {
        return name;
    }
    ["最上面的", "最下面的", "最左边的", "最右边的"]
        .iter()
        .find_map(|s| query.strip_prefix(s))
        .unwrap_or(query)
        .trim()
}
fn matching<'a>(zones: &'a [Region], q: &str) -> Vec<&'a Region> {
    let key = norm(q);
    if key.is_empty() {
        return Vec::new();
    }
    let mut exact = Vec::new();
    let mut partial = Vec::new();
    for r in zones {
        let label = norm(&r.text);
        if label == key {
            exact.push(r)
        } else if label.contains(&key) {
            partial.push(r)
        }
    }
    if exact.is_empty() { partial } else { exact }
}
// Only select a crop for a second exact OCR pass, never infer a hit from edit distance.
pub fn retry_region(zones: &[Region], query: &str) -> Option<NSRect> {
    let key = norm(query);
    let n = key.chars().count();
    if n < 4 || target(query) != query {
        return None;
    }
    let mut found = None;
    for r in zones {
        let s = norm(&r.text);
        if s.contains(&key) {
            return None;
        }
        if s.chars().count() == n && key.chars().zip(s.chars()).filter(|(a, b)| a != b).count() == 1 {
            if found.is_some() {
                return None;
            }
            found = Some(r.rect)
        }
    }
    found
}
fn center(r: NSRect) -> (f64, f64) {
    (r.origin.x + r.size.width / 2., r.origin.y + r.size.height / 2.)
}
pub fn resolve(zones: &[Region], query: &str) -> Option<NSRect> {
    if let Some((anchor, dir, name)) = relation(query) {
        let hits = matching(zones, anchor);
        let [base] = hits.as_slice() else { return None };
        let a = base.rect;
        let (x, y) = center(a);
        let mut choices = Vec::new();
        for r in matching(zones, name) {
            if std::ptr::eq(*base, r) {
                continue;
            }
            let b = r.rect;
            let (u, v) = center(b);
            let (distance, off, span) = match dir {
                Direction::Left => (x - u, (y - v).abs(), a.size.height.max(b.size.height)),
                Direction::Right => (u - x, (y - v).abs(), a.size.height.max(b.size.height)),
                Direction::Above => (v - y, (x - u).abs(), a.size.width.max(b.size.width)),
                Direction::Below => (y - v, (x - u).abs(), a.size.width.max(b.size.width)),
            };
            if distance > 0. && off <= span * 0.6 {
                choices.push((distance + off, b))
            }
        }
        choices.sort_by(|a, b| a.0.total_cmp(&b.0));
        let &(best, bounds) = choices.first()?;
        if choices.get(1).is_some_and(|(next, _)| *next - best < 0.012) {
            return None;
        }
        return Some(bounds);
    }
    for (suffix, axis, reverse) in [
        ("最上面的", 1, true),
        ("最下面的", 1, false),
        ("最左边的", 0, false),
        ("最右边的", 0, true),
    ] {
        if let Some(name) = query.strip_prefix(suffix) {
            let mut ranked: Vec<_> = matching(zones, name)
                .iter()
                .map(|r| {
                    let (x, y) = center(r.rect);
                    let v = if axis == 0 { x } else { y };
                    (if reverse { -v } else { v }, r.rect)
                })
                .collect();
            ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
            let &(v, b) = ranked.first()?;
            if ranked.get(1).is_some_and(|(u, _)| *u - v < 0.012) {
                return None;
            }
            return Some(b);
        }
    }
    let matches = matching(zones, query);
    match matches.as_slice() {
        [r] => Some(r.rect),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSPoint, NSSize};
    fn r(s: &str, x: f64, y: f64) -> Region {
        Region {
            text: s.into(),
            rect: NSRect::new(NSPoint::new(x, y), NSSize::new(0.08, 0.04)),
        }
    }
    #[test]
    fn row() {
        let rows = [r("订单 B", 0.1, 0.6), r("打开", 0.7, 0.2), r("打开", 0.7, 0.61)];
        assert_eq!(resolve(&rows, "订单B右侧的打开"), Some(rows[2].rect));
        assert!(resolve(&rows, "打开").is_none());
        assert_eq!(resolve(&rows, "最下面的打开"), Some(rows[1].rect));
    }
    #[test]
    fn ambiguous() {
        let rows = [r("订单", 0.1, 0.6), r("订单", 0.1, 0.2), r("打开", 0.7, 0.2)];
        assert!(resolve(&rows, "订单右侧的打开").is_none());
        assert!(resolve(&rows, "最右边的订单").is_none());
    }
    #[test]
    fn wrong_side() {
        let rows = [r("行", 0.5, 0.2), r("保存", 0.1, 0.2), r("保存", 0.7, 0.6)];
        assert!(resolve(&rows, "行右侧的保存").is_none());
        assert_eq!(resolve(&rows, "行左侧的保存"), Some(rows[1].rect));
    }
    #[test]
    fn exact_preferred() {
        let rows = [r("保 存", 0.5, 0.2), r("另存并保存", 0.1, 0.2)];
        assert_eq!(resolve(&rows, "保存"), Some(rows[0].rect));
        assert!(resolve(&rows, " ").is_none())
    }

    #[test]
    fn retry_never_accepts_a_near_match() {
        let rows = [r("保存文福", 0.5, 0.2), r("保存文档", 0.1, 0.6)];
        assert!(resolve(&rows, "保存文稿").is_none());
        assert!(retry_region(&rows, "保存文稿").is_none());
        assert_eq!(retry_region(&rows[..1], "保存文稿"), Some(rows[0].rect));
        assert!(retry_region(&rows, "保存文档").is_none());
    }
}
