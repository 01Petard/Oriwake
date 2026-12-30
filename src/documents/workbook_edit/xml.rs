// [INPUT]: 工作表及样式XML。
// [OUTPUT]: 定位行列、转义文本和扩展数字格式。
// [POS]: 由 documents/workbook_edit.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(super) fn attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!(r#"{name}=""#);
    let mut cursor = 0;
    while let Some(pos) = tag[cursor..].find(&needle) {
        let at = cursor + pos;
        let boundary = at == 0 || matches!(tag.as_bytes()[at - 1], b' ' | b'\t' | b'\n');
        if boundary {
            let start = at + needle.len();
            let end = tag[start..].find('"')?;
            return Some(tag[start..start + end].to_owned());
        }
        cursor = at + 1;
    }
    None
}

fn attr_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(super) fn attr_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub(super) fn cell_escape(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn cell_unescape(value: &str) -> String {
    value.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

pub(super) fn set_attr(tag: &str, name: &str, value: &str) -> String {
    let needle = format!(r#"{name}=""#);
    let mut cursor = 0;
    while let Some(pos) = tag[cursor..].find(&needle) {
        let at = cursor + pos;
        let boundary = at == 0 || matches!(tag.as_bytes()[at - 1], b' ' | b'\t' | b'\n');
        if boundary {
            let start = at + needle.len();
            if let Some(end) = tag[start..].find('"') {
                let mut out = String::with_capacity(tag.len() + value.len());
                out.push_str(&tag[..start]);
                out.push_str(value);
                out.push('"');
                out.push_str(&tag[start + end + 1..]);
                return out;
            }
        }
        cursor = at + 1;
    }
    let close = if tag.ends_with("/>") {
        tag.len() - 2
    } else {
        tag.len() - 1
    };
    let head = tag[..close].trim_end();
    format!("{head} {name}=\"{value}\"{}", &tag[close..])
}

/// Normalizes `b3` / `$B$3` to `B3` and returns its 1-based row and column.
pub(super) fn parse_ref(raw: &str) -> Result<(u32, u32, String), String> {
    let cleaned = raw.trim().replace('$', "").to_ascii_uppercase();
    let letters = cleaned.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    let digits = &cleaned[letters..];
    if letters == 0
        || letters > 3
        || digits.is_empty()
        || digits.len() > 7
        || !digits.chars().all(|c| c.is_ascii_digit())
    {
        return Err(format!("单元格引用无效：{raw}"));
    }
    let mut col = 0u32;
    for ch in cleaned[..letters].bytes() {
        col = col * 26 + (ch - b'A' + 1) as u32;
    }
    let row: u32 = digits.parse().map_err(|_| format!("单元格引用无效：{raw}"))?;
    if col == 0 || col > 16384 || row == 0 || row > 1_048_576 {
        return Err(format!("单元格引用超出工作表范围：{raw}"));
    }
    Ok((row, col, format!("{}{}", &cleaned[..letters], row)))
}

/// Every cell element in a worksheet, keyed by its reference.
pub(super) fn all_cells(xml: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut cursor = 0;
    while let Some(offset) = xml[cursor..].find("<c") {
        let start = cursor + offset;
        let next = xml[start + 2..].chars().next();
        if !matches!(next, Some(' ') | Some('>') | Some('/')) {
            cursor = start + 2;
            continue;
        }
        let Some(tag_offset) = xml[start..].find('>') else {
            break;
        };
        let tag_end = start + tag_offset + 1;
        let tag = &xml[start..tag_end];
        let end = if tag.ends_with("/>") {
            tag_end
        } else {
            xml[tag_end..]
                .find("</c>")
                .map(|at| tag_end + at + 4)
                .unwrap_or(xml.len())
        };
        if let Some(reference) = attr(tag, "r") {
            map.insert(reference, xml[start..end].to_owned());
        }
        cursor = end.max(tag_end);
    }
    map
}

pub(super) struct RowSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) row: u32,
    pub(super) tag_end: usize,
    pub(super) self_closing: bool,
}

pub(super) fn row_spans(xml: &str, from: usize, to: usize) -> Vec<RowSpan> {
    let mut spans = Vec::new();
    let mut cursor = from;
    while cursor < to {
        let Some(offset) = xml[cursor..to].find("<row") else {
            break;
        };
        let start = cursor + offset;
        let next = xml[start + 4..].chars().next();
        if !matches!(next, Some(' ') | Some('>') | Some('/')) {
            cursor = start + 4;
            continue;
        }
        let Some(tag_offset) = xml[start..to].find('>') else {
            break;
        };
        let tag_end = start + tag_offset + 1;
        let tag = &xml[start..tag_end];
        let self_closing = tag.ends_with("/>");
        let end = if self_closing {
            tag_end
        } else {
            xml[tag_end..to].find("</row>").map(|at| tag_end + at + 6).unwrap_or(to)
        };
        if let Some(row) = attr(tag, "r").and_then(|value| value.parse::<u32>().ok()) {
            spans.push(RowSpan {
                start,
                end,
                row,
                tag_end,
                self_closing,
            });
        }
        cursor = end.max(tag_end);
    }
    spans
}

pub(super) fn formula_of(element: &str) -> Option<String> {
    let start = element.find("<f")?;
    let tail = &element[start..];
    let open = tail.find('>')?;
    if tail[..=open].ends_with("/>") {
        return None;
    }
    let close = tail.find("</f>")?;
    Some(cell_unescape(&tail[open + 1..close]))
}

pub(super) fn text_of(element: &str) -> Option<String> {
    let start = element.find("<t")?;
    let tail = &element[start..];
    let open = tail.find('>')?;
    let close = tail[open..].find("</t>")?;
    Some(cell_unescape(&tail[open + 1..open + close]))
}

pub(super) fn value_of(element: &str) -> Option<String> {
    let start = element.find("<v>")?;
    let tail = &element[start + 3..];
    let end = tail.find("</v>")?;
    Some(tail[..end].to_owned())
}

pub(super) fn cell_style(xml: &str, reference: &str) -> Option<usize> {
    let cells = all_cells(xml);
    let element = cells.get(reference)?;
    let tag_end = element.find('>')?;
    attr(&element[..=tag_end], "s").and_then(|value| value.parse().ok())
}

/// Adds a custom number format (or reuses an identical existing one) and
/// returns the updated stylesheet together with its `numFmtId`.
pub(super) fn ensure_num_fmt(styles: &str, code: &str) -> Result<(String, usize), String> {
    if let Some(start) = styles.find("<numFmts") {
        let tag_end = styles[start..]
            .find('>')
            .map(|at| start + at + 1)
            .ok_or("样式表 numFmts 标签损坏")?;
        let open = &styles[start..tag_end];
        if open.ends_with("/>") {
            let replacement = format!(
                r#"<numFmts count="1"><numFmt numFmtId="164" formatCode="{}"/></numFmts>"#,
                attr_escape(code)
            );
            let mut out = String::with_capacity(styles.len() + replacement.len());
            out.push_str(&styles[..start]);
            out.push_str(&replacement);
            out.push_str(&styles[tag_end..]);
            return Ok((out, 164));
        }
        let close = styles[tag_end..]
            .find("</numFmts>")
            .map(|at| tag_end + at)
            .ok_or("样式表缺少 </numFmts>")?;
        let body = &styles[tag_end..close];
        let mut cursor = 0;
        let mut max_id = 163usize;
        while let Some(offset) = body[cursor..].find("<numFmt") {
            let at = cursor + offset;
            let end = body[at..].find('>').map(|p| at + p + 1).unwrap_or(body.len());
            let tag = &body[at..end];
            if let Some(id) = attr(tag, "numFmtId").and_then(|value| value.parse::<usize>().ok()) {
                max_id = max_id.max(id);
                if attr(tag, "formatCode").is_some_and(|value| attr_unescape(&value) == code) {
                    return Ok((styles.to_owned(), id));
                }
            }
            cursor = end.max(at + 1);
        }
        let id = max_id + 1;
        let declared: usize = attr(open, "count").and_then(|value| value.parse().ok()).unwrap_or(0);
        let new_open = set_attr(open, "count", &(declared + 1).to_string());
        let mut out = String::with_capacity(styles.len() + 80);
        out.push_str(&styles[..start]);
        out.push_str(&new_open);
        out.push_str(&styles[tag_end..close]);
        out.push_str(&format!(
            r#"<numFmt numFmtId="{id}" formatCode="{}"/>"#,
            attr_escape(code)
        ));
        out.push_str(&styles[close..]);
        return Ok((out, id));
    }
    let start = styles.find("<styleSheet").ok_or("样式表缺少 styleSheet")?;
    let tag_end = styles[start..]
        .find('>')
        .map(|at| start + at + 1)
        .ok_or("样式表 styleSheet 标签损坏")?;
    let mut out = String::with_capacity(styles.len() + 96);
    out.push_str(&styles[..tag_end]);
    out.push_str(&format!(
        r#"<numFmts count="1"><numFmt numFmtId="164" formatCode="{}"/></numFmts>"#,
        attr_escape(code)
    ));
    out.push_str(&styles[tag_end..]);
    Ok((out, 164))
}

/// Appends a cell format cloned from `base` that applies `num_fmt_id`.
/// When `base` already applies that format it is reused unchanged.
pub(super) fn add_xf_with_num_fmt(styles: &str, base: usize, num_fmt_id: usize) -> Result<(String, usize), String> {
    let start = styles.find("<cellXfs").ok_or("样式表缺少 cellXfs")?;
    let tag_end = styles[start..]
        .find('>')
        .map(|at| start + at + 1)
        .ok_or("样式表 cellXfs 标签损坏")?;
    let close = styles[tag_end..]
        .find("</cellXfs>")
        .map(|at| tag_end + at)
        .ok_or("样式表缺少 </cellXfs>")?;
    let body = &styles[tag_end..close];
    let mut xfs: Vec<&str> = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = body[cursor..].find("<xf") {
        let at = cursor + offset;
        let end = body[at..].find('>').map(|p| at + p + 1).unwrap_or(body.len());
        xfs.push(&body[at..end]);
        cursor = end.max(at + 1);
    }
    let count = xfs.len();
    if base < count && attr(xfs[base], "numFmtId").and_then(|value| value.parse::<usize>().ok()) == Some(num_fmt_id) {
        return Ok((styles.to_owned(), base));
    }
    let template = xfs
        .get(base)
        .copied()
        .or_else(|| xfs.first().copied())
        .unwrap_or(r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#);
    let mut xf = set_attr(template, "numFmtId", &num_fmt_id.to_string());
    xf = set_attr(&xf, "applyNumberFormat", "1");
    let new_open = set_attr(&styles[start..tag_end], "count", &(count + 1).to_string());
    let mut out = String::with_capacity(styles.len() + xf.len());
    out.push_str(&styles[..start]);
    out.push_str(&new_open);
    out.push_str(body);
    out.push_str(&xf);
    out.push_str(&styles[close..]);
    Ok((out, count))
}
