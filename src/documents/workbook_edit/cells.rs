// [INPUT]: CellEdit和原始工作簿。
// [OUTPUT]: 写入单元格并复核公式及格式。
// [POS]: 由 documents/workbook_edit.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

/// 校验工具请求中的单元格编辑列表。
pub(crate) fn parse_edits(args: &Value) -> Result<Vec<CellEdit>, String> {
    let items = args["edits"].as_array().ok_or("缺少 edits 数组")?;
    if items.is_empty() || items.len() > 50 {
        return Err("edits 需要 1 至 50 项".into());
    }
    let mut edits: Vec<CellEdit> = Vec::new();
    for item in items {
        let raw = item["cell"].as_str().ok_or("edits 每项需要 cell 单元格引用")?;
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
            let body = formula.trim().strip_prefix('=').unwrap_or(formula.trim()).trim();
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
        Some(CellInput::Bool(flag)) => Ok(format!(r#"{head} t="b"><v>{}</v></c>"#, if *flag { 1 } else { 0 })),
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
        let now = saved.get(name).ok_or_else(|| format!("工作簿缺少条目 {name}"))?;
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
        if !before.contains_key(reference) && !plan.iter().any(|item| &item.edit.cell == reference) {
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
            let xf_tag = cell_xf(saved_styles, xf).ok_or_else(|| format!("样式表缺少第 {xf} 个单元格格式"))?;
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
                    return Err(format!("{reference} 公式读回不符：预期 ={body}，读回 ={found}"));
                }
                added_formulas += 1;
            }
            Some(CellInput::Text(text)) => {
                if attr(open, "t").as_deref() != Some("inlineStr") {
                    return Err(format!("{reference} 未按文本写入"));
                }
                let found = text_of(element).ok_or_else(|| format!("{reference} 文本无法读回"))?;
                if &found != text {
                    return Err(format!("{reference} 文本读回不符：预期「{text}」，读回「{found}」"));
                }
            }
            Some(CellInput::Number(repr)) => {
                let found = value_of(element).ok_or_else(|| format!("{reference} 数值无法读回"))?;
                let expected: f64 = repr.parse().map_err(|_| format!("{reference} 预期数值无效"))?;
                let actual: f64 = found
                    .parse()
                    .map_err(|_| format!("{reference} 读回的不是数值：{found}"))?;
                if (expected - actual).abs() > 1e-9 * expected.abs().max(1.0) {
                    return Err(format!("{reference} 数值读回不符：预期 {expected}，读回 {actual}"));
                }
            }
            Some(CellInput::Bool(flag)) => {
                if attr(open, "t").as_deref() != Some("b") {
                    return Err(format!("{reference} 未按布尔值写入"));
                }
                let found = value_of(element).ok_or_else(|| format!("{reference} 布尔值无法读回"))?;
                let expected = if *flag { "1" } else { "0" };
                if found != expected {
                    return Err(format!("{reference} 布尔值读回不符：预期 {expected}，读回 {found}"));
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

pub(super) fn cell_xf(styles: &str, index: usize) -> Option<&str> {
    let start = styles.find("<cellXfs")?;
    let open_end = styles[start..].find('>').map(|at| start + at + 1)?;
    let close = styles[open_end..].find("</cellXfs>").map(|at| open_end + at)?;
    let body = &styles[open_end..close];
    let mut count = 0;
    let mut cursor = 0;
    while let Some(offset) = body[cursor..].find("<xf") {
        let at = cursor + offset;
        let end = body[at..].find('>').map(|p| at + p + 1).unwrap_or(body.len());
        if count == index {
            return Some(&body[at..end]);
        }
        count += 1;
        cursor = end.max(at + 1);
    }
    None
}

pub(super) fn num_fmt_defined(styles: &str, id: usize, code: &str) -> bool {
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
        let end = body[at..].find('>').map(|p| at + p + 1).unwrap_or(body.len());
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
    lease: crate::desktop::coordinator::ActionLease,
) -> Result<CellReport, String> {
    cancel.check()?;
    let parts = unzip(source)?;
    let listing = sheets(&parts)?;
    let target = listing.iter().find(|item| item.name == sheet).ok_or_else(|| {
        let names: Vec<&str> = listing.iter().map(|item| item.name.as_str()).collect();
        format!("找不到工作表「{sheet}」，当前工作簿有：{}", names.join("、"))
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
    let stem = source.file_stem().and_then(|name| name.to_str()).unwrap_or("工作簿");
    let path = crate::documents::document::create_verified(root, &format!("{stem} 编辑"), "xlsx", &bytes)?;

    let saved = unzip(&path)?;
    let (kept_formulas, added_formulas, other_sheets) = verify_cells(&parts, &saved, &target.part, &styles, &plan)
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
    summary.write_string(0, 0, "项目").map_err(|e| e.to_string())?;
    summary.write_string(0, 1, "金额").map_err(|e| e.to_string())?;
    summary.write_string(1, 0, "苹果").map_err(|e| e.to_string())?;
    summary.write_number(1, 1, 10.0).map_err(|e| e.to_string())?;
    summary.write_string(2, 0, "香蕉").map_err(|e| e.to_string())?;
    summary.write_number(2, 1, 20.0).map_err(|e| e.to_string())?;
    summary.write_string(3, 0, "合计").map_err(|e| e.to_string())?;
    summary.write_formula(3, 1, "=SUM(B2:B3)").map_err(|e| e.to_string())?;
    let detail = book.add_worksheet();
    detail.set_name("明细").map_err(|e| e.to_string())?;
    detail.write_string(0, 0, "条目").map_err(|e| e.to_string())?;
    detail.write_string(0, 1, "数量").map_err(|e| e.to_string())?;
    detail.write_number(1, 0, 3.0).map_err(|e| e.to_string())?;
    detail.write_formula(1, 1, "=A2*2").map_err(|e| e.to_string())?;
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
