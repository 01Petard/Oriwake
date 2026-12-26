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

use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const TOOL: &str = "beautify_excel";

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
        let tag_end = xml[start..].find('>').map(|at| start + at + 1).unwrap_or(end);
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
    out = bump(&out, fills_start, fills_end, fill_count, fill_count + 1, &fill);
    out = bump(&out, fonts_start, fonts_end, font_count, font_count + 1, &font);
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
            format!("找不到工作表「{sheet}」，当前工作簿有：{}", names.join("、"))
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
            return Err(format!("表头单元格错位：{} → {}", old.reference, new.reference));
        }
        if new.style != Some(xf) {
            return Err(format!("{} 未套用新表头样式", new.reference));
        }
        if old.formula != new.formula {
            return Err(format!("{} 的公式发生变化", new.reference));
        }
    }
    if !styled.iter().all(|name| after.iter().any(|cell| &cell.reference == name)) {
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
    summary.write_string(0, 0, "项目").map_err(|e| e.to_string())?;
    summary.write_string(0, 1, "金额").map_err(|e| e.to_string())?;
    summary.write_number(1, 0, 10.0).map_err(|e| e.to_string())?;
    summary.write_formula(1, 1, "=A2*2").map_err(|e| e.to_string())?;
    let detail = book.add_worksheet();
    detail.set_name("明细").map_err(|e| e.to_string())?;
    detail.write_string(0, 0, "条目").map_err(|e| e.to_string())?;
    detail.write_string(0, 1, "数量").map_err(|e| e.to_string())?;
    detail.write_number(1, 0, 3.0).map_err(|e| e.to_string())?;
    detail.write_formula(1, 1, "=SUM(A2:A2)").map_err(|e| e.to_string())?;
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
}
