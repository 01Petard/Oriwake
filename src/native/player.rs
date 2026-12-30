// [INPUT]: 专用 WKWebView 的页面、媒体标识与播放时钟。
// [OUTPUT]: 对哔哩哔哩与 YouTube 分站选片、定位并核对播放时钟。
// [POS]: 只在主线程访问 WebKit，不读写用户的浏览器标签。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use std::time::Duration;
#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Seek {
    Seconds(u32),
    Percent(u32),
}

impl Seek {
    pub(super) fn target(self, duration: f64) -> Result<f64, String> {
        let t = match self {
            Self::Seconds(n) => n as f64,
            Self::Percent(n) => duration * n as f64 / 100.,
        };
        if !duration.is_finite() || t >= duration {
            Err("时间超出本片范围，未调整播放位置".into())
        } else {
            Ok(t)
        }
    }
}
fn number(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse() {
        return Some(n);
    }
    let digit = |s: &str| match s {
        "零" | "〇" => Some(0),
        "一" => Some(1),
        "二" | "两" => Some(2),
        "三" => Some(3),
        "四" => Some(4),
        "五" => Some(5),
        "六" => Some(6),
        "七" => Some(7),
        "八" => Some(8),
        "九" => Some(9),
        _ => None,
    };
    if let Some((t, u)) = s.split_once('十') {
        return Some((if t.is_empty() { 1 } else { digit(t)? }) * 10 + if u.is_empty() { 0 } else { digit(u)? });
    }
    digit(s)
}
pub(super) fn seek(s: &str) -> Option<Seek> {
    let s = s
        .trim_end_matches(['。', '！', ' ', '钟'])
        .replace('：', ":")
        .replace('％', "%");
    let tail = s.rsplit(['到', '为', '成', '，', ',', ' ']).next()?;
    if let Some(n) = tail.strip_suffix('%').or_else(|| tail.strip_prefix("百分之")) {
        return number(n).map(Seek::Percent);
    }
    if tail == "一半" {
        return Some(Seek::Percent(50));
    }
    if tail.contains(':') {
        let mut time = 0u32;
        for (i, part) in tail.split(':').enumerate() {
            let n = part.parse::<u32>().ok()?;
            if i > 2 || i > 0 && n >= 60 {
                return None;
            }
            time = time.checked_mul(60)?.checked_add(n)?;
        }
        return Some(Seek::Seconds(time));
    }
    let tail = tail.strip_suffix('秒').unwrap_or(tail);
    if tail.is_empty() {
        return None;
    }
    let (m, s) = tail.split_once('分').unwrap_or(("零", tail));
    let seconds = if s.is_empty() { 0 } else { number(s)? };
    Some(Seek::Seconds(number(m)?.checked_mul(60)?.checked_add(seconds)?))
}
#[derive(serde::Deserialize)]
struct Sample {
    id: String,
    time: f64,
    duration: f64,
    paused: bool,
    rate: f64,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
enum Page {
    Wait,
    Ad,
    Login,
    Live,
    Blocked,
    List { ids: Vec<String> },
    Video(Sample),
    Sent,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Site {
    Youtube,
    Bilibili,
}
impl Site {
    fn valid_id(self, id: &str) -> bool {
        match self {
            Self::Youtube => id.len() == 11 && id.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
            Self::Bilibili => id.len() == 12 && id.starts_with("BV") && id.bytes().all(|c| c.is_ascii_alphanumeric()),
        }
    }
}
pub(super) struct Player {
    site: Site,
    window: Retained<AnyObject>,
    web: Retained<AnyObject>,
    id: Option<String>,
    candidates: Vec<String>,
}
impl Player {
    pub(super) unsafe fn new(site: Site) -> Self {
        let config: Retained<AnyObject> = msg_send![class!(WKWebViewConfiguration), new];
        let store: Obj = msg_send![class!(WKWebsiteDataStore), nonPersistentDataStore];
        let _: () = msg_send![&*config,setWebsiteDataStore:store];
        let _: () = msg_send![&*config,setMediaTypesRequiringUserActionForPlayback:0usize];
        // 默认 WKWebView 缺少 Safari 兼容标识，哔哩哔哩会跳到浏览器下载页。
        let agent = concat!("Version/18.6 Safari/605.1.15 Oriwake/", env!("CARGO_PKG_VERSION"));
        let _: () = msg_send![&*config,setApplicationNameForUserAgent:&*ns(agent)];
        let frame = rect(0., 0., 960., 600.);
        let web: Allocated<AnyObject> = msg_send![class!(WKWebView), alloc];
        let web: Retained<AnyObject> = msg_send![web,initWithFrame:frame,configuration:&*config];
        let w: Allocated<AnyObject> = msg_send![class!(NSWindow), alloc];
        let window: Retained<AnyObject> =
            msg_send![w,initWithContentRect:frame,styleMask:15usize,backing:2usize,defer:Bool::NO];
        let _: () = msg_send![&*window,setReleasedWhenClosed:Bool::NO];
        let _: () = msg_send![&*window,setContentView:&*web];
        let title = match site {
            Site::Youtube => "Oriwake · YouTube",
            Site::Bilibili => "Oriwake · 哔哩哔哩",
        };
        let _: () = msg_send![&*window,setTitle:&*ns(title)];
        let _: () = msg_send![&*window, center];
        Self {
            site,
            window,
            web,
            id: None,
            candidates: vec![],
        }
    }
    pub(super) unsafe fn visible(&self) -> bool {
        let shown: Bool = msg_send![&*self.window, isVisible];
        shown.as_bool()
    }
    // 验收使用内存页面，不联网。播放时钟仅用于测试回读和改口。
    pub(super) unsafe fn fixture(&mut self) {
        self.id = Some("fixture0001".into());
        let html = r#"<div id="movie_player"><video class="html5-main-video"></video></div>
        <script>
        const v=document.querySelector('video')
        let base=0,start=performance.now()
        Object.defineProperties(v,{
          currentTime:{get(){return base+(performance.now()-start)/1000},set(t){base=t;start=performance.now()}},
          duration:{value:420},readyState:{value:4},paused:{value:false},seeking:{value:false}
        })
        </script>"#;
        let u: Obj = msg_send![class!(NSURL),URLWithString:&*ns("https://www.youtube.com/watch?v=fixture0001")];
        let _: Obj = msg_send![&*self.web,loadHTMLString:&*ns(html),baseURL:u];
        let _: () = msg_send![&*self.window,setAlphaValue:0f64];
        let _: () = msg_send![&*self.window,orderBack:NIL];
    }
    pub(super) unsafe fn close(&self) {
        let _: () = msg_send![&*self.web, stopLoading];
        let _: () = msg_send![&*self.window, close];
    }
    unsafe fn load(&self, url: &str) {
        let u: Obj = msg_send![class!(NSURL),URLWithString:&*ns(url)];
        let request: Obj = msg_send![class!(NSURLRequest),requestWithURL:u];
        let _: Obj = msg_send![&*self.web,loadRequest:request];
    }
    pub(super) unsafe fn open(&mut self, index: usize) -> Result<(), String> {
        if index == 0 {
            self.candidates.clear();
            self.id = None;
            self.load(match self.site {
                Site::Youtube => "https://www.youtube.com/results?search_query=nature+walk+4k",
                Site::Bilibili => "https://www.bilibili.com/",
            });
        } else {
            let id = self.candidates.get(index - 1).ok_or("列表里还没有这一项")?;
            if !self.site.valid_id(id) {
                return Err("视频编号无效".into());
            }
            self.id = Some(id.clone());
            let url = match self.site {
                Site::Youtube => format!("https://www.youtube.com/watch?v={id}"),
                Site::Bilibili => format!("https://www.bilibili.com/video/{id}/"),
            };
            self.load(&url);
        }
        let _: () = msg_send![&*self.window,makeKeyAndOrderFront:NIL];
        Ok(())
    }
    unsafe fn request(&self, action: &str) -> Receiver<Result<Page, String>> {
        // 只传已校验的视频编号、枚举动作和数字。页面文字不会成为可执行代码。
        let expected = serde_json::to_string(&self.id).unwrap();
        let bili = self.site == Site::Bilibili;
        let script = format!(
            "(()=>{{const bili={bili},expected={expected},action={action};{} }})()",
            include_str!("player.js")
        );
        let (tx, rx) = mpsc::channel();
        let read_only = action == "null";
        let callback = RcBlock::new(move |value: Obj, error: Obj| {
            let result = if error.is_null() && !value.is_null() && {
                let string: Bool = msg_send![value, isKindOfClass:class!(NSString)];
                string.as_bool()
            } {
                let raw = (&*(value as *const NSString)).to_string();
                serde_json::from_str(&raw).map_err(|_| "未能读回播放器状态".to_owned())
            } else if read_only {
                // 导航切换文档时 JS 回调会失效。仅重读状态，播放和定位都不重发。
                Ok(Page::Wait)
            } else {
                Err("页面切换中，无法确认操作结果".into())
            };
            let _ = tx.send(result);
        });
        let _: () = msg_send![&*self.web,evaluateJavaScript:&*ns(&script),completionHandler:&*callback];
        rx
    }
}
pub(super) struct Playback {
    seek: Option<Seek>,
    pending: Option<Receiver<Result<Page, String>>>,
    start: Instant,
    next: Instant,
    played: bool,
    jumped: Option<(f64, Instant)>,
    first: Option<(f64, Instant)>,
    pub(super) step: usize,
    pub(super) status: &'static str,
}
impl Playback {
    pub(super) fn new(seek: Option<Seek>) -> Self {
        Self {
            seek,
            pending: None,
            start: Instant::now(),
            next: Instant::now(),
            played: false,
            jumped: None,
            first: None,
            step: 0,
            status: "正在读取视频列表",
        }
    }
    pub(super) fn sent(&self) -> bool {
        self.played || self.jumped.is_some()
    }
    pub(super) fn recheck(&mut self) {
        self.start = Instant::now();
        self.first = None;
        self.pending = None;
    }
    pub(super) unsafe fn poll(&mut self, player: &mut Player) -> Result<Option<String>, String> {
        if !player.visible() {
            return Err("播放窗口已关闭".into());
        }
        if self.start.elapsed().as_secs() >= 45 {
            return Err(format!("{} · 等待超时，未核实播放结果", self.status));
        }
        if self.next > Instant::now() {
            return Ok(None);
        }
        self.next = Instant::now() + Duration::from_millis(200);
        let Some(rx) = self.pending.take() else {
            let loading: Bool = msg_send![&*player.web, isLoading];
            if loading.as_bool() && self.start.elapsed() < Duration::from_secs(2) {
                return Ok(None);
            }
            self.pending = Some(player.request("null"));
            return Ok(None);
        };
        let state = match rx.try_recv() {
            Ok(result) => result?,
            Err(mpsc::TryRecvError::Empty) => {
                self.pending = Some(rx);
                return Ok(None);
            }
            Err(_) => return Err("播放窗口已断开".into()),
        };
        match state {
            Page::Wait | Page::Sent => {}
            Page::Blocked => return Err("页面已变化或无法播放，已停止操作".into()),
            Page::Login => return Err("页面要求登录或确认，已停止操作".into()),
            Page::Live => return Err("这是直播或不可定位的视频，请换一条".into()),
            Page::Ad => {
                self.status = "等待广告结束";
                self.first = None;
            }
            Page::List { ids } if player.id.is_none() => {
                player.candidates = ids.into_iter().filter(|id| player.site.valid_id(id)).take(12).collect();
                player.open(1)?;
                self.step = 1;
                self.status = "已选中视频 · 等待播放器";
            }
            Page::Video(v) => {
                if Some(&v.id) != player.id.as_ref() || !player.site.valid_id(&v.id) {
                    return Err("目标视频已改变，未调整播放位置".into());
                }
                self.step = self.step.max(2);
                if v.paused {
                    self.first = None;
                    if !self.played {
                        self.played = true;
                        self.pending = Some(player.request("\"play\""));
                    }
                    self.status = "等待播放 · 如受限制请点击播放";
                } else if let Some((first, at)) = self.first {
                    let elapsed = at.elapsed().as_secs_f64();
                    if v.time - first > 0.15 && v.time - first <= elapsed * v.rate + 1.5 {
                        if let Some(to) = self.seek
                            && self.jumped.is_none()
                        {
                            let target = to.target(v.duration)?;
                            self.jumped = Some((target, Instant::now()));
                            self.step = 3;
                            self.pending = Some(player.request(&target.to_string()));
                            self.first = None;
                            self.status = "已请求定位 · 正在读回播放进度";
                        } else {
                            if let Some((target, since)) = self.jumped {
                                let predicted = target + since.elapsed().as_secs_f64() * v.rate;
                                if (v.time - predicted).abs() > 2. {
                                    return Err("播放时间与目标偏差超过 2 秒，未确认定位".into());
                                }
                            }
                            return Ok(Some(format!(
                                "已核实同一视频正在播放，进度从 {:.1} 秒前进至 {:.1} 秒。",
                                first, v.time
                            )));
                        }
                    } else if elapsed > 3. {
                        self.first = None;
                    }
                } else {
                    self.status = "正在核对播放时间";
                    self.first = Some((v.time, Instant::now()));
                }
            }
            _ => {}
        }
        Ok(None)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seconds_percent_and_bounds() {
        for s in ["改到两分十秒", "拖到 02:10", "跳到130秒"] {
            assert_eq!(seek(s), Some(Seek::Seconds(130)))
        }
        assert_eq!(seek("拉到50%").unwrap().target(400.).unwrap(), 200.);
        assert!(seek("进度条拉到 02:60").is_none());
        for invalid in ["进度条拉到", "跳到秒", "改到 ", "拖到：", "跳到"] {
            assert!(seek(invalid).is_none());
        }
        assert!(seek("跳到五分钟").unwrap().target(120.).is_err());
        assert!(!Site::Youtube.valid_id("bad&v=test1"));
        assert!(Site::Bilibili.valid_id("BV12345678Ab"));
        for id in ["BV12345678/A", "BV12345678Ab?", "fixture0001", "av1234567890"] {
            assert!(!Site::Bilibili.valid_id(id));
        }
    }
}
