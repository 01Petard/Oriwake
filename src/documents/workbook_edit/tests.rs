// [INPUT]: workbook_edit.rs的公开与内部接口。
// [OUTPUT]: 验证编辑表头并校验工作簿完整性。
// [POS]: 仅在测试构建中编译，由 documents/workbook_edit.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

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
    assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":1,"formula":"=1"}]})).is_err());
    assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":1},{"cell":"a1","value":2}]})).is_err());
    assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"1A","value":1}]})).is_err());
    assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"A1"}]})).is_err());
    assert!(parse_edits(&serde_json::json!({"edits":[]})).is_err());
    assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":null}]})).is_err());
    assert!(parse_edits(&serde_json::json!({"edits":[{"cell":"A1","value":1,"number_format":""}]})).is_err());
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
