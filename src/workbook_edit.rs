//! Editing an existing workbook without regenerating it.
//!
//! Creating a new `.xlsx` is a solved problem here; changing one that already
//! has formulas and other sheets is not. Rebuilding the file would silently
//! drop everything this module does not understand, so edits are applied to
//! the package parts directly: only the target sheet and `styles.xml` change,
//! every other part is copied byte for byte.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const TOOL: &str = "beautify_excel";
pub(crate) const EDIT_TOOL: &str = "edit_excel";

const HEADER_FILL: &str = "FF175E68";
const HEADER_TEXT: &str = "FFFFFFFF";

/// One worksheet as it appears in `xl/workbook.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SheetInfo {
    pub name: String,
    pub part: String,
}

/// What one edit actually changed, read back from the saved file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct EditReport {
    pub path: PathBuf,
    pub sheet: String,
    pub styled: Vec<String>,
    pub formulas: usize,
    pub other_sheets: usize,
}

fn unzip(path: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("无法读取工作簿 · {e}"))?;
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("不是有效的 Excel 文件 · {e}"))?;
    let mut parts = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| format!("工作簿结构无法读取 · {e}"))?;
        let name = entry.name().to_owned();
        let mut data = Vec::new();
        entry
            .read_to_end(&mut data)
            .map_err(|e| format!("工作簿条目无法读取 · {e}"))?;
        parts.insert(name, data);
    }
    Ok(parts)
}

fn text<'a>(parts: &'a BTreeMap<String, Vec<u8>>, name: &str) -> Result<&'a str, String> {
    parts
        .get(name)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or_else(|| format!("工作簿缺少 {name}"))
}

/// Reads one XML attribute from the start of an element tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let needle = format!(r#"{name}=""#);
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(tag[start..start + end].to_owned())
}

/// Lists worksheets in workbook order. The relationship target may be
/// relative to `xl/` or absolute from the package root.
pub(crate) fn sheets(parts: &BTreeMap<String, Vec<u8>>) -> Result<Vec<SheetInfo>, String> {
    let book = text(parts, "xl/workbook.xml")?;
    let rels = text(parts, "xl/_rels/workbook.xml.rels")?;
    let mut found = Vec::new();
    let mut rest = book;
    while let Some(start) = rest.find("<sheet ") {
        let after = &rest[start..];
        let Some(end) = after.find('>') else { break };
        let tag = &after[..end];
        let name = attribute(tag, "name");
        let rid = attribute(tag, "r:id").or_else(|| attribute(tag, "id"));
        rest = &after[end..];
        let (Some(name), Some(rid)) = (name, rid) else {
            continue;
        };
        let target = rels.find(&format!(r#"Id="{rid}""#)).and_then(|at| {
            let tail = &rels[at..];
            let close = tail.find('>')?;
            attribute(&tail[..=close], "Target")
        });
        let Some(target) = target else { continue };
        let part = if let Some(stripped) = target.strip_prefix('/') {
            stripped.to_owned()
        } else if target.starts_with("xl/") {
            target
        } else {
            format!("xl/{target}")
        };
        found.push(SheetInfo { name, part });
    }
    Ok(found)
}

#[cfg(test)]
pub(crate) fn list_sheets(path: &Path) -> Result<Vec<SheetInfo>, String> {
    let parts = unzip(path)?;
    sheets(&parts)
}

/// One cell of a worksheet as stored in the XML.
#[derive(Debug, PartialEq, Eq)]
struct Cell {
    reference: String,
    style: Option<usize>,
    formula: Option<String>,
}

/// Cells of one row. The row is located by its `r` attribute rather than by
/// position, because writers are free to omit or reorder rows.
fn row_cells(xml: &str, row: u32) -> Vec<Cell> {
    let marker = format!(r#"r="{row}""#);
    let mut cursor = 0;
    let mut region = None;
    while let Some(offset) = xml[cursor..].find("<row ") {
        let start = cursor + offset;
        let Some(tag_end) = xml[start..].find('>') else {
            break;
        };
        let tag = &xml[start..start + tag_end];
        if tag.contains(&marker) {
            let body_start = start + tag_end + 1;
            let body_end = if tag.ends_with('/') {
                body_start
            } else {
                xml[body_start..]
                    .find("</row>")
                    .map(|at| body_start + at)
                    .unwrap_or(xml.len())
            };
            region = Some((body_start, body_end));
            break;
        }
        cursor = start + tag_end;
    }
    let Some((start, end)) = region else {
        return Vec::new();
    };
    let body = &xml[start..end];
    let mut cells = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = body[cursor..].find("<c ") {
        let cell_start = cursor + offset;
        let Some(tag_end) = body[cell_start..].find('>') else {
            break;
        };
        let tag = &body[cell_start..cell_start + tag_end];
        let after = cell_start + tag_end + 1;
        let closing = if tag.ends_with('/') {
            after
        } else {
            body[after..]
                .find("</c>")
                .map(|at| after + at)
                .unwrap_or(body.len())
        };
        if let Some(reference) = attribute(tag, "r") {
            let inner = &body[after..closing];
            let formula = inner.find("<f").and_then(|f| {
                let close = inner[f..].find('>')?;
                let rest = &inner[f + close + 1..];
                rest.find("</f>").map(|end| rest[..end].to_owned())
            });
            cells.push(Cell {
                reference,
                style: attribute(tag, "s").and_then(|value| value.parse().ok()),
                formula,
            });
        }
        cursor = closing.max(after);
    }
    cells
}

/// Rewrites the `s` attribute of every cell in one row so it points at `xf`.
fn restyle_row(xml: &str, row: u32, xf: usize) -> Result<(String, Vec<String>), String> {
    let marker = format!(r#"r="{row}""#);
    // Bounds of the target row element.
    let mut cursor = 0;
    let mut bounds = None;
    while let Some(offset) = xml[cursor..].find("<row ") {
        let start = cursor + offset;
        let Some(tag_end) = xml[start..].find('>') else {
            break;
        };
        let tag = &xml[start..start + tag_end];
        if tag.contains(&marker) {
            let body_start = start + tag_end + 1;
            let body_end = if tag.ends_with('/') {
                body_start
            } else {
                xml[body_start..]
                    .find("</row>")
                    .map(|at| body_start + at)
                    .unwrap_or(xml.len())
            };
            bounds = Some((body_start, body_end));
            break;
        }
        cursor = start + tag_end;
    }
    let Some((start, end)) = bounds else {
        return Err(format!("目标工作表缺少第 {row} 行"));
    };
    let mut out = String::with_capacity(xml.len() + 64);
    out.push_str(&xml[..start]);
    let mut styled = Vec::new();
    let body = &xml[start..end];
    let mut cursor = 0;
    while let Some(offset) = body[cursor..].find("<c ") {
        let cell_start = cursor + offset;
        out.push_str(&body[cursor..cell_start]);
        let Some(tag_end) = body[cell_start..].find('>') else {
            out.push_str(&body[cell_start..]);
            cursor = body.len();
            break;
        };
        let tag = &body[cell_start..cell_start + tag_end];
        let rewritten = match attribute(tag, "r") {
            Some(reference) => {
                let tag = match attribute(tag, "s") {
                    Some(old) => tag.replacen(&format!(r#"s="{old}""#), &format!(r#"s="{xf}""#), 1),
                    None => {
                        let anchor = format!(r#"r="{reference}""#);
                        tag.replacen(&anchor, &format!(r#"{anchor} s="{xf}""#), 1)
                    }
                };
                styled.push(reference);
                tag
            }
            None => tag.to_owned(),
        };
        out.push_str(&rewritten);
        out.push('>');
        cursor = cell_start + tag_end + 1;
    }
    out.push_str(&body[cursor..]);
    out.push_str(&xml[end..]);
    if styled.is_empty() {
        return Err(format!("第 {row} 行没有可美化的单元格"));
    }
    Ok((out, styled))
}

/// Appends a bold light-on-dark header font, a matching solid fill and one
/// cell format that uses both. Returns the new `styles.xml` and the index of
/// the new format inside `cellXfs`.
fn add_header_format(styles: &str) -> Result<(String, usize), String> {
    let section = |open: &str| -> Result<(usize, usize), String> {
        let start = styles
            .find(open)
            .ok_or_else(|| format!("样式表缺少 {open}"))?;
        let close = if open.contains("cellXfs") {
            "</cellXfs>"
        } else if open.contains("fonts") {
            "</fonts>"
        } else {
            "</fills>"
        };
        let end = styles[start..]
            .find(close)
            .map(|at| start + at)
            .ok_or_else(|| format!("样式表缺少 {close}"))?;
        Ok((start, end))
    };

    let (fonts_start, fonts_end) = section("<fonts ")?;
    let font_count: usize = attribute(&styles[fonts_start..], "count")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    let font = format!(
        r#"<font><b/><sz val="12"/><color rgb="{HEADER_TEXT}"/><name val="Calibri"/><family val="2"/></font>"#
    );

    let (fills_start, fills_end) = section("<fills ")?;
    let fill_count: usize = attribute(&styles[fills_start..], "count")
        .and_then(|value| value.parse().ok())
        .unwrap_or(2);
    let fill = format!(
        r#"<fill><patternFill patternType="solid"><fgColor rgb="{HEADER_FILL}"/><bgColor indexed="64"/></patternFill></fill>"#
    );

    let (xfs_start, xfs_end) = section("<cellXfs ")?;
    let xf_count: usize = attribute(&styles[xfs_start..], "count")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    let xf = format!(
        r#"<xf numFmtId="0" fontId="{font_count}" fillId="{fill_count}" borderId="0" xfId="0" applyFont="1" applyFill="1" applyAlignment="1"><alignment vertical="center"/></xf>"#
    );

    // Rebuild back to front so the earlier offsets stay valid.
    let mut out = styles.to_owned();
    let bump = |xml: &str, start: usize, end: usize, from: usize, to: usize, add: &str| -> String {
        let tag_end = xml[start..]
            .find('>')
            .map(|at| start + at + 1)
            .unwrap_or(end);
        let mut next = String::with_capacity(xml.len() + add.len() + 16);
        next.push_str(&xml[..start]);
        next.push_str(&xml[start..tag_end].replacen(
            &format!(r#"count="{from}""#),
            &format!(r#"count="{to}""#),
            1,
        ));
        next.push_str(&xml[tag_end..end]);
        next.push_str(add);
        next.push_str(&xml[end..]);
        next
    };
    // Rebuild in document order: fonts, then fills, then cell formats. Each
    // earlier section keeps its offsets because only text after it grows.
    out = bump(&out, xfs_start, xfs_end, xf_count, xf_count + 1, &xf);
    out = bump(
        &out,
        fills_start,
        fills_end,
        fill_count,
        fill_count + 1,
        &fill,
    );
    out = bump(
        &out,
        fonts_start,
        fonts_end,
        font_count,
        font_count + 1,
        &font,
    );
    Ok((out, xf_count))
}

fn zip_parts(parts: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, String> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for (name, data) in parts {
        writer
            .start_file(name.clone(), options)
            .map_err(|e| format!("无法写入工作簿 · {e}"))?;
        writer
            .write_all(data)
            .map_err(|e| format!("无法写入工作簿 · {e}"))?;
    }
    let cursor = writer
        .finish()
        .map_err(|e| format!("无法写入工作簿 · {e}"))?;
    Ok(cursor.into_inner())
}

/// Beautifies the header row of one worksheet in an existing workbook and
/// saves it as a new file next to `root`.
///
/// The original workbook is never rewritten. Everything the edit did not
/// touch — other sheets, formulas, cell values — must read back unchanged;
/// `verify_edit` rejects the result otherwise.
pub(crate) fn beautify(
    source: &Path,
    sheet: &str,
    root: &Path,
    cancel: &crate::task::Cancel,
    lease: crate::coordinator::ActionLease,
) -> Result<EditReport, String> {
    cancel.check()?;
    let parts = unzip(source)?;
    let listing = sheets(&parts)?;
    let target = listing
        .iter()
        .find(|item| item.name == sheet)
        .ok_or_else(|| {
            let names: Vec<&str> = listing.iter().map(|item| item.name.as_str()).collect();
            format!(
                "找不到工作表「{sheet}」，当前工作簿有：{}",
                names.join("、")
            )
        })?;
    let styles = text(&parts, "xl/styles.xml")?;
    let (new_styles, xf) = add_header_format(styles)?;
    let sheet_xml = text(&parts, &target.part)?;
    let (new_sheet, styled) = restyle_row(sheet_xml, 1, xf)?;

    let mut edited = parts.clone();
    edited.insert("xl/styles.xml".into(), new_styles.into_bytes());
    edited.insert(target.part.clone(), new_sheet.into_bytes());
    let bytes = zip_parts(&edited)?;

    cancel.check()?;
    cancel.mark_dispatched(lease)?;
    let stem = source
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("工作簿");
    let path = crate::document::create_verified(root, &format!("{stem} 美化"), "xlsx", &bytes)?;

    let saved = unzip(&path)?;
    let (formulas, other_sheets) = verify_edit(&parts, &saved, &target.part, xf, &styled)
        .map_err(|error| format!("{} 已创建，但重开核验失败 · {error}", path.display()))?;
    Ok(EditReport {
        path,
        sheet: target.name.clone(),
        styled,
        formulas,
        other_sheets,
    })
}

/// Reopens the saved package and proves the edit is exactly what was claimed:
/// restyled header cells, untouched formulas, untouched other sheets.
fn verify_edit(
    original: &BTreeMap<String, Vec<u8>>,
    saved: &BTreeMap<String, Vec<u8>>,
    sheet_part: &str,
    xf: usize,
    styled: &[String],
) -> Result<(usize, usize), String> {
    if saved.len() != original.len() {
        return Err(format!(
            "工作簿条目数变化：原 {} 个，现 {} 个",
            original.len(),
            saved.len()
        ));
    }
    let mut other_sheets = 0;
    for (name, data) in original {
        let now = saved
            .get(name)
            .ok_or_else(|| format!("工作簿缺少条目 {name}"))?;
        if name == sheet_part || name == "xl/styles.xml" {
            continue;
        }
        if now != data {
            return Err(format!("无关部分被改动：{name}"));
        }
        if name.starts_with("xl/worksheets/sheet") {
            other_sheets += 1;
        }
    }

    let before = row_cells(text(original, sheet_part)?, 1);
    let after = row_cells(text(saved, sheet_part)?, 1);
    check_style_integrity(text(saved, "xl/styles.xml")?)?;
    if before.len() != after.len() {
        return Err("表头行单元格数量发生变化".into());
    }
    for (old, new) in before.iter().zip(after.iter()) {
        if old.reference != new.reference {
            return Err(format!(
                "表头单元格错位：{} → {}",
                old.reference, new.reference
            ));
        }
        if new.style != Some(xf) {
            return Err(format!("{} 未套用新表头样式", new.reference));
        }
        if old.formula != new.formula {
            return Err(format!("{} 的公式发生变化", new.reference));
        }
    }
    if !styled
        .iter()
        .all(|name| after.iter().any(|cell| &cell.reference == name))
    {
        return Err("回读的表头单元格少于实际美化数量".into());
    }

    // Every formula anywhere in the target sheet must survive verbatim.
    let formula_texts = |xml: &str| -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = xml;
        while let Some(at) = rest.find("<f") {
            let tail = &rest[at..];
            if let Some(close) = tail.find('>')
                && let Some(end) = tail[close..].find("</f>")
            {
                found.push(tail[close + 1..close + end].to_owned());
                rest = &tail[close + end..];
                continue;
            }
            break;
        }
        found
    };
    let before_formulas = formula_texts(text(original, sheet_part)?);
    let after_formulas = formula_texts(text(saved, sheet_part)?);
    if before_formulas != after_formulas {
        return Err("目标工作表的公式发生变化".into());
    }
    Ok((after_formulas.len(), other_sheets))
}

/// Package-level sanity: every `count` attribute must match the number of
/// children it declares, or Excel opens the file in repair mode.
fn check_style_integrity(styles: &str) -> Result<(), String> {
    for (open, close, item) in [
        ("<fonts ", "</fonts>", "<font>"),
        ("<fills ", "</fills>", "<fill>"),
        ("<cellXfs ", "</cellXfs>", "<xf "),
    ] {
        let start = styles
            .find(open)
            .ok_or_else(|| format!("样式表缺少 {open}"))?;
        let end = styles[start..]
            .find(close)
            .map(|at| start + at)
            .ok_or_else(|| format!("样式表缺少 {close}"))?;
        let declared: usize = attribute(&styles[start..], "count")
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| format!("{open} 缺少 count"))?;
        let actual = styles[start..end].matches(item).count();
        if declared != actual {
            return Err(format!(
                "{open} 声明 {declared} 项，实际 {actual} 项，Excel 会判定文件损坏"
            ));
        }
    }
    Ok(())
}

/// End-to-end native check: build a two-sheet workbook with a formula,
/// beautify one sheet's header, reopen the saved file and report what it now
/// contains. Kept in the binary so it runs without a model or a live Excel.
pub(crate) fn check(root: &Path) -> Result<(), String> {
    let source = root.join("季度报表.xlsx");
    if source.exists() {
        std::fs::remove_file(&source).map_err(|e| format!("无法清理旧夹具 · {e}"))?;
    }
    let mut book = rust_xlsxwriter::Workbook::new();
    let summary = book.add_worksheet();
    summary.set_name("汇总").map_err(|e| e.to_string())?;
    summary
        .write_string(0, 0, "项目")
        .map_err(|e| e.to_string())?;
    summary
        .write_string(0, 1, "金额")
        .map_err(|e| e.to_string())?;
    summary
        .write_number(1, 0, 10.0)
        .map_err(|e| e.to_string())?;
    summary
        .write_formula(1, 1, "=A2*2")
        .map_err(|e| e.to_string())?;
    let detail = book.add_worksheet();
    detail.set_name("明细").map_err(|e| e.to_string())?;
    detail
        .write_string(0, 0, "条目")
        .map_err(|e| e.to_string())?;
    detail
        .write_string(0, 1, "数量")
        .map_err(|e| e.to_string())?;
    detail.write_number(1, 0, 3.0).map_err(|e| e.to_string())?;
    detail
        .write_formula(1, 1, "=SUM(A2:A2)")
        .map_err(|e| e.to_string())?;
    book.save(&source).map_err(|e| e.to_string())?;

    let cancel = crate::task::Cancel::default();
    let lease = cancel.begin_action()?;
    let report = beautify(&source, "明细", root, &cancel, lease)?;
    let sheet = sheets(&unzip(&report.path)?)?
        .into_iter()
        .map(|item| item.name)
        .collect::<Vec<_>>()
        .join("、");
    println!(
        "美化工作表 {} 表头 {} 个单元格，保留公式 {} 条，其他工作表 {} 张未改动，工作簿：{sheet}",
        report.sheet,
        report.styled.len(),
        report.formulas,
        report.other_sheets
    );
    println!("WALI_EDITED_FILE {}", serde_json::json!(report.path));
    Ok(())
}

// ---- editing cells: values, formulas and number formats ---------------------

/// One requested cell change. `input` is `None` when only the number format
/// of an existing cell changes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CellInput {
    Text(String),
    /// JSON number kept as written (integer or decimal text).
    Number(String),
    Bool(bool),
    /// Formula body without the leading `=`.
    Formula(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CellEdit {
    pub cell: String,
    pub input: Option<CellInput>,
    pub number_format: Option<String>,
}

/// What one cell edit actually changed, read back from the saved file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CellReport {
    pub path: PathBuf,
    pub sheet: String,
    pub cells: Vec<String>,
    pub kept_formulas: usize,
    pub added_formulas: usize,
    pub formats: Vec<String>,
    pub other_sheets: usize,
}

struct PlannedEdit {
    edit: CellEdit,
    xf: Option<usize>,
    num_fmt: Option<(usize, String)>,
}

fn attr(tag: &str, name: &str) -> Option<String> {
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

fn attr_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn cell_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn cell_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn set_attr(tag: &str, name: &str, value: &str) -> String {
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
fn parse_ref(raw: &str) -> Result<(u32, u32, String), String> {
    let cleaned = raw.trim().replace('$', "").to_ascii_uppercase();
    let letters = cleaned
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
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
    let row: u32 = digits
        .parse()
        .map_err(|_| format!("单元格引用无效：{raw}"))?;
    if col == 0 || col > 16384 || row == 0 || row > 1_048_576 {
        return Err(format!("单元格引用超出工作表范围：{raw}"));
    }
    Ok((row, col, format!("{}{}", &cleaned[..letters], row)))
}

/// Every cell element in a worksheet, keyed by its reference.
fn all_cells(xml: &str) -> BTreeMap<String, String> {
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

struct RowSpan {
    start: usize,
    end: usize,
    row: u32,
    tag_end: usize,
    self_closing: bool,
}

fn row_spans(xml: &str, from: usize, to: usize) -> Vec<RowSpan> {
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
            xml[tag_end..to]
                .find("</row>")
                .map(|at| tag_end + at + 6)
                .unwrap_or(to)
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

fn formula_of(element: &str) -> Option<String> {
    let start = element.find("<f")?;
    let tail = &element[start..];
    let open = tail.find('>')?;
    if tail[..=open].ends_with("/>") {
        return None;
    }
    let close = tail.find("</f>")?;
    Some(cell_unescape(&tail[open + 1..close]))
}

fn text_of(element: &str) -> Option<String> {
    let start = element.find("<t")?;
    let tail = &element[start..];
    let open = tail.find('>')?;
    let close = tail[open..].find("</t>")?;
    Some(cell_unescape(&tail[open + 1..open + close]))
}

fn value_of(element: &str) -> Option<String> {
    let start = element.find("<v>")?;
    let tail = &element[start + 3..];
    let end = tail.find("</v>")?;
    Some(tail[..end].to_owned())
}

fn cell_style(xml: &str, reference: &str) -> Option<usize> {
    let cells = all_cells(xml);
    let element = cells.get(reference)?;
    let tag_end = element.find('>')?;
    attr(&element[..=tag_end], "s").and_then(|value| value.parse().ok())
}

/// Adds a custom number format (or reuses an identical existing one) and
/// returns the updated stylesheet together with its `numFmtId`.
fn ensure_num_fmt(styles: &str, code: &str) -> Result<(String, usize), String> {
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
            let end = body[at..]
                .find('>')
                .map(|p| at + p + 1)
                .unwrap_or(body.len());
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
        let declared: usize = attr(open, "count")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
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
fn add_xf_with_num_fmt(
    styles: &str,
    base: usize,
    num_fmt_id: usize,
) -> Result<(String, usize), String> {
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
        let end = body[at..]
            .find('>')
            .map(|p| at + p + 1)
            .unwrap_or(body.len());
        xfs.push(&body[at..end]);
        cursor = end.max(at + 1);
    }
    let count = xfs.len();
    if base < count
        && attr(xfs[base], "numFmtId").and_then(|value| value.parse::<usize>().ok())
            == Some(num_fmt_id)
    {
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

/// Parses and validates the `edits` array of the tool request.
pub(crate) fn parse_edits(args: &Value) -> Result<Vec<CellEdit>, String> {
    let items = args["edits"].as_array().ok_or("缺少 edits 数组")?;
    if items.is_empty() || items.len() > 50 {
        return Err("edits 需要 1 至 50 项".into());
    }
    let mut edits: Vec<CellEdit> = Vec::new();
    for item in items {
        let raw = item["cell"]
            .as_str()
            .ok_or("edits 每项需要 cell 单元格引用")?;
        let (_, _, cell) = parse_ref(raw)?;
        if edits.iter().any(|edit| edit.cell == cell) {
            return Err(format!("同一单元格被重复编辑：{cell}"));
        }
        let value = item.get("value").filter(|value| !value.is_null());
        let formula = item.get("formula").and_then(Value::as_str);
        if value.is_some() && formula.is_some() {
            return Err(format!("{cell} 不能同时写入值和公式"));
        }
        let input = if let Some(value) = value {
            Some(match value {
                Value::String(text) => {
                    if text.chars().count() > 32767 {
                        return Err(format!("{cell} 文本超过单元格上限"));
                    }
                    if text.chars().any(|c| c.is_control() && c != '\t') {
                        return Err(format!("{cell} 文本含有不可见控制字符"));
                    }
                    CellInput::Text(text.clone())
                }
                Value::Number(number) => {
                    let repr = if let Some(integer) = number.as_i64() {
                        integer.to_string()
                    } else if let Some(float) = number.as_f64() {
                        if !float.is_finite() {
                            return Err(format!("{cell} 数值无效"));
                        }
                        format!("{float}")
                    } else {
                        return Err(format!("{cell} 数值无法表示"));
                    };
                    CellInput::Number(repr)
                }
                Value::Bool(flag) => CellInput::Bool(*flag),
                _ => return Err(format!("{cell} 的 value 只能是文本、数字或布尔值")),
            })
        } else if let Some(formula) = formula {
            let body = formula
                .trim()
                .strip_prefix('=')
                .unwrap_or(formula.trim())
                .trim();
            if body.is_empty() || body.chars().count() > 256 {
                return Err(format!("{cell} 公式为空或过长"));
            }
            if body.chars().any(|c| c.is_control()) {
                return Err(format!("{cell} 公式含有不可见控制字符"));
            }
            Some(CellInput::Formula(body.to_owned()))
        } else {
            None
        };
        let number_format = match item.get("number_format").filter(|value| !value.is_null()) {
            Some(Value::String(format)) => {
                let format = format.trim();
                if format.is_empty() || format.chars().count() > 64 {
                    return Err(format!("{cell} 的数字格式为空或过长"));
                }
                if format.chars().any(char::is_control) {
                    return Err(format!("{cell} 的数字格式含有不可见控制字符"));
                }
                Some(format.to_owned())
            }
            Some(_) => return Err(format!("{cell} 的 number_format 必须是文本")),
            None => None,
        };
        if input.is_none() && number_format.is_none() {
            return Err(format!("{cell} 需要 value、formula 或 number_format 之一"));
        }
        edits.push(CellEdit {
            cell,
            input,
            number_format,
        });
    }
    Ok(edits)
}

fn build_cell(reference: &str, xf: Option<usize>, edit: &CellEdit) -> Result<String, String> {
    let mut head = format!(r#"<c r="{reference}""#);
    if let Some(xf) = xf {
        head.push_str(&format!(r#" s="{xf}""#));
    }
    match &edit.input {
        None => Ok(format!("{head}/>")),
        Some(CellInput::Text(text)) => Ok(format!(
            r#"{head} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
            cell_escape(text)
        )),
        Some(CellInput::Number(repr)) => Ok(format!("{head}><v>{repr}</v></c>")),
        Some(CellInput::Bool(flag)) => Ok(format!(
            r#"{head} t="b"><v>{}</v></c>"#,
            if *flag { 1 } else { 0 }
        )),
        Some(CellInput::Formula(body)) => Ok(format!("{head}><f>{}</f></c>", cell_escape(body))),
    }
}

/// Writes one cell into the worksheet XML, creating the row or cell when the
/// reference does not exist yet. All other XML is kept byte for byte.
fn apply_edit(xml: &str, edit: &CellEdit, xf: Option<usize>) -> Result<String, String> {
    let (row, col, reference) = parse_ref(&edit.cell)?;
    let sd_start = xml.find("<sheetData").ok_or("工作表缺少 sheetData")?;
    let sd_tag_end = xml[sd_start..]
        .find('>')
        .map(|at| sd_start + at + 1)
        .ok_or("工作表 sheetData 标签损坏")?;
    let sd_tag = &xml[sd_start..sd_tag_end];
    if sd_tag.ends_with("/>") {
        let open = format!("{}></sheetData>", &sd_tag[..sd_tag.len() - 2].trim_end());
        let mut out = String::with_capacity(xml.len() + 32);
        out.push_str(&xml[..sd_start]);
        out.push_str(&open);
        out.push_str(&xml[sd_tag_end..]);
        return apply_edit(&out, edit, xf);
    }
    let sd_close = xml[sd_tag_end..]
        .find("</sheetData>")
        .map(|at| sd_tag_end + at)
        .ok_or("工作表缺少 </sheetData>")?;
    let rows = row_spans(xml, sd_tag_end, sd_close);
    if let Some(span) = rows.iter().find(|span| span.row == row) {
        let open = if span.self_closing {
            format!("{}>", &xml[span.start..span.tag_end - 2].trim_end())
        } else {
            xml[span.start..span.tag_end].to_owned()
        };
        let body = if span.self_closing {
            ""
        } else {
            &xml[span.tag_end..span.end - 6]
        };
        let target = all_cells(body).get(&reference).cloned();
        let new_body = match target {
            Some(old) => {
                let replacement = if edit.input.is_none() {
                    let tag_end = old.find('>').ok_or("单元格标签损坏")?;
                    let mut open = old[..=tag_end].to_owned();
                    if let Some(xf) = xf {
                        open = set_attr(&open, "s", &xf.to_string());
                    }
                    format!("{open}{}", &old[tag_end + 1..])
                } else {
                    build_cell(&reference, xf, edit)?
                };
                body.replacen(&old, &replacement, 1)
            }
            None => {
                let cell = build_cell(&reference, xf, edit)?;
                let mut insert_at = body.len();
                let cells = all_cells(body);
                for (other, element) in &cells {
                    if parse_ref(other).is_ok_and(|(_, other_col, _)| other_col > col)
                        && let Some(at) = body.find(element.as_str())
                    {
                        insert_at = insert_at.min(at);
                    }
                }
                let mut next = String::with_capacity(body.len() + cell.len());
                next.push_str(&body[..insert_at]);
                next.push_str(&cell);
                next.push_str(&body[insert_at..]);
                next
            }
        };
        let mut out = String::with_capacity(xml.len() + 32);
        out.push_str(&xml[..span.start]);
        out.push_str(&open);
        out.push_str(&new_body);
        out.push_str("</row>");
        out.push_str(&xml[span.end..]);
        return Ok(out);
    }
    let cell = build_cell(&reference, xf, edit)?;
    let row_xml = format!(r#"<row r="{row}">{cell}</row>"#);
    let insert_at = rows
        .iter()
        .find(|span| span.row > row)
        .map(|span| span.start)
        .unwrap_or(sd_close);
    let mut out = String::with_capacity(xml.len() + row_xml.len() + 8);
    out.push_str(&xml[..insert_at]);
    out.push_str(&row_xml);
    out.push_str(&xml[insert_at..]);
    Ok(out)
}

/// Reopens the saved workbook and proves every edit landed while every cell
/// that was not edited — and every other package part — stayed unchanged.
fn verify_cells(
    original: &BTreeMap<String, Vec<u8>>,
    saved: &BTreeMap<String, Vec<u8>>,
    sheet_part: &str,
    styles: &str,
    plan: &[PlannedEdit],
) -> Result<(usize, usize, usize), String> {
    if saved.len() != original.len() {
        return Err(format!(
            "工作簿条目数变化：原 {} 个，现 {} 个",
            original.len(),
            saved.len()
        ));
    }
    let mut other_sheets = 0;
    for (name, data) in original {
        let now = saved
            .get(name)
            .ok_or_else(|| format!("工作簿缺少条目 {name}"))?;
        if name == sheet_part || name == "xl/styles.xml" {
            continue;
        }
        if now != data {
            return Err(format!("无关部分被改动：{name}"));
        }
        if name.starts_with("xl/worksheets/sheet") {
            other_sheets += 1;
        }
    }
    let saved_styles = text(saved, "xl/styles.xml")?;
    if saved_styles != styles {
        return Err("样式表与写入内容不一致".into());
    }
    check_style_integrity(saved_styles)?;

    let before = all_cells(text(original, sheet_part)?);
    let after = all_cells(text(saved, sheet_part)?);

    // Cells that were not part of the request must be byte-identical.
    for (reference, element) in &before {
        if plan.iter().any(|item| &item.edit.cell == reference) {
            continue;
        }
        match after.get(reference) {
            Some(now) if now == element => {}
            Some(_) => return Err(format!("未要求的单元格被改动：{reference}")),
            None => return Err(format!("未要求的单元格丢失：{reference}")),
        }
    }
    for reference in after.keys() {
        if !before.contains_key(reference) && !plan.iter().any(|item| &item.edit.cell == reference)
        {
            return Err(format!("多出了未要求的单元格：{reference}"));
        }
    }

    let mut added_formulas = 0usize;
    for item in plan {
        let reference = &item.edit.cell;
        let element = after
            .get(reference)
            .ok_or_else(|| format!("保存后找不到单元格 {reference}"))?;
        let tag_end = element.find('>').ok_or("单元格标签损坏")?;
        let open = &element[..=tag_end];
        let saved_xf = attr(open, "s").and_then(|value| value.parse::<usize>().ok());
        if saved_xf != item.xf {
            return Err(format!(
                "{reference} 的样式未按预期保存：预期 {:?}，读回 {:?}",
                item.xf, saved_xf
            ));
        }
        if let Some((num_fmt_id, code)) = &item.num_fmt {
            let xf = saved_xf.ok_or_else(|| format!("{reference} 未套用数字格式"))?;
            let xf_tag = cell_xf(saved_styles, xf)
                .ok_or_else(|| format!("样式表缺少第 {xf} 个单元格格式"))?;
            let actual: usize = attr(xf_tag, "numFmtId")
                .and_then(|value| value.parse().ok())
                .ok_or_else(|| format!("{reference} 的单元格格式缺少 numFmtId"))?;
            if actual != *num_fmt_id {
                return Err(format!(
                    "{reference} 的数字格式编号不符：预期 {num_fmt_id}，读回 {actual}"
                ));
            }
            if !num_fmt_defined(saved_styles, *num_fmt_id, code) {
                return Err(format!("样式表缺少数字格式「{code}」"));
            }
        }
        match &item.edit.input {
            None => {}
            Some(CellInput::Formula(body)) => {
                let found = formula_of(element).ok_or_else(|| format!("{reference} 未写入公式"))?;
                if &found != body {
                    return Err(format!(
                        "{reference} 公式读回不符：预期 ={body}，读回 ={found}"
                    ));
                }
                added_formulas += 1;
            }
            Some(CellInput::Text(text)) => {
                if attr(open, "t").as_deref() != Some("inlineStr") {
                    return Err(format!("{reference} 未按文本写入"));
                }
                let found = text_of(element).ok_or_else(|| format!("{reference} 文本无法读回"))?;
                if &found != text {
                    return Err(format!(
                        "{reference} 文本读回不符：预期「{text}」，读回「{found}」"
                    ));
                }
            }
            Some(CellInput::Number(repr)) => {
                let found = value_of(element).ok_or_else(|| format!("{reference} 数值无法读回"))?;
                let expected: f64 = repr
                    .parse()
                    .map_err(|_| format!("{reference} 预期数值无效"))?;
                let actual: f64 = found
                    .parse()
                    .map_err(|_| format!("{reference} 读回的不是数值：{found}"))?;
                if (expected - actual).abs() > 1e-9 * expected.abs().max(1.0) {
                    return Err(format!(
                        "{reference} 数值读回不符：预期 {expected}，读回 {actual}"
                    ));
                }
            }
            Some(CellInput::Bool(flag)) => {
                if attr(open, "t").as_deref() != Some("b") {
                    return Err(format!("{reference} 未按布尔值写入"));
                }
                let found =
                    value_of(element).ok_or_else(|| format!("{reference} 布尔值无法读回"))?;
                let expected = if *flag { "1" } else { "0" };
                if found != expected {
                    return Err(format!(
                        "{reference} 布尔值读回不符：预期 {expected}，读回 {found}"
                    ));
                }
            }
        }
    }

    let kept_formulas = before
        .iter()
        .filter(|(reference, element)| {
            formula_of(element).is_some() && !plan.iter().any(|item| &&item.edit.cell == reference)
        })
        .count();
    Ok((kept_formulas, added_formulas, other_sheets))
}

fn cell_xf(styles: &str, index: usize) -> Option<&str> {
    let start = styles.find("<cellXfs")?;
    let open_end = styles[start..].find('>').map(|at| start + at + 1)?;
    let close = styles[open_end..]
        .find("</cellXfs>")
        .map(|at| open_end + at)?;
    let body = &styles[open_end..close];
    let mut count = 0;
    let mut cursor = 0;
    while let Some(offset) = body[cursor..].find("<xf") {
        let at = cursor + offset;
        let end = body[at..]
            .find('>')
            .map(|p| at + p + 1)
            .unwrap_or(body.len());
        if count == index {
            return Some(&body[at..end]);
        }
        count += 1;
        cursor = end.max(at + 1);
    }
    None
}

fn num_fmt_defined(styles: &str, id: usize, code: &str) -> bool {
    let Some(start) = styles.find("<numFmts") else {
        return false;
    };
    let Some(tag_end) = styles[start..].find('>').map(|at| start + at + 1) else {
        return false;
    };
    let Some(close) = styles[tag_end..].find("</numFmts>").map(|at| tag_end + at) else {
        return false;
    };
    let body = &styles[tag_end..close];
    let mut cursor = 0;
    while let Some(offset) = body[cursor..].find("<numFmt") {
        let at = cursor + offset;
        let end = body[at..]
            .find('>')
            .map(|p| at + p + 1)
            .unwrap_or(body.len());
        let tag = &body[at..end];
        if attr(tag, "numFmtId").and_then(|value| value.parse::<usize>().ok()) == Some(id)
            && attr(tag, "formatCode").is_some_and(|value| attr_unescape(&value) == code)
        {
            return true;
        }
        cursor = end.max(at + 1);
    }
    false
}

/// Applies cell edits to one worksheet of an existing workbook and saves a
/// copy beside it, then reopens the copy and verifies what was written.
pub(crate) fn edit_cells(
    source: &Path,
    sheet: &str,
    edits: &[CellEdit],
    root: &Path,
    cancel: &crate::task::Cancel,
    lease: crate::coordinator::ActionLease,
) -> Result<CellReport, String> {
    cancel.check()?;
    let parts = unzip(source)?;
    let listing = sheets(&parts)?;
    let target = listing
        .iter()
        .find(|item| item.name == sheet)
        .ok_or_else(|| {
            let names: Vec<&str> = listing.iter().map(|item| item.name.as_str()).collect();
            format!(
                "找不到工作表「{sheet}」，当前工作簿有：{}",
                names.join("、")
            )
        })?;
    let sheet_xml = text(&parts, &target.part)?.to_owned();
    let mut styles = text(&parts, "xl/styles.xml")?.to_owned();
    let mut plan: Vec<PlannedEdit> = Vec::new();
    let mut formats: Vec<String> = Vec::new();
    let mut style_cache: BTreeMap<(Option<usize>, String), (usize, usize)> = BTreeMap::new();
    for edit in edits {
        let base = cell_style(&sheet_xml, &edit.cell);
        let mut xf = base;
        let mut num_fmt = None;
        if let Some(code) = &edit.number_format {
            let key = (base, code.clone());
            let (new_xf, id) = match style_cache.get(&key) {
                Some(&(xf, id)) => (xf, id),
                None => {
                    let (next, id) = ensure_num_fmt(&styles, code)?;
                    styles = next;
                    let (next, xf_index) = add_xf_with_num_fmt(&styles, base.unwrap_or(0), id)?;
                    styles = next;
                    style_cache.insert(key, (xf_index, id));
                    (xf_index, id)
                }
            };
            xf = Some(new_xf);
            num_fmt = Some((id, code.clone()));
            if !formats.contains(code) {
                formats.push(code.clone());
            }
        }
        plan.push(PlannedEdit {
            edit: edit.clone(),
            xf,
            num_fmt,
        });
    }
    let mut new_sheet = sheet_xml;
    for item in &plan {
        new_sheet = apply_edit(&new_sheet, &item.edit, item.xf)?;
    }
    let mut edited = parts.clone();
    edited.insert("xl/styles.xml".into(), styles.clone().into_bytes());
    edited.insert(target.part.clone(), new_sheet.into_bytes());
    let bytes = zip_parts(&edited)?;

    cancel.check()?;
    cancel.mark_dispatched(lease)?;
    let stem = source
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("工作簿");
    let path = crate::document::create_verified(root, &format!("{stem} 编辑"), "xlsx", &bytes)?;

    let saved = unzip(&path)?;
    let (kept_formulas, added_formulas, other_sheets) =
        verify_cells(&parts, &saved, &target.part, &styles, &plan)
            .map_err(|error| format!("{} 已创建，但重开核验失败 · {error}", path.display()))?;
    Ok(CellReport {
        path,
        sheet: target.name.clone(),
        cells: plan.iter().map(|item| item.edit.cell.clone()).collect(),
        kept_formulas,
        added_formulas,
        formats,
        other_sheets,
    })
}

/// End-to-end native check for cell editing (values, formulas, formats).
pub(crate) fn check_cells(root: &Path) -> Result<(), String> {
    let source = root.join("销售明细.xlsx");
    if source.exists() {
        std::fs::remove_file(&source).map_err(|e| format!("无法清理旧夹具 · {e}"))?;
    }
    let mut book = rust_xlsxwriter::Workbook::new();
    let summary = book.add_worksheet();
    summary.set_name("汇总").map_err(|e| e.to_string())?;
    summary
        .write_string(0, 0, "项目")
        .map_err(|e| e.to_string())?;
    summary
        .write_string(0, 1, "金额")
        .map_err(|e| e.to_string())?;
    summary
        .write_string(1, 0, "苹果")
        .map_err(|e| e.to_string())?;
    summary
        .write_number(1, 1, 10.0)
        .map_err(|e| e.to_string())?;
    summary
        .write_string(2, 0, "香蕉")
        .map_err(|e| e.to_string())?;
    summary
        .write_number(2, 1, 20.0)
        .map_err(|e| e.to_string())?;
    summary
        .write_string(3, 0, "合计")
        .map_err(|e| e.to_string())?;
    summary
        .write_formula(3, 1, "=SUM(B2:B3)")
        .map_err(|e| e.to_string())?;
    let detail = book.add_worksheet();
    detail.set_name("明细").map_err(|e| e.to_string())?;
    detail
        .write_string(0, 0, "条目")
        .map_err(|e| e.to_string())?;
    detail
        .write_string(0, 1, "数量")
        .map_err(|e| e.to_string())?;
    detail.write_number(1, 0, 3.0).map_err(|e| e.to_string())?;
    detail
        .write_formula(1, 1, "=A2*2")
        .map_err(|e| e.to_string())?;
    book.save(&source).map_err(|e| e.to_string())?;

    let args = serde_json::json!({
        "path": source.to_string_lossy(),
        "sheet": "汇总",
        "edits": [
            {"cell": "B2", "value": 12.5, "number_format": "0.00"},
            {"cell": "A5", "value": "备注：含 <特殊字符> & 说明"},
            {"cell": "B5", "formula": "=B2+B3", "number_format": "0.00"},
            {"cell": "B3", "number_format": "0.00%"},
            {"cell": "C5", "value": true}
        ]
    });
    let edits = parse_edits(&args)?;
    let cancel = crate::task::Cancel::default();
    let lease = cancel.begin_action()?;
    let report = edit_cells(&source, "汇总", &edits, root, &cancel, lease)?;
    println!(
        "已编辑工作表 {} 的 {} 个单元格，保留原有公式 {} 条，新增公式 {} 条，数字格式 {} 种，其他工作表 {} 张未改动",
        report.sheet,
        report.cells.len(),
        report.kept_formulas,
        report.added_formulas,
        report.formats.len(),
        report.other_sheets
    );
    println!("WALI_EDITED_FILE {}", serde_json::json!(report.path));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_xlsxwriter::Workbook;

    fn fixture(dir: &Path) -> PathBuf {
        let path = dir.join("季度报表.xlsx");
        let mut book = Workbook::new();
        let summary = book.add_worksheet();
        summary.set_name("汇总").unwrap();
        summary.write_string(0, 0, "项目").unwrap();
        summary.write_string(0, 1, "金额").unwrap();
        summary.write_number(1, 0, 10.0).unwrap();
        summary.write_formula(1, 1, "=A2*2").unwrap();
        let detail = book.add_worksheet();
        detail.set_name("明细").unwrap();
        detail.write_string(0, 0, "条目").unwrap();
        detail.write_string(0, 1, "数量").unwrap();
        detail.write_number(1, 0, 3.0).unwrap();
        detail.write_formula(1, 1, "=SUM(A2:A2)").unwrap();
        book.save(&path).unwrap();
        path
    }

    fn workspace(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wali-edit-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn beautifies_only_the_named_sheet_and_keeps_formulas() {
        let dir = workspace("beautify");
        let source = fixture(&dir);
        let cancel = crate::task::Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let report = beautify(&source, "明细", &dir, &cancel, lease).unwrap();
        assert_eq!(report.sheet, "明细");
        assert_eq!(report.styled, ["A1", "B1"]);
        assert_eq!(report.formulas, 1);
        assert_eq!(report.other_sheets, 1);
        assert!(report.path.is_file());

        // The source workbook is untouched and still lists both sheets.
        assert_eq!(list_sheets(&source).unwrap().len(), 2);
        let saved = list_sheets(&report.path).unwrap();
        assert_eq!(
            saved.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["汇总", "明细"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn style_integrity_rejects_a_count_mismatch() {
        let styles = r#"<styleSheet><fonts count="1"><font><sz val="11"/></font></fonts><fills count="2"><fill><patternFill/></fill><fill><patternFill/></fill></fills><cellXfs count="1"><xf numFmtId="0"/></cellXfs></styleSheet>"#;
        assert!(check_style_integrity(styles).is_ok());
        assert!(check_style_integrity(&styles.replace(r#"count="1""#, r#"count="2""#)).is_err());
    }

    #[test]
    fn refuses_an_unknown_sheet_and_leaves_no_file() {
        let dir = workspace("unknown");
        let source = fixture(&dir);
        let cancel = crate::task::Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let error = beautify(&source, "不存在的表", &dir, &cancel, lease).unwrap_err();
        assert!(error.contains("找不到工作表「不存在的表」"));
        assert!(error.contains("汇总、明细"));
        assert!(!dir.join("季度报表 美化.xlsx").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edits_cells_preserving_formulas_and_other_sheets() {
        let dir = workspace("cells");
        let source = fixture(&dir);
        let args = serde_json::json!({"edits":[
            {"cell":"b1","value":"金额(元)","number_format":"0.00"},
            {"cell":"C2","value":12.5},
            {"cell":"A3","value":"合计"},
            {"cell":"B3","formula":"=SUM(B1:B2)"},
            {"cell":"C3","value":true},
            {"cell":"D3","number_format":"0.00%"}
        ]});
        let edits = parse_edits(&args).unwrap();
        assert_eq!(edits[0].cell, "B1");
        let cancel = crate::task::Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let report = edit_cells(&source, "汇总", &edits, &dir, &cancel, lease).unwrap();
        assert_eq!(report.cells, ["B1", "C2", "A3", "B3", "C3", "D3"]);
        assert_eq!(report.kept_formulas, 1);
        assert_eq!(report.added_formulas, 1);
        assert_eq!(report.formats, ["0.00", "0.00%"]);
        assert_eq!(report.other_sheets, 1);
        let parts = unzip(&report.path).unwrap();
        let sheet = text(&parts, "xl/worksheets/sheet1.xml").unwrap();
        let styles = text(&parts, "xl/styles.xml").unwrap();
        let cells = all_cells(sheet);
        assert!(cells["B1"].contains("inlineStr"));
        assert!(cells["B1"].contains("金额(元)"));
        assert!(cells["B3"].contains("<f>SUM(B1:B2)</f>"));
        assert_eq!(formula_of(&cells["B2"]).as_deref(), Some("A2*2"));
        assert!(cells["C2"].contains("<v>12.5</v>"));
        assert!(cells["C3"].contains(r#"t="b""#) && cells["C3"].contains("<v>1</v>"));
        let b1_style = cell_style(sheet, "B1").unwrap();
        let xf = cell_xf(styles, b1_style).unwrap();
        let id: usize = attr(xf, "numFmtId").unwrap().parse().unwrap();
        assert!(num_fmt_defined(styles, id, "0.00"));
        let d3_style = cell_style(sheet, "D3").unwrap();
        let d3_xf = cell_xf(styles, d3_style).unwrap();
        let d3_id: usize = attr(d3_xf, "numFmtId").unwrap().parse().unwrap();
        assert!(d3_id != id);
        assert!(num_fmt_defined(styles, d3_id, "0.00%"));
        // The other sheet and the source workbook stay as they were.
        assert_eq!(
            text(&parts, "xl/worksheets/sheet2.xml").unwrap(),
            text(&unzip(&source).unwrap(), "xl/worksheets/sheet2.xml").unwrap()
        );
        assert!(source.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cell_edits_escape_markup_and_exist_after_reopen() {
        let dir = workspace("cells-escape");
        let source = fixture(&dir);
        let args = serde_json::json!({"edits":[
            {"cell":"A4","value":"含 <标签> & 符号"}
        ]});
        let edits = parse_edits(&args).unwrap();
        let cancel = crate::task::Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let report = edit_cells(&source, "汇总", &edits, &dir, &cancel, lease).unwrap();
        let saved = unzip(&report.path).unwrap();
        let sheet = text(&saved, "xl/worksheets/sheet1.xml").unwrap();
        let cells = all_cells(sheet);
        assert_eq!(text_of(&cells["A4"]).as_deref(), Some("含 <标签> & 符号"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_edits_rejects_conflicts_and_bad_refs() {
        assert!(
            parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":1,"formula":"=1"}]}))
                .is_err()
        );
        assert!(
            parse_edits(
                &serde_json::json!({"edits":[{"cell":"A1","value":1},{"cell":"a1","value":2}]})
            )
            .is_err()
        );
        assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"1A","value":1}]})).is_err());
        assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"A1"}]})).is_err());
        assert!(parse_edits(&serde_json::json!({"edits":[]})).is_err());
        assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":null}]})).is_err());
        assert!(
            parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":1,"number_format":""}]}))
                .is_err()
        );
    }

    #[test]
    fn cell_edit_refuses_an_unknown_sheet_and_leaves_no_file() {
        let dir = workspace("cells-unknown");
        let source = fixture(&dir);
        let edits = parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":1}]})).unwrap();
        let cancel = crate::task::Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let error = edit_cells(&source, "不存在", &edits, &dir, &cancel, lease).unwrap_err();
        assert!(error.contains("找不到工作表「不存在」"));
        assert!(!dir.join("季度报表 编辑.xlsx").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
