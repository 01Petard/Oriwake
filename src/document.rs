// A document is always a new, editable plain text file. Never interpret
// names as paths or content as commands, even when they came from a model.
use std::{
    fs::OpenOptions,
    io::{Read, Seek, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub const SAMPLE: &str = "给未来的自己\n\n今天，留一点时间做一件真正想做的事。哪怕只走一小步，也值得记录。\n\n今天最想完成的事：\n1. 整理一个想法\n2. 把它变成一个小行动\n3. 睡前写下今天的收获\n";
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub title: String,
    pub content: String,
    // 空串等同于 txt；.md/.markdown 显式请求会变成 md。
    #[serde(default)]
    pub ext: String,
}

pub fn requested(s: &str) -> bool {
    if crate::navigation::named_input(crate::navigation::command_body(s)).is_some() {
        return false;
    }
    let lead = s.split(['：', ':', '“', '「']).next().unwrap_or(s);
    ![
        "不要",
        "别",
        "科普",
        "请问",
        "举例",
        "不用",
        "不需要",
        "不想",
        "请勿",
        "如何",
        "怎么",
        "为什么",
        "解释",
        "示例代码",
        "翻译",
        "教我",
        "取消",
        "删除",
        "覆盖",
        "修改已有",
        "打开已有",
        "不能",
        "是否",
        "能否",
        "吗",
        "？",
        "?",
    ]
    .iter()
    .any(|w| lead.contains(w))
        && ![
            "输入",
            "在搜索框",
            "百度搜索",
            "点击",
            "定位",
            "搜索",
            "圈出",
        ]
        .iter()
        .any(|w| s.starts_with(w))
        && !lead.contains("文件夹")
        && [
            "文件",
            "文稿",
            "文档",
            "记事本",
            "便签",
            "笔记",
            "文本",
            "txt",
            "清单",
        ]
        .iter()
        .any(|w| lead.contains(w))
        && ([
            "新建",
            "创建",
            "建个",
            "建一个",
            "生成",
            "写一",
            "保存为",
            "存为",
            "做一",
        ]
        .iter()
        .any(|w| lead.contains(w))
            || (lead.contains("打开")
                && (lead.contains("可编辑")
                    || lead.contains("能编辑")
                    || lead.contains("空白")
                    || lead.contains("一个新"))))
        && (lead.contains("桌面") || lead.contains("文本文件") || lead.contains("txt"))
}

fn clean(s: &str) -> &str {
    let s = s.trim();
    for (l, r) in [('「', '」'), ('“', '”'), ('"', '"')] {
        if let Some(v) = s.strip_prefix(l).and_then(|x| x.strip_suffix(r)) {
            return v;
        }
    }
    s
}

/// 允许显式指定扩展名的纯文本家族（代码/文档），白名单外一律落成 txt。
pub(crate) const TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "py", "js", "ts", "html", "css", "json", "sh", "sql", "yml", "yaml",
];
fn normalize_ext(ext: &str) -> Option<&'static str> {
    let low = ext.trim_start_matches('.').to_ascii_lowercase();
    let hit = match low.as_str() {
        "md" | "markdown" => "md",
        "txt" => "txt",
        "py" => "py",
        "js" => "js",
        "ts" => "ts",
        "html" => "html",
        "css" => "css",
        "json" => "json",
        "sh" => "sh",
        "sql" => "sql",
        "yml" | "yaml" => "yml",
        _ => return None,
    };
    Some(hit)
}

impl Draft {
    pub fn validate(mut self) -> Result<Self, String> {
        self.title = clean(&self.title).trim().to_string();
        let lower = self.title.to_ascii_lowercase();
        if let Some(dot) = lower.rfind('.')
            && let Some(ext) = normalize_ext(&lower[dot + 1..])
            && lower[..dot].chars().count() >= 1
        {
            self.title.truncate(dot);
            self.ext = ext.into();
        }
        if self.title.is_empty()
            || self.title.starts_with('.')
            || self.title.contains(['/', '\\', ':'])
            || self.title.chars().count() > 52
            || self.title.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            || self.content.len() > 128 * 1024
            || self.content.contains('\0')
        {
            return Err("请使用简短文件名和不超过 128 KB 的文本，不能指定路径".into());
        }
        Ok(self)
    }
    // None means the user requested authored content. Let the configured model
    // draft it rather than silently substituting a generic note.
    pub fn literal(goal: &str) -> Option<Self> {
        let head = goal.split(['，', ',', '。', '\n']).next()?;
        // 显式给了带后缀的文件名（如 wali-测试笔记.md）就照用户的来。
        let explicit = goal
            .split(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '，' | '。' | '：' | ':' | '「' | '」' | '“' | '”' | '、' | '；' | ';'
                    )
            })
            .find(|tok| {
                let t = clean(tok);
                t.contains('.')
                    && t.rsplit('.')
                        .next()
                        .is_some_and(|e| normalize_ext(e).is_some())
                    && t.rsplit('.').nth(1).is_some_and(|stem| !stem.is_empty())
                    && t.chars().count() > 4
                    && !t.contains('/')
            })
            .map(|t| clean(t).to_string());
        let title = explicit.unwrap_or_else(|| {
            ["命名为", "名字叫", "名为", "叫做", "叫"]
                .iter()
                .find_map(|k| head.split_once(k))
                .map(|(_, s)| {
                    let s = s.split(['：', ':']).next().unwrap_or(s);
                    let s = s
                        .strip_suffix("的文本文件")
                        .or_else(|| s.strip_suffix("的文件"))
                        .or_else(|| s.strip_suffix("的文档"))
                        .unwrap_or(s);
                    clean(s).to_string()
                })
                .unwrap_or_else(|| "WaLi 随笔".to_string())
        });
        let body = [
            "内容为",
            "内容是",
            "写入",
            "写上",
            "内容：",
            "内容:",
            "写着",
            "写下",
        ]
        .iter()
        .filter_map(|k| goal.find(k).map(|i| (i, k.len())))
        .min()
        .map(|(i, n)| goal[i + n..].trim_start_matches(['：', ':', ' ']));
        let content = if let Some(s) = body.filter(|s| {
            !s.is_empty()
                && !s.contains("随意")
                && !s.contains("随便")
                && !s.starts_with("一些")
                && !s.starts_with("一篇")
        }) {
            let s = clean(s);
            let s = s
                .trim_start_matches("如下：")
                .trim_start_matches("如下:")
                .trim_start();
            s.strip_prefix("代码：")
                .or_else(|| s.strip_prefix("代码:"))
                .or_else(|| s.strip_prefix("代码如下："))
                .or_else(|| s.strip_prefix("代码如下:"))
                .unwrap_or(s)
                .trim()
                .to_string()
        } else if ["随意", "随便", "任意内容", "随手写"]
            .iter()
            .any(|w| goal.contains(w))
        {
            SAMPLE.to_string()
        } else if goal.contains("空白")
            || ![
                "写",
                "生成",
                "清单",
                "内容",
                "计划",
                "总结",
                "关于",
                "保存为",
                "存为",
                "整理",
            ]
            .iter()
            .any(|w| goal.contains(w))
        {
            String::new()
        } else {
            return None;
        };
        // 「写标题「X」」— 保留用户点名的标题；md 写成 # 标题，txt 写成首行。
        let heading = goal
            .split("标题")
            .nth(1)
            .map(|rest| {
                let rest = rest.trim_start();
                for (l, r) in [('「', '」'), ('“', '”'), ('"', '"')] {
                    if let Some(v) = rest.strip_prefix(l).and_then(|x| x.split(r).next()) {
                        return clean(v).to_string();
                    }
                }
                rest.split(['，', ',', '。', '：', ':', '\n'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .filter(|h| !h.is_empty() && h.chars().count() <= 40);
        let mut content = content;
        if let Some(h) = heading
            && !content.is_empty()
            && !content.starts_with(&h)
        {
            let lower = title.to_ascii_lowercase();
            content = if lower.ends_with(".md") || lower.ends_with(".markdown") {
                format!("# {h}\n\n{content}")
            } else {
                format!("{h}\n\n{content}")
            };
        }
        Some(Self {
            title,
            content,
            ext: String::new(),
        })
    }
    pub fn create(&self, root: &Path) -> Result<PathBuf, String> {
        let ext = if self.ext.is_empty() {
            "txt"
        } else {
            self.ext.as_str()
        };
        self.create_as(root, ext)
    }
    // Plain text and Markdown share the same safety rules; only the suffix differs.
    pub fn create_as(&self, root: &Path, ext: &str) -> Result<PathBuf, String> {
        let ext = normalize_ext(ext).unwrap_or("txt");
        create_verified(root, &self.title, ext, self.content.as_bytes())
    }
}

pub(crate) fn create_verified(
    root: &Path,
    title: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    for i in 1..=999 {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!(" {i}")
        };
        let path = root.join(format!("{title}{suffix}.{ext}"));
        let mut file =
            match OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Err(
                    "桌面写入未获授权。请在「电脑权限」中打开“文件与文件夹”，允许访问桌面后重试"
                        .into(),
                ),
                Err(e) => return Err(format!("无法在桌面新建文件 · {e}")),
            };
        let mut got = Vec::new();
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .and_then(|_| file.rewind())
            .and_then(|_| file.read_to_end(&mut got))
            .map_err(|e| format!("{} 已创建，写入或核对失败 · {e}", path.display()))?;
        if got != bytes {
            return Err(format!("{} 内容未通过核对，请检查文件", path.display()));
        }
        return Ok(path);
    }
    Err("同名文件过多，请换一个文件名".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_request_and_literal() {
        let goal = "在我的电脑桌面打开一个能编辑的文件吧，在里边写一些内容，你随意写就行";
        assert!(requested(goal));
        assert_eq!(Draft::literal(goal).unwrap().content, SAMPLE);
        let d = Draft::literal("在桌面新建名为「计划」的文件，写入：今天\n然后打开浏览器").unwrap();
        assert_eq!(d.title, "计划");
        assert_eq!(d.content, "今天\n然后打开浏览器");
        assert!(Draft::literal("在桌面写一份关于火星的文档").is_none());
        for s in [
            "不要在桌面新建文档",
            "怎么在桌面创建文本文件？",
            "打开桌面文件夹",
            "输入 在桌面创建文件",
            "在备注里输入在桌面创建文件",
            "别在桌面新建文件",
            "在桌面打开已有的文本文件",
        ] {
            assert!(!requested(s), "{s}");
        }
    }
    #[test]
    fn explicit_md_filename_is_honoured() {
        let draft = Draft::literal(
            "在桌面新建一个 Markdown 文件 wali-测试笔记.md，内容：第一行今天测试了计算器",
        )
        .unwrap();
        assert_eq!(draft.title, "wali-测试笔记.md");
        let draft = draft.validate().unwrap();
        assert_eq!(draft.title, "wali-测试笔记");
        assert_eq!(draft.ext, "md");
        let plan = crate::task::Plan::document(draft).unwrap();
        assert_eq!(
            plan.summary(),
            "在桌面新建「wali-测试笔记.md」并用文本编辑打开"
        );
    }
    #[test]
    fn code_file_extension_and_payload() {
        let draft =
            Draft::literal("在桌面创建 hello.py 文件，写入代码：print(\"hello wali\")").unwrap();
        assert_eq!(draft.title, "hello.py");
        let draft = draft.validate().unwrap();
        assert_eq!(draft.ext, "py");
        assert_eq!(draft.title, "hello");
        assert_eq!(draft.content, "print(\"hello wali\")");
    }
    #[test]
    fn markdown_files_use_md_suffix() {
        let dir = std::env::temp_dir().join(format!("wali-md-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let draft = Draft {
            title: "小傅哥技术博客.md".into(),
            content: "# 小傅哥技术博客\n\n- 博客：bugstack.cn\n".into(),
            ext: String::new(),
        }
        .validate()
        .unwrap();
        assert_eq!(draft.title, "小傅哥技术博客");
        let path = draft.create_as(&dir, "md").unwrap();
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("md"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), draft.content);
        // Unknown suffixes fall back to txt, never to an arbitrary extension.
        let fallback = draft.create_as(&dir, "exe").unwrap();
        assert_eq!(fallback.extension().and_then(|e| e.to_str()), Some("txt"));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(fallback).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn safe_create() {
        let dir = std::env::temp_dir().join(format!("wali-doc-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let draft = Draft {
            title: "周报.txt".into(),
            content: "第一行\n第二行 🌿".into(),
            ext: String::new(),
        }
        .validate()
        .unwrap();
        let a = draft.create(&dir).unwrap();
        let b = draft.create(&dir).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), draft.content);
        for n in ["../x", "/tmp/1", "a:b", ".hidden"] {
            assert!(
                Draft {
                    title: n.into(),
                    content: String::new(),
                    ext: String::new()
                }
                .validate()
                .is_err()
            )
        }
        for p in [a, b] {
            std::fs::remove_file(p).unwrap()
        }
        std::fs::remove_dir(dir).unwrap()
    }
}
