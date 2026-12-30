// [INPUT]: 用户明确要求下载的壁纸主题与 WallpapersCraft 分类页。
// [OUTPUT]: 下载一张 4K 横屏 JPEG，返回核对过的本地路径和来源。
// [POS]: guided 调度网络请求。主线程核对图片并在任务有效时保存。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use std::{io::Read, time::Duration};

const SITE: &str = "https://wallpaperscraft.com";
const IMAGES: &str = "https://images.wallpaperscraft.com/image/single/";
const RESOLUTION: &str = "3840x2160";

pub(super) fn category(s: &str) -> Option<&'static str> {
    // 用户指定站点、其他目录或额外动作时交回通用任务，不丢弃约束。
    let request = s.trim_start_matches("请").trim_start_matches("帮我");
    let request = [
        "打开一个壁纸网站",
        "打开个壁纸网站",
        "打开壁纸网站",
        "在壁纸网站上",
        "去壁纸网站",
    ]
    .iter()
    .find_map(|prefix| request.strip_prefix(prefix))
    .unwrap_or(request)
    .trim_start_matches(['，', ',', '、', '。'])
    .trim_start_matches("然后");
    let subject = ["下载一张", "下载一幅", "下载个", "下载一个", "保存一张"]
        .iter()
        .find_map(|verb| request.strip_prefix(verb))?;
    let (theme, destination) = subject.split_once("壁纸")?;
    if !matches!(
        destination,
        "" | "到本地" | "到下载目录" | "到下载文件夹" | "保存到本地"
    ) || [
        "不要", "手机", "竖屏", "1080", "8k", "网站", "链接", "网址", "/", "？", "?",
    ]
    .iter()
    .any(|w| theme.contains(w))
    {
        return None;
    }
    [
        (
            "flowers",
            &["花花草草", "花草", "花朵", "鲜花", "花卉", "花海", "flowers"][..],
        ),
        ("nature", &["自然风景", "大自然", "风景", "自然景观"][..]),
        ("space", &["太空", "宇宙", "星空"][..]),
        ("animals", &["动物"][..]),
        ("city", &["城市"][..]),
        ("abstract", &["抽象"][..]),
    ]
    .into_iter()
    .find_map(|(topic, words)| words.iter().any(|w| theme.contains(w)).then_some(topic))
}

fn candidates(html: &str) -> Vec<&str> {
    html.split("href=\"/download/")
        .skip(1)
        .filter_map(|rest| rest.split_once('"')?.0.strip_suffix("/3840x2160"))
        .filter(|slug| {
            !slug.is_empty() && slug.len() <= 140 && slug.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .take(4)
        .collect()
}

async fn fetch(client: &reqwest::Client, url: &str, image: bool) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("壁纸站连接失败 · {e}"))?
        .error_for_status()
        .map_err(|e| format!("壁纸站请求失败 · {e}"))?;
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("");
    if kind != if image { "image/jpeg" } else { "text/html" } {
        return Err("壁纸站返回了非预期的文件格式".into());
    }
    let limit = if image { 20 * 1024 * 1024 } else { 2 * 1024 * 1024 };
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "壁纸下载中断")? {
        if data.len() + chunk.len() > limit {
            return Err("壁纸站响应超出大小限制".into());
        }
        data.extend_from_slice(&chunk);
    }
    if !image && data.starts_with(&[31, 139]) {
        let mut html = Vec::new();
        flate2::read::GzDecoder::new(&data[..])
            .take(limit as u64 + 1)
            .read_to_end(&mut html)
            .map_err(|_| "分类页解压失败")?;
        if html.len() > limit {
            return Err("分类页过大".into());
        }
        return Ok(html);
    }
    Ok(data)
}

struct Picture {
    slug: String,
    bytes: Vec<u8>,
}
async fn select(catalog: String, progress: Sender<usize>) -> Result<Picture, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法建立壁纸连接")?;
    let page = fetch(&client, &catalog, false).await?;
    let html = String::from_utf8_lossy(&page);
    let mut reason = "没有找到符合条件的 4K 横屏壁纸".to_owned();
    for slug in candidates(&html) {
        let _ = progress.send(1);
        let page = format!("{SITE}/download/{slug}/{RESOLUTION}");
        let image = format!("{IMAGES}{slug}_{RESOLUTION}.jpg");
        let detail = match fetch(&client, &page, false).await {
            Ok(body) => body,
            Err(e) => {
                reason = e;
                continue;
            }
        };
        if !String::from_utf8_lossy(&detail).contains(&format!("href=\"{image}\" download")) {
            continue;
        }
        let _ = progress.send(2);
        match fetch(&client, &image, true).await {
            Ok(bytes) if bytes.starts_with(&[255, 216, 255]) && bytes.ends_with(&[255, 217]) => {
                return Ok(Picture {
                    slug: slug.into(),
                    bytes,
                });
            }
            Ok(_) => reason = "下载的 JPEG 不完整".into(),
            Err(e) => reason = e,
        }
    }
    Err(reason)
}

pub(super) struct Download {
    request: tokio::task::AbortHandle,
    progress: Receiver<usize>,
    result: Receiver<Result<Picture, String>>,
    stage: usize,
}
impl Drop for Download {
    fn drop(&mut self) {
        self.request.abort();
    }
}
impl Download {
    pub(super) unsafe fn start(topic: &str) -> Result<Self, String> {
        let catalog = format!("{SITE}/catalog/{topic}/{RESOLUTION}");
        let url: Obj = msg_send![class!(NSURL),URLWithString:&*ns(&catalog)];
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let opened: Bool = msg_send![ws,openURL:url];
        if !opened.as_bool() {
            return Err("无法打开壁纸网站".into());
        }
        let (stage, progress) = mpsc::channel();
        let (tx, result) = mpsc::channel();
        let request = crate::services::model::spawn(async move {
            let out = tokio::time::timeout(Duration::from_secs(50), select(catalog, stage))
                .await
                .unwrap_or_else(|_| Err("获取壁纸超时，未保存文件".into()));
            let _ = tx.send(out);
        });
        Ok(Self {
            request,
            progress,
            result,
            stage: 0,
        })
    }
    pub(super) unsafe fn poll(&mut self) -> Result<(usize, Option<String>), String> {
        for n in self.progress.try_iter() {
            self.stage = self.stage.max(n)
        }
        let picture = match self.result.try_recv() {
            Ok(r) => r?,
            Err(mpsc::TryRecvError::Empty) => return Ok((self.stage, None)),
            Err(_) => return Err("下载任务已断开".into()),
        };
        let bytes = &picture.bytes;
        let data: Obj = msg_send![class!(NSData), dataWithBytes:bytes.as_ptr().cast::<c_void>(),length:bytes.len()];
        let rep: Allocated<AnyObject> = msg_send![class!(NSBitmapImageRep), alloc];
        let rep: Option<Retained<AnyObject>> = msg_send![rep,initWithData:data];
        let rep = rep.ok_or("无法读取壁纸图片")?;
        let width: isize = msg_send![&*rep, pixelsWide];
        let height: isize = msg_send![&*rep, pixelsHigh];
        if (width, height) != (3840, 2160) {
            return Err("壁纸分辨率与标注不符，未保存".into());
        }
        let downloads = std::env::home_dir().ok_or("未找到用户目录")?.join("Downloads");
        let path = crate::services::browser_research::save_download(
            &downloads,
            &format!("{}_{}.jpg", picture.slug, RESOLUTION),
            bytes,
        )?;
        if std::fs::read(&path).as_deref().ok() != Some(bytes.as_slice()) {
            return Err(format!("文件已写入但未通过核验，请检查 {}", path.display()));
        }
        Ok((
            3,
            Some(format!(
                "已保存 3840 × 2160 壁纸到 {}\n来源：{SITE}/download/{}/{RESOLUTION}",
                path.display(),
                picture.slug
            )),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_catalog_images_and_explicit_downloads() {
        assert_eq!(
            category("打开一个壁纸网站，下载一张花花草草的壁纸到本地"),
            Some("flowers")
        );
        assert_eq!(category("下载一张星空壁纸"), Some("space"));
        for text in [
            "不要下载一张花草壁纸",
            "下载一张花草壁纸到桌面",
            "下载一张花草手机壁纸",
            "如何下载一张花草壁纸",
        ] {
            assert_eq!(category(text), None);
        }
        let html = r#"href="/download/../3840x2160" href="/download/wild_22/3840x2160" href="/download/other/800x600""#;
        assert_eq!(candidates(html), ["wild_22"]);
    }
}
