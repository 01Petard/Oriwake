use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{coordinator::ActionLease, task::Cancel};

pub(crate) const TOOL: &str = "create_powerpoint";
const BASE: &[u8] = include_bytes!("../resources/presentation-base.pptx");
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub(crate) fn requested(goal: &str) -> bool {
    let goal = goal.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| goal.contains(word));
    has(&["powerpoint", "ppt", "演示文稿", "幻灯片"])
        && has(&["做", "创建", "新建", "生成", "制作", "写一份", "出一份"])
        && !has(&[
            "这份",
            "这个文件",
            "现有",
            "已有",
            "修改",
            "覆盖",
            "追加",
            "如何",
            "怎么",
            "教我",
            "不要",
            "不用",
            "别",
            "？",
            "?",
        ])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Deck {
    title: String,
    slides: Vec<Slide>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Slide {
    title: String,
    bullets: Vec<String>,
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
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
        let relations = slides.clone().map(|page| {
            format!(r#"<Relationship Id="rId{}" Type="{REL}/slide" Target="slides/slide{page}.xml"/>"#, 99 + page)
        }).collect::<String>();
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
                "ppt/_rels/presentation.xml.rels" => {
                    Some(("</Relationships>", format!("{relations}</Relationships>")))
                }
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
                || slide
                    .bullets
                    .iter()
                    .any(|bullet| !contents.contains(&xml(bullet)))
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
    let deck: Deck =
        serde_json::from_value(args.clone()).map_err(|err| format!("演示文稿参数无效 · {err}"))?;
    let title = crate::document::Draft {
        title: deck.title.trim_end_matches(".pptx").into(),
        content: String::new(),
        ext: String::new(),
    }
    .validate()?
    .title;
    let valid = |text: &str, max| {
        !text.trim().is_empty()
            && text.chars().count() <= max
            && !text.chars().any(char::is_control)
    };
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
    let path = crate::document::create_verified(root, &title, "pptx", &bytes)?;
    Ok((path, deck.slides.len()))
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
    println!("{}", file.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_editable_slides_with_escaped_chinese_content() {
        assert!(requested("打开 PowerPoint，做一个 ppt 讲解英语"));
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
}
