// [INPUT]: 演示模板和幻灯片内容。
// [OUTPUT]: 生成并检查可编辑PPTX。
// [POS]: 由 documents/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{desktop::coordinator::ActionLease, task::Cancel};

pub(crate) const TOOL: &str = "create_powerpoint";
const BASE: &[u8] = include_bytes!("../../resources/presentation-base.pptx");
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub(crate) fn requested(goal: &str) -> bool {
    if crate::services::research::conversion_tool(goal) == Some(TOOL) {
        return true;
    }
    let goal = goal.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| goal.contains(word));
    let formats = ["powerpoint", "ppt", "演示文稿", "幻灯片"];
    let compact = goal.replace(char::is_whitespace, "");
    let convert = ["整理成", "汇总成", "做成", "转成", "输出为", "保存为"]
        .iter()
        .any(|verb| {
            formats
                .iter()
                .any(|format| compact.contains(&format!("{verb}{format}")))
        });
    (convert
        || (has(&formats)
            && has(&["做", "创建", "新建", "生成", "制作", "写一份", "出一份"])
            && !has(&["这份", "这个文件"])))
        && !has(&[
            "现有", "已有", "修改", "覆盖", "追加", "如何", "怎么", "教我", "不要", "不用", "别", "点击", "双击", "？",
            "?",
        ])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Deck {
    title: String,
    slides: Vec<Slide>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Slide {
    title: String,
    #[serde(alias = "bollets")]
    bullets: Vec<String>,
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn slide_xml(slide: &Slide, page: usize, total: usize) -> String {
    let paragraphs = slide.bullets.iter().map(|text| format!(
        r#"<a:p><a:pPr marL="330000" indent="-265000"><a:spcAft><a:spcPts val="1800"/></a:spcAft><a:buChar char="•"/></a:pPr><a:r><a:rPr lang="zh-CN" sz="2300"><a:solidFill><a:srgbClr val="243B53"/></a:solidFill><a:latin typeface="Arial"/><a:ea typeface="Microsoft YaHei"/></a:rPr><a:t>{}</a:t></a:r></a:p>"#,
        xml(text)
    )).collect::<String>();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" showMasterSp="0">
<p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="F1F7F7"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>
<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>
<p:sp><p:nvSpPr><p:cNvPr id="2" name="标题"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="720000" y="460000"/><a:ext cx="10752000" cy="1350000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>
<p:txBody><a:bodyPr wrap="square"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:r><a:rPr lang="zh-CN" b="1" sz="3600"><a:solidFill><a:srgbClr val="175E68"/></a:solidFill><a:latin typeface="Arial"/><a:ea typeface="Microsoft YaHei"/></a:rPr><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp>
<p:sp><p:nvSpPr><p:cNvPr id="3" name="内容"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="720000" y="1870000"/><a:ext cx="10752000" cy="4100000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></p:spPr>
<p:txBody><a:bodyPr wrap="square" lIns="320000" tIns="260000"><a:normAutofit/></a:bodyPr><a:lstStyle/>{paragraphs}</p:txBody></p:sp>
<p:sp><p:nvSpPr><p:cNvPr id="4" name="页码"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="9400000" y="6180000"/><a:ext cx="1920000" cy="480000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>
<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr algn="r"/><a:r><a:rPr sz="1200"/><a:t>{page} / {total}</a:t></a:r></a:p></p:txBody></p:sp>
</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#,
        xml(&slide.title)
    )
}

fn render(deck: &Deck) -> Result<Vec<u8>, String> {
    let result = (|| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut source = ZipArchive::new(Cursor::new(BASE))?;
        let mut output = ZipWriter::new(Cursor::new(Vec::new()));
        let slides = 1..=deck.slides.len();
        let ids = slides
            .clone()
            .map(|page| format!(r#"<p:sldId id="{}" r:id="rId{}"/>"#, 255 + page, 99 + page))
            .collect::<String>();
        let relations = slides
            .clone()
            .map(|page| {
                format!(
                    r#"<Relationship Id="rId{}" Type="{REL}/slide" Target="slides/slide{page}.xml"/>"#,
                    99 + page
                )
            })
            .collect::<String>();
        let types = slides.clone().map(|page| {
            format!(r#"<Override PartName="/ppt/slides/slide{page}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#)
        }).collect::<String>();
        let opts = SimpleFileOptions::default();
        for index in 0..source.len() {
            let mut file = source.by_index(index)?;
            let name = file.name().to_owned();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            let replacement = match name.as_str() {
                "ppt/_rels/presentation.xml.rels" => Some(("</Relationships>", format!("{relations}</Relationships>"))),
                "[Content_Types].xml" => Some(("</Types>", format!("{types}</Types>"))),
                _ => None,
            };
            if name == "ppt/presentation.xml" {
                let old = "</p:sldMasterIdLst>";
                let text = String::from_utf8(bytes)?;
                if !text.contains(old) || text.contains("<p:sldIdLst") {
                    return Err("空白演示文稿模板结构无效".into());
                }
                bytes = text
                    .replacen(old, &format!("{old}<p:sldIdLst>{ids}</p:sldIdLst>"), 1)
                    .into_bytes();
            } else if let Some((old, new)) = replacement {
                let text = String::from_utf8(bytes)?;
                if !text.contains(old) {
                    return Err("演示文稿模板缺少关系或类型列表".into());
                }
                bytes = text.replacen(old, &new, 1).into_bytes();
            }
            output.start_file(name, opts)?;
            output.write_all(&bytes)?;
        }
        for (index, slide) in deck.slides.iter().enumerate() {
            let page = index + 1;
            output.start_file(format!("ppt/slides/slide{page}.xml"), opts)?;
            output.write_all(slide_xml(slide, page, deck.slides.len()).as_bytes())?;
            output.start_file(format!("ppt/slides/_rels/slide{page}.xml.rels"), opts)?;
            write!(
                output,
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/slideLayout" Target="../slideLayouts/slideLayout7.xml"/></Relationships>"#
            )?;
        }
        let bytes = output.finish()?.into_inner();
        let mut verified = ZipArchive::new(Cursor::new(&bytes))?;
        for (index, slide) in deck.slides.iter().enumerate() {
            let mut contents = String::new();
            verified
                .by_name(&format!("ppt/slides/slide{}.xml", index + 1))?
                .read_to_string(&mut contents)?;
            if !contents.contains(&xml(&slide.title))
                || slide.bullets.iter().any(|bullet| !contents.contains(&xml(bullet)))
            {
                return Err("幻灯片内容读回校验失败".into());
            }
        }
        Ok(bytes)
    })();
    result.map_err(|err| format!("无法生成 PowerPoint 演示文稿 · {err}"))
}

pub(crate) fn create_for_action(
    args: &Value,
    root: &Path,
    cancel: &Cancel,
    lease: ActionLease,
) -> Result<(PathBuf, usize), String> {
    cancel.check()?;
    let deck: Deck = serde_json::from_value(args.clone()).map_err(|err| format!("演示文稿参数无效 · {err}"))?;
    let title = crate::documents::document::Draft {
        title: deck.title.trim_end_matches(".pptx").into(),
        content: String::new(),
        ext: String::new(),
    }
    .validate()?
    .title;
    let valid =
        |text: &str, max| !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control);
    if !(1..=20).contains(&deck.slides.len())
        || deck.slides.iter().any(|slide| {
            !valid(&slide.title, 68)
                || !(1..=6).contains(&slide.bullets.len())
                || slide.bullets.iter().any(|bullet| !valid(bullet, 180))
        })
    {
        return Err("请提供 1 至 20 页，每页含短标题和 1 至 6 条简明要点".into());
    }
    let bytes = render(&deck)?;
    cancel.check()?;
    cancel.mark_dispatched(lease)?;
    let path = crate::documents::document::create_verified(root, &title, "pptx", &bytes)?;
    // Reopen the file that was actually written: page count, titles and body
    // text must survive the round trip to disk before delivery is claimed.
    if let Err(error) = verify_saved(&path, &deck) {
        return Err(format!("{} 已创建，但重开核验失败 · {error}", path.display()));
    }
    Ok((path, deck.slides.len()))
}

/// What a saved deck actually contains, read back from disk.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DeckSummary {
    pub pages: usize,
    pub titles: Vec<String>,
    pub bullets: Vec<Vec<String>>,
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// Pulls every `<a:t>` run, in document order, out of one slide part.
fn slide_texts(xml: &str) -> Vec<String> {
    let mut texts = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<a:t>") {
        let after = &rest[start + 5..];
        let Some(end) = after.find("</a:t>") else {
            break;
        };
        texts.push(unescape(&after[..end]));
        rest = &after[end + 6..];
    }
    texts
}

/// Reopens a saved `.pptx` and reads page count, titles and body text back.
///
/// `render` only proves the bytes in memory look right; handing the file to
/// the user proves nothing unless the file on disk says the same thing.
pub(crate) fn reopen(path: &Path) -> Result<DeckSummary, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("无法读取演示文稿 · {e}"))?;
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("不是有效的演示文稿 · {e}"))?;
    let mut presentation = String::new();
    archive
        .by_name("ppt/presentation.xml")
        .map_err(|_| "演示文稿缺少 presentation.xml".to_string())?
        .read_to_string(&mut presentation)
        .map_err(|e| format!("演示文稿结构无法读取 · {e}"))?;
    let pages = presentation.matches("<p:sldId ").count();
    if pages == 0 {
        return Err("演示文稿里没有幻灯片".into());
    }
    let mut titles = Vec::with_capacity(pages);
    let mut bullets = Vec::with_capacity(pages);
    for page in 1..=pages {
        let mut slide = String::new();
        archive
            .by_name(&format!("ppt/slides/slide{page}.xml"))
            .map_err(|_| format!("第 {page} 页幻灯片缺失"))?
            .read_to_string(&mut slide)
            .map_err(|e| format!("第 {page} 页幻灯片无法读取 · {e}"))?;
        let texts = slide_texts(&slide);
        let Some((title, body)) = texts.split_first() else {
            return Err(format!("第 {page} 页没有文字内容"));
        };
        // The trailing run is the page counter "n / total"; it must match.
        let expected_counter = format!("{page} / {pages}");
        if body.last().map(String::as_str) != Some(expected_counter.as_str()) {
            return Err(format!("第 {page} 页缺少正确的页码标记"));
        }
        titles.push(title.clone());
        bullets.push(body[..body.len() - 1].to_vec());
    }
    Ok(DeckSummary { pages, titles, bullets })
}

/// Reopens the saved file and checks it against what was asked for.
pub(crate) fn verify_saved(path: &Path, deck: &Deck) -> Result<DeckSummary, String> {
    let summary = reopen(path)?;
    if summary.pages != deck.slides.len() {
        return Err(format!(
            "已保存的演示文稿页数不符：期望 {} 页，读回 {} 页",
            deck.slides.len(),
            summary.pages
        ));
    }
    for (index, slide) in deck.slides.iter().enumerate() {
        if summary.titles.get(index).map(String::as_str) != Some(slide.title.as_str()) {
            return Err(format!("第 {} 页标题读回不一致", index + 1));
        }
        let actual = summary.bullets.get(index).map(Vec::as_slice).unwrap_or(&[]);
        let expected: Vec<&str> = slide.bullets.iter().map(String::as_str).collect();
        if actual.iter().map(String::as_str).collect::<Vec<_>>() != expected {
            return Err(format!("第 {} 页正文读回不一致", index + 1));
        }
    }
    Ok(summary)
}

pub(crate) fn check(root: &Path) -> Result<(), String> {
    let cancel = Cancel::default();
    let lease = cancel.begin_action()?;
    let (file, pages) = create_for_action(
        &serde_json::json!({
            "title":"英语学习演示",
            "slides":[
                {"title":"用英语打招呼", "bullets":["Hello! 很高兴见到你。","Nice to meet you."]},
                {"title":"练习与反馈", "bullets":["用英语介绍自己。","比较 and & but 的用法。"]}
            ]
        }),
        root,
        &cancel,
        lease,
    )?;
    assert_eq!(pages, 2);
    // The saved file is reopened from disk, not trusted from memory.
    let summary = reopen(&file)?;
    assert_eq!(summary.pages, 2);
    assert_eq!(summary.titles, ["用英语打招呼", "练习与反馈"]);
    assert_eq!(summary.bullets[0], ["Hello! 很高兴见到你。", "Nice to meet you."]);
    println!("重开核验：{} 页 · {}", summary.pages, summary.titles.join(" / "));
    println!("WALI_DECK_FILE {}", serde_json::json!(file));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_editable_slides_with_escaped_chinese_content() {
        assert!(requested("打开 PowerPoint，做一个 ppt 讲解英语"));
        assert!(requested("把这份资料整理成 PPT"));
        assert!(requested("把刚才的搜索结果转成演示文稿"));
        assert!(!requested("点击 PowerPoint 的新建按钮"));
        assert!(!requested("把这份 PPT 转成 PDF"));
        assert!(!requested("修改现有 PPT"));
        assert!(!requested("不要把这份资料整理成 PPT"));
        assert!(!requested("打开 PowerPoint"));
        assert!(!requested("修改这份 PPT"));
        let deck = Deck {
            title: "英语".into(),
            slides: vec![Slide {
                title: "英语 & 中文".into(),
                bullets: vec!["例句 <测试>".into()],
            }],
        };
        let bytes = render(&deck).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut slide = String::new();
        archive
            .by_name("ppt/slides/slide1.xml")
            .unwrap()
            .read_to_string(&mut slide)
            .unwrap();
        assert!(slide.contains("<a:t>英语 &amp; 中文</a:t>"));
        assert!(slide.contains("<a:t>例句 &lt;测试&gt;</a:t>"));
    }

    #[test]
    fn saved_deck_reopens_with_the_same_pages_titles_and_text() {
        let deck = Deck {
            title: "英语学习演示".into(),
            slides: vec![
                Slide {
                    title: "用英语打招呼".into(),
                    bullets: vec!["Hello! 很高兴见到你。".into(), "Nice to meet you.".into()],
                },
                Slide {
                    title: "练习与反馈".into(),
                    bullets: vec!["比较 and &amp; but 的用法。".into()],
                },
            ],
        };
        let bytes = render(&deck).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "wali-deck-reopen-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("英语.pptx");
        std::fs::write(&path, &bytes).unwrap();
        let summary = verify_saved(&path, &deck).unwrap();
        assert_eq!(summary.pages, 2);
        assert_eq!(summary.titles, ["用英语打招呼", "练习与反馈"]);
        assert_eq!(summary.bullets[1], ["比较 and &amp; but 的用法。"]);

        // A deck that lost a slide must not pass as delivered.
        let wrong = Deck {
            title: "英语学习演示".into(),
            slides: deck.slides[..1].to_vec(),
        };
        assert!(verify_saved(&path, &wrong).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
