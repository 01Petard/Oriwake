use rust_xlsxwriter::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const TOOL: &str = "create_excel_chart";
pub const TABLE_TOOL: &str = "create_excel_table";

pub fn table_requested(goal: &str) -> bool {
    let goal = goal.to_ascii_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| goal.contains(word));
    !requested(&goal)
        && any(&["excel", ".xlsx"])
        && any(&[
            "写入",
            "写到",
            "写进",
            "保存",
            "导出",
            "整理成",
            "生成",
            "新建",
            "做成",
            "发到",
            "放到",
            "放进",
            "存到",
            "存进",
            "记到",
            "录入",
        ])
        && !any(&[
            "这张",
            "这个excel",
            "这个 excel",
            "这个文件",
            "这份",
            "这本",
            "已有",
            "现有",
            "当前",
            "原有",
            "选区",
            "选中",
            "覆盖",
            "修改",
            "追加",
            "插入",
            "刚才",
            "工作表里",
            "不要",
            "不用",
            "不需要",
            "禁止",
            "别",
            "如何",
            "怎么",
            "能否",
            "能不能",
            "？",
            "?",
        ])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TableSpec {
    title: String,
    headers: Vec<String>,
    rows: Vec<Vec<TableCell>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TableCell {
    Text(String),
    Number(f64),
    Boolean(bool),
    Empty,
}

fn render_table(args: &Value, cancel: &crate::task::Cancel) -> Result<(String, Vec<u8>), String> {
    cancel.check()?;
    let table: TableSpec =
        serde_json::from_value(args.clone()).map_err(|e| format!("表格参数无效 · {e}"))?;
    let title = crate::document::Draft {
        title: table.title.trim_end_matches(".xlsx").into(),
        content: String::new(),
        ext: String::new(),
    }
    .validate()?
    .title;
    let cols = table.headers.len();
    if !(1..=32).contains(&cols)
        || !(1..=500).contains(&table.rows.len())
        || table
            .headers
            .iter()
            .any(|h| h.trim().is_empty() || h.chars().count() > 80)
        || table.rows.iter().any(|row| row.len() != cols)
    {
        return Err("请提供 1 至 32 列、1 至 500 行的数据，每行与表头等长".into());
    }

    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    let heading = Format::new()
        .set_bold()
        .set_font_color(0xFFFFFF)
        .set_background_color(0x175E68)
        .set_align(FormatAlign::VerticalCenter);
    let plain = Format::new()
        .set_font_color(0x243B53)
        .set_text_wrap()
        .set_align(FormatAlign::Top);
    let striped = plain.clone().set_background_color(0xEDF6F7);
    let display_width = |text: &str| {
        text.lines()
            .map(|line| {
                line.chars()
                    .map(|c| if c.is_ascii() { 1 } else { 2 })
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0)
    };
    let widths: Vec<usize> = table
        .headers
        .iter()
        .enumerate()
        .map(|(col, header)| {
            table
                .rows
                .iter()
                .filter_map(|row| match &row[col] {
                    TableCell::Text(text) => Some(display_width(text)),
                    _ => None,
                })
                .fold(display_width(header), usize::max)
                .saturating_add(4)
                .clamp(20, 52)
        })
        .collect();

    let render = (|| -> Result<(), XlsxError> {
        sheet
            .set_name("资料")?
            .set_screen_gridlines(false)
            .set_freeze_panes(1, 0)?;
        sheet.set_row_height(0, 27)?;
        sheet.autofilter(0, 0, table.rows.len() as u32, cols as u16 - 1)?;
        for (col, header) in table.headers.iter().enumerate() {
            sheet.set_column_width(col as u16, widths[col] as f64)?;
            sheet.write_string_with_format(0, col as u16, header, &heading)?;
        }
        for (row, values) in table.rows.iter().enumerate() {
            let format = if row % 2 == 0 { &striped } else { &plain };
            let mut lines = 1;
            for (col, value) in values.iter().enumerate() {
                let row_number = row as u32 + 1;
                match value {
                    TableCell::Text(text) => {
                        let wrapped_lines = text
                            .split('\n')
                            .map(|line| display_width(line).div_ceil(widths[col] - 4).max(1))
                            .sum::<usize>();
                        lines = lines.max(wrapped_lines.min(8));
                        sheet.write_string_with_format(row_number, col as u16, text, format)?;
                    }
                    TableCell::Number(value) => {
                        sheet.write_number_with_format(row_number, col as u16, *value, format)?;
                    }
                    TableCell::Boolean(value) => {
                        sheet.write_boolean_with_format(row_number, col as u16, *value, format)?;
                    }
                    TableCell::Empty => {
                        sheet.write_blank(row_number, col as u16, format)?;
                    }
                }
            }
            sheet.set_row_height(row as u32 + 1, (lines * 15 + 6) as f64)?;
        }
        Ok(())
    })();
    render.map_err(|e| format!("无法写入表格 · {e}"))?;
    let bytes = book
        .save_to_buffer()
        .map_err(|e| format!("无法生成工作簿 · {e}"))?;
    Ok((title, bytes))
}

pub fn create_table_for_action(
    args: &Value,
    root: &Path,
    cancel: &crate::task::Cancel,
    lease: crate::coordinator::ActionLease,
) -> Result<PathBuf, String> {
    let (title, bytes) = render_table(args, cancel)?;
    cancel.check()?;
    cancel.mark_dispatched(lease)?;
    crate::document::create_verified(root, &title, "xlsx", &bytes)
}

pub fn requested(goal: &str) -> bool {
    let s = goal.to_ascii_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| s.contains(w));
    s.contains("excel")
        && any(&[
            "图表",
            "柱状图",
            "柱形图",
            "条形图",
            "折线图",
            "饼图",
            "曲线图",
        ])
        && any(&[
            "做", "建", "生成", "制作", "画", "绘制", "出个", "汇总", "整理", "汇成", "转成",
            "变成", "整合", "输出",
        ])
        && !any(&[
            "不要",
            "不用",
            "别做",
            "别建",
            "别生成",
            "别打开",
            "请勿",
            "禁止",
            "不想",
            "无需",
            "能否",
            "是否",
            "为什么",
            "上一个",
            "原有",
            "已打开",
            "这张表",
            "这本",
            "选区",
            "如何",
            "怎么",
            "吗",
            "？",
            "?",
            "教我",
            "解释",
            "取消",
            "已有",
            "现有",
            "当前",
            "这个文件",
            "这份",
            "修改",
            "覆盖",
            "追加",
            "插入",
            ".xls",
            ".csv",
            "选中",
            "刚才",
            "原来",
            "教程",
            "代码",
            "不需要",
        ])
}

// Only use the offline dataset for an unrestricted example. A topic, dates,
// supplied numbers or any other constraints must reach the planner intact.
pub fn example(goal: &str) -> Option<Value> {
    let mut s: String = goal
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !"，。！,!、".contains(*c))
        .collect();
    let sample = [
        "任意数据",
        "随便的数据",
        "任意的数据",
        "示例数据",
        "模拟数据",
        "随机数据",
        "随便数据",
        "数据随意",
        "数据随便",
        "数据任意",
        "数据自拟",
        "数据不限",
    ]
    .into_iter()
    .find(|w| s.contains(w))?;
    s = s.replace(sample, "");
    let kind = if s.contains("折线图") {
        "line"
    } else if s.contains("条形图") {
        "bar"
    } else if s.contains("饼图") {
        "pie"
    } else {
        "column"
    };
    for word in [
        "microsoft",
        "excel",
        "请",
        "帮我",
        "给我",
        "打开",
        "新建",
        "创建",
        "做",
        "生成",
        "制作",
        "画",
        "绘制",
        "用",
        "一个",
        "个",
        "漂亮",
        "好看",
        "精美",
        "的",
        "图表",
        "柱形图",
        "柱状图",
        "折线图",
        "条形图",
        "饼图",
        "吧",
        "一下",
        "来",
        "随便",
    ] {
        s = s.replace(word, "");
    }
    if !s.is_empty() {
        return None;
    }
    let mut series = vec![json!({"name":"线上（件）","values":[320,410,365,520,640,715]})];
    if kind != "pie" {
        series.push(json!({"name":"门店（件）","values":[245,290,330,310,415,470]}));
    }
    Some(
        json!({"title":if kind=="pie"{"上半年线上销量占比"}else{"上半年各渠道销量"},"kind":kind,"category":"月份","labels":["1月","2月","3月","4月","5月","6月"],"series":series,"sample":true}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    title: String,
    kind: String,
    category: String,
    labels: Vec<String>,
    series: Vec<Series>,
    sample: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Series {
    name: String,
    values: Vec<f64>,
}

fn render_bytes(args: &Value, cancel: &crate::task::Cancel) -> Result<(String, Vec<u8>), String> {
    cancel.check()?;
    let spec: Spec =
        serde_json::from_value(args.clone()).map_err(|e| format!("图表参数无效 · {e}"))?;
    let title = crate::document::Draft {
        title: spec.title.trim_end_matches(".xlsx").into(),
        content: String::new(),
        ext: String::new(),
    }
    .validate()?
    .title;
    let kind = match spec.kind.as_str() {
        "column" => ChartType::Column,
        "bar" => ChartType::Bar,
        "line" => ChartType::Line,
        "pie" => ChartType::Pie,
        _ => return Err("仅支持柱形、条形、折线、饼图".into()),
    };
    let bad =
        |s: &str| s.trim().is_empty() || s.chars().count() > 48 || s.chars().any(char::is_control);
    if !(1..=200).contains(&spec.labels.len())
        || !(1..=6).contains(&spec.series.len())
        || bad(&spec.category)
        || spec.labels.iter().any(|s| bad(s))
        || spec.series.iter().any(|s| {
            bad(&s.name)
                || s.values.len() != spec.labels.len()
                || s.values.iter().any(|n| !n.is_finite() || n.abs() > 1e100)
        })
    {
        return Err("请提供 1 至 200 个分类、1 至 6 组等长数值和简短标签".into());
    }
    if spec.kind == "pie"
        && (spec.series.len() != 1
            || spec.series[0].values.iter().any(|n| *n < 0.)
            || !spec.series[0].values.iter().any(|n| *n > 0.))
    {
        return Err("饼图只接受一组非负且不全为零的数据".into());
    }
    let bytes = spec
        .render(&title, kind)
        .map_err(|e| format!("无法生成工作簿 · {e}"))?;
    Ok((title, bytes))
}

#[cfg(test)]
pub fn create(args: &Value, root: &Path, cancel: &crate::task::Cancel) -> Result<PathBuf, String> {
    let (title, bytes) = render_bytes(args, cancel)?;
    cancel.check()?;
    crate::document::create_verified(root, &title, "xlsx", &bytes)
}

pub fn create_for_action(
    args: &Value,
    root: &Path,
    cancel: &crate::task::Cancel,
    lease: crate::coordinator::ActionLease,
) -> Result<PathBuf, String> {
    let (title, bytes) = render_bytes(args, cancel)?;
    cancel.check()?;
    cancel.mark_dispatched(lease)?;
    crate::document::create_verified(root, &title, "xlsx", &bytes)
}

impl Spec {
    fn render(&self, title: &str, kind: ChartType) -> Result<Vec<u8>, XlsxError> {
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        let name = "Data";
        sheet.set_name(name)?.set_screen_gridlines(false);
        let base = Format::new()
            .set_font_name("Helvetica Neue")
            .set_font_size(10)
            .set_align(FormatAlign::VerticalCenter);
        let head = base
            .clone()
            .set_bold()
            .set_background_color(0xE6ECF2)
            .set_font_color(0x243B53)
            .set_align(FormatAlign::Center);
        let input = base
            .clone()
            .set_font_color(0x195EB5)
            .set_align(FormatAlign::Center);
        sheet
            .set_column_width(0, 3)?
            .set_column_width(1, 17)?
            .set_row_height(1, 28)?;
        sheet.merge_range(
            1,
            1,
            1,
            12,
            title,
            &base
                .clone()
                .set_font_size(14)
                .set_font_color(0x153352)
                .set_bold(),
        )?;
        sheet.merge_range(
            2,
            1,
            2,
            12,
            if self.sample {
                "示例数据 · 修改表中数值即可更新图表"
            } else {
                "修改表中数值即可更新图表"
            },
            &base.clone().set_font_color(0x51677B),
        )?;
        sheet.write_string_with_format(4, 1, &self.category, &head)?;
        for (i, label) in self.labels.iter().enumerate() {
            let row = i as u32 + 5;
            sheet.set_row_height(row, 22)?.write_string_with_format(
                row,
                1,
                label,
                &base
                    .clone()
                    .set_align(FormatAlign::Center)
                    .set_background_color(0xF1F6FA),
            )?;
        }
        let mut chart = Chart::new(kind);
        chart.set_width(550).set_height(320);
        chart.legend().set_position(ChartLegendPosition::Bottom);
        let end = self.labels.len() as u32 + 4;
        for (i, series) in self.series.iter().enumerate() {
            let col = i as u16 + 2;
            sheet.set_column_width(col, 17)?.write_string_with_format(
                4,
                col,
                &series.name,
                &head,
            )?;
            for (r, n) in series.values.iter().enumerate() {
                sheet.write_number_with_format(r as u32 + 5, col, *n, &input)?;
            }
            let line = chart.add_series();
            line.set_name((name, 4, col))
                .set_categories((name, 5, 1, end, 1))
                .set_values((name, 5, col, end, col));
            let color = [0x2365CD, 0x12A394, 0xEF9438, 0x865AC7, 0xDF6574, 0x475D75][i];
            match self.kind.as_str() {
                "line" => {
                    line.set_format(ChartLine::new().set_color(color).set_width(3));
                }
                "pie" => {
                    line.set_data_label(ChartDataLabel::new().show_percentage());
                }
                _ => {
                    line.set_format(ChartSolidFill::new().set_color(color));
                }
            }
        }
        sheet
            .set_row_height(4, 24)?
            .insert_chart(4, self.series.len() as u16 + 3, &chart)?;
        book.save_to_buffer()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinator::ActionOutcome;
    use crate::task::Cancel;
    use std::{
        fs,
        io::Read,
        sync::atomic::{AtomicU64, Ordering},
    };
    const GOAL: &str = "打开 excel 做个漂亮的图表，任意数据";
    static TEST_DIR_SEQUENCE: AtomicU64 = AtomicU64::new(1);

    fn test_dir(label: &str) -> PathBuf {
        let sequence = TEST_DIR_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "wali-workbook-{label}-{}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn new_table_routes_only_new_artifacts_and_writes_verified_cells() {
        assert!(table_requested(
            "打开浏览器，搜索小技术up主小傅哥，写入到 excel 里。"
        ));
        assert!(!table_requested("把结果写入已有的 Excel 工作簿"));
        assert!(!table_requested("不要生成 Excel 文件"));
        // 口语里的「发到 / 放到 Excel」同样是新工作簿交付；曾因动词表缺项
        // 被拒后模型反问用户要路径，白白浪费一轮。
        assert!(table_requested("把天气信息发到本地的 Excel 里。"));
        assert!(table_requested("把这些数据放到 Excel"));
        let args = json!({"title":"资料", "headers":["项目", "数量", "状态", "备注"],
            "rows":[["=1+1", 3, true, null]]});
        let root = test_dir("table");
        let cancel = Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let file = create_table_for_action(&args, &root, &cancel, lease).unwrap();
        assert!(cancel.current_dispatched());
        let mut zip = zip::ZipArchive::new(fs::File::open(file).unwrap()).unwrap();
        let mut worksheet = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut worksheet)
            .unwrap();
        assert!(!worksheet.contains("<f>"));
        assert!(worksheet.contains("<autoFilter ref=\"A1:D2\""));
        assert!(worksheet.contains("state=\"frozen\""));
        assert!(worksheet.contains("<v>3</v>"));
        let mut strings = String::new();
        zip.by_name("xl/sharedStrings.xml")
            .unwrap()
            .read_to_string(&mut strings)
            .unwrap();
        assert!(strings.contains("=1+1"));
        assert!(strings.contains("项目"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scoped_new_chart() {
        assert!(requested(GOAL));
        for s in [
            "打开Excel",
            "如何用Excel制作图表",
            "不要用 Excel 做图表",
            "在当前Excel做个图表",
            "打开Excel修改已有图表",
            "在报表.xlsx里用Excel做图表",
        ] {
            assert!(!requested(s), "{s}");
        }
        for s in [
            "Excel 做 smart 电车销量图表，任意数据",
            "Excel 做图表，真实数据",
            "Excel 做图表，1月 123，2月 99",
            "搜索 smart 车系，打开 excel 汇总成图表数据。",
            "搜一下新能源销量，打开 Excel 整理成图表",
        ] {
            assert!(requested(s));
            assert!(example(s).is_none());
        }
    }
    #[test]
    fn chart_parts_reference_worksheet_and_never_overwrite() {
        let root = test_dir("parts");
        let c = Cancel::default();
        for (kind, tag) in [
            ("图表", "barChart"),
            ("条形图", "barChart"),
            ("折线图", "lineChart"),
            ("饼图", "pieChart"),
        ] {
            let mut args = example(&GOAL.replace("图表", kind)).unwrap();
            args["labels"][0] = json!("=1+1");
            let file = create(&args, &root, &c).unwrap();
            let mut zip = zip::ZipArchive::new(fs::File::open(file).unwrap()).unwrap();
            let mut read = |name: &str| {
                let mut s = String::new();
                zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
                s
            };
            let chart = read("xl/charts/chart1.xml");
            assert!(
                chart.contains(tag)
                    && chart.contains("Data!$B$6:$B$11")
                    && chart.contains("Data!$C$6:$C$11")
            );
            assert!(!read("xl/worksheets/sheet1.xml").contains("<f>"));
            assert!(read("xl/sharedStrings.xml").contains("=1+1"));
        }
        assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
        let mut args = example(GOAL).unwrap();
        args["title"] = json!("../bad");
        assert!(create(&args, &root, &c).is_err());
        args["title"] = json!("安全");
        args["series"][0]["values"] = json!([42]);
        assert!(create(&args, &root, &c).is_err());
        c.stop();
        assert!(create(&example(GOAL).unwrap(), &root, &c).is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn create_for_action_requires_a_live_lease_and_creates_verified_file() {
        let root = test_dir("action");
        let args = example(GOAL).unwrap();

        let cancel = Cancel::default();
        cancel.begin_tool_plan().unwrap();
        let lease = cancel.begin_action().unwrap();
        let path = create_for_action(&args, &root, &cancel, lease).unwrap();
        cancel
            .finish_action(lease, ActionOutcome::Succeeded)
            .unwrap();
        assert!(path.is_file());
        assert!(fs::metadata(&path).unwrap().len() > 0);
        assert_eq!(cancel.outcome(), ActionOutcome::Succeeded);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);

        let foreign_cancel = Cancel::default();
        foreign_cancel.begin_tool_plan().unwrap();
        let foreign_lease = foreign_cancel.begin_action().unwrap();
        let target_cancel = Cancel::default();
        let error = create_for_action(&args, &root, &target_cancel, foreign_lease).unwrap_err();
        assert!(error.contains("动作已失效"), "{error}");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        assert_eq!(target_cancel.outcome(), ActionOutcome::Unsubmitted);
        foreign_cancel.release_action(foreign_lease).unwrap();

        fs::remove_dir_all(root).unwrap();
    }
}
