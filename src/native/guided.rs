// [INPUT]: 用户明确指定的下载、播放或终端目标、主线程 tick 和 Job。
// [OUTPUT]: 分阶段执行、目标修订、确认及核验后的完成回执。
// [POS]: 有确定完成条件的任务与模型循环共享会话、任务和取消入口。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use crate::conversation::session::events::Fact;
use player::{Playback, Player, Seek, Site};
use terminal::{Language, Run};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    Wallpaper(&'static str),
    ListHome,
    Hello(Language),
    Video(Site, Option<Seek>),
    Seek(Seek),
}

fn goal(input: &str, has_player: bool) -> Option<Goal> {
    let s = input
        .trim()
        .trim_end_matches(['！', '。'])
        .to_lowercase()
        .replace(' ', "");
    if let Some(topic) = wallpaper::category(&s) {
        return Some(Goal::Wallpaper(topic));
    }
    // 只接受家目录首层查询，不把附带路径、过滤条件或其他指令丢掉。
    let listing = s.replace(['，', '、', ','], "");
    let listing = listing
        .strip_prefix("请帮我")
        .or_else(|| listing.strip_prefix("帮我"))
        .or_else(|| listing.strip_prefix("请"))
        .unwrap_or(&listing);
    if let Some(rest) = ["打开终端", "打开terminal", "在终端里", "在终端", "用终端"]
        .iter()
        .find_map(|p| listing.strip_prefix(p))
    {
        let rest = ["输入指令", "输入命令", "执行命令", "运行命令"]
            .iter()
            .find_map(|p| rest.strip_prefix(p))
            .unwrap_or(rest);
        let rest = ["看一下", "看看", "列出", "查看", "显示"]
            .iter()
            .find_map(|p| rest.strip_prefix(p))
            .unwrap_or(rest);
        if ["家目录", "主目录", "用户主目录"]
            .iter()
            .filter_map(|p| rest.strip_prefix(p))
            .any(|tail| {
                matches!(
                    tail,
                    "下有哪些文件"
                        | "下有什么文件"
                        | "有哪些文件"
                        | "里有哪些文件"
                        | "下的文件"
                        | "中的文件"
                        | "下的文件和文件夹"
                )
            })
        {
            return Some(Goal::ListHome);
        }
    }
    // 只有用户明确指定内置播放器时，才创建 WebKit 窗口。
    let s = s.replace("内置浏览器", "内置播放器");
    let s = s.as_str();
    if [
        "如何",
        "怎么",
        "不要",
        "别",
        "能否",
        "为什么",
        "?",
        "？",
        "不能",
        "解释",
        "假如",
        "不要",
        "不想",
        "教程",
        "如果",
        "别再",
        "顺便",
        "同时",
        "然后打开",
        "并打开",
        "发给",
        "下载",
        "保存到",
        "删除",
        "禁止",
    ]
    .iter()
    .any(|w| s.contains(w))
    {
        return None;
    }
    if (s.contains("终端") || s.contains("terminal"))
        && (s.contains("helloworld") || s.contains("hello,world"))
        && s.contains("运行")
        && (s.contains("编译") || s.contains("写"))
        && !["python", "rust", "go语言", "java", "swift", "脚本"]
            .iter()
            .any(|w| s.contains(w))
    {
        return Some(Goal::Hello(if s.contains("c++") || s.contains("cpp") {
            Language::Cpp
        } else {
            Language::C
        }));
    }
    let position = player::seek(s);
    let youtube = s.contains("youtube") || s.contains("油管");
    let bili = ["哔哩哔哩", "b站", "bilibili"].iter().any(|site| s.contains(site));
    if [
        "用内置播放器",
        "使用内置播放器",
        "在内置播放器",
        "打开内置播放器",
        "内置播放器",
    ]
    .iter()
    .any(|prefix| crate::desktop::navigation::command_body(s).starts_with(prefix))
        && youtube != bili
        && (s.contains("播放") || s.contains("放个") || s.contains("放一"))
        && ["随便", "随机", "任意", "放一个视频", "放个视频"]
            .iter()
            .any(|w| s.contains(w))
        && ![
            "搜索",
            "指定",
            "链接",
            "http:",
            "https:",
            "浏览器",
            "标签页",
            "火狐",
            "firefox",
            "夸克",
            "safari",
            "chrome",
            "edge",
            "直播",
            "番剧",
            "客户端",
        ]
        .iter()
        .any(|w| s.contains(w))
    {
        if ["进度", "跳到", "拖到", "拉到", "快进"].iter().any(|w| s.contains(w)) && position.is_none() {
            return None;
        }
        return Some(Goal::Video(if bili { Site::Bilibili } else { Site::Youtube }, position));
    }
    if has_player
        && ["进度条", "跳到", "改到", "拖到", "拉到", "播放到", "把进度", "把视频"]
            .iter()
            .any(|w| s.starts_with(w))
    {
        return position.map(Goal::Seek);
    }
    None
}
enum Work {
    Wallpaper(wallpaper::Download),
    Review(Language),
    Terminal(Run),
    Watch(Playback),
}
pub(super) struct Guided {
    work: Work,
    pub(super) paused: bool,
    step: usize,
    tick: Instant,
}
impl App {
    pub(super) fn guided_paused(&self) -> bool {
        self.guided.as_ref().is_some_and(|g| g.paused)
    }
    pub(super) fn terminal_review(&self) -> bool {
        matches!(self.guided.as_ref().map(|g| &g.work), Some(Work::Review(_)))
    }
    pub(super) unsafe fn start_guided(&mut self, raw: &str) -> bool {
        let open = self.player.as_ref().is_some_and(|p| p.visible());
        let Some(goal) = goal(raw, open) else { return false };
        self.begin_job();
        let job = self.job.as_mut().unwrap();
        job.agent = true;
        job.goal = Some(raw.into());
        self.session
            .journal()
            .record(Some(job.task_id.get()), Fact::TaskStarted { goal: raw.into() });
        if let Err(reason) = self.persist_session_context_result() {
            self.complete(Err(reason));
            return true;
        }
        let work = match goal {
            Goal::Wallpaper(topic) => {
                self.add("计划 · 壁纸", "打开分类页 → 选择横屏大图 → 下载并核对文件");
                match wallpaper::Download::start(topic) {
                    Ok(download) => Work::Wallpaper(download),
                    Err(reason) => {
                        self.complete(Err(reason));
                        return true;
                    }
                }
            }
            Goal::ListHome => {
                self.add("计划 · 终端", "打开独立终端 → 列出家目录 → 核对条目数和退出码");
                match Run::launch(terminal::Task::ListHome) {
                    Ok(run) => Work::Terminal(run),
                    Err(reason) => {
                        self.complete(Err(reason));
                        return true;
                    }
                }
            }
            Goal::Hello(language) => {
                self.review_example(language);
                Work::Review(language)
            }
            Goal::Video(site, position) => {
                if let Some(old) = self.player.take() {
                    old.close();
                }
                let p = self.player.insert(Player::new(site));
                if let Err(e) = p.open(0) {
                    self.complete(Err(e));
                    return true;
                }
                self.add("计划 · 播放", "读取视频列表 → 选择普通视频 → 核对播放时间");
                Work::Watch(Playback::new(position))
            }
            Goal::Seek(to) => {
                self.add("计划 · 定位", "核对当前视频 → 调整进度 → 读回时间");
                Work::Watch(Playback::new(Some(to)))
            }
        };
        self.guided = Some(Guided {
            work,
            paused: false,
            step: 0,
            tick: Instant::now(),
        });
        true
    }
    unsafe fn review_example(&mut self, language: Language) {
        self.show_window(Surface::Chat);
        self.add("Oriwake", &language.preview());
        let _: () = msg_send![self.confirm,setTitle:&*ns("确认运行")];
        let _: () = msg_send![self.confirm,setEnabled:Bool::YES];
        self.task_activity = "等待你核对命令 · 尚未写入文件".into();
        set(self.status, &self.task_activity);
    }
    pub(super) unsafe fn confirm_example(&mut self) {
        if self.input_router.busy() || self.guided_paused() {
            return set(self.status, "请先处理补充或继续任务");
        }
        let Some(Guided {
            work: Work::Review(lang),
            ..
        }) = &self.guided
        else {
            return;
        };
        let language = *lang;
        let Some(job) = &self.job else { return };
        self.session.journal().record(
            Some(job.task_id.get()),
            Fact::ToolCall {
                name: "terminal_example".into(),
                arguments: format!("{language:?}"),
            },
        );
        if let Err(reason) = self.persist_session_context_result() {
            return self.finish_guided(Err(reason));
        }
        self.clear_confirm();
        match Run::launch(terminal::Task::Compile(language)) {
            Ok(run) => {
                self.guided.as_mut().unwrap().work = Work::Terminal(run);
                self.add("计划 · 终端", "已确认 → 写入并读回源码 → 编译 → 运行");
            }
            Err(e) => self.finish_guided(Err(e)),
        }
    }
    pub(super) unsafe fn revise_guided(&mut self, input: &str) {
        let Some(g) = &mut self.guided else { return };
        let Some(job) = &mut self.job else { return };
        let normalized = input.to_lowercase().replace(' ', "");
        let mut review = None;
        match &mut g.work {
            Work::Wallpaper(download) => {
                let Some(topic) = wallpaper::category(&format!("下载一张{normalized}壁纸")) else {
                    return set(self.status, "请指定新壁纸主题");
                };
                match wallpaper::Download::start(topic) {
                    Ok(next) => {
                        *download = next;
                        g.step = 0;
                    }
                    Err(e) => return set(self.status, &e),
                }
            }
            Work::Review(language) => {
                let to = if normalized.contains("c++") || normalized.contains("cpp") {
                    Language::Cpp
                } else if normalized.ends_with('c') || normalized.ends_with("c语言") {
                    Language::C
                } else {
                    return set(self.status, "示例支持 C 和 C++，请指定语言或取消");
                };
                *language = to;
                review = Some(to);
            }
            Work::Terminal(_) => return set(self.status, "命令已提交，请取消后重新确认新命令"),
            Work::Watch(play) => {
                let next = if normalized.contains("第二个") || normalized.contains("第2个") {
                    Some(2)
                } else if normalized.contains("第一个") {
                    Some(1)
                } else {
                    None
                };
                let to = player::seek(input);
                if let Some(index) = next {
                    if let Err(e) = self.player.as_mut().unwrap().open(index) {
                        return set(self.status, &e);
                    }
                } else if to.is_none() {
                    return set(self.status, "请指定播放时间，例如「跳到 02:10」");
                }
                *play = Playback::new(to);
                g.step = 0;
            }
        }
        job.cancel.revise();
        let version = job.cancel.revision();
        if let Some(goal) = &mut job.goal {
            goal.push_str(&format!("\n改为：{input}"))
        }
        self.add("改口", &format!("目标 v{version} · {input}"));
        self.phase = None;
        if let Some(lang) = review {
            self.review_example(lang)
        }
    }
    pub(super) unsafe fn pause_guided(&mut self, pause: bool) {
        let Some(g) = &mut self.guided else { return };
        if g.paused == pause {
            return;
        }
        if let Work::Terminal(run) = &mut g.work
            && let Err(e) = run.pause(pause)
        {
            return self.finish_guided(Err(e));
        }
        if let Work::Watch(play) = &mut g.work
            && !pause
        {
            play.recheck()
        }
        g.paused = pause;
        self.phase = None;
        self.task_activity = if pause {
            "已暂停后续步骤 · 已提交操作可能仍在完成"
        } else {
            "继续执行 · 重新核对现场"
        }
        .into();
        self.add(if pause { "已暂停" } else { "继续任务" }, &self.task_activity);
        set(self.status, &self.task_activity)
    }
    pub(super) unsafe fn cancel_guided(&mut self) {
        if let Some(Guided {
            work: Work::Watch(_), ..
        }) = self.guided.take()
            && let Some(player) = self.player.take()
        {
            player.close();
        }
    }
    unsafe fn finish_guided(&mut self, result: Result<String, String>) {
        let unchecked = matches!(self.guided.as_ref().map(|g| &g.work), Some(Work::Watch(play)) if play.sent());
        self.guided = None;
        self.phase = None;
        if unchecked && let Err(reason) = &result {
            self.complete_agent(Ok(crate::harness::TaskAnswer {
                outcome: crate::desktop::outcome::TaskOutcome::NeedsReview,
                text: format!("{reason}。已请求播放或定位，请核对播放器。"),
                source: None,
            }));
            return;
        }
        self.complete(result);
    }
    pub(super) unsafe fn guided_tick(&mut self) {
        if self.guided.is_none() {
            if self.player.as_ref().is_some_and(|p| !p.visible()) {
                self.player = None;
            }
            return;
        }
        let g = self.guided.as_mut().unwrap();
        if g.tick.elapsed().as_millis() < 160 {
            return;
        }
        if g.paused {
            g.tick = Instant::now();
            if let Work::Terminal(run) = &g.work
                && let Err(reason) = run.renew()
            {
                self.finish_guided(Err(reason));
            }
            return;
        }
        let Some(job) = &self.job else {
            self.guided = None;
            return;
        };
        if job.cancel.check_write().is_err() {
            return;
        }
        g.tick = Instant::now();
        let (step, status, out, labels) = match &mut g.work {
            Work::Review(_) => return,
            Work::Wallpaper(download) => match download.poll() {
                Ok((i, out)) => (
                    i,
                    [
                        "正在读取壁纸分类",
                        "正在检查原图链接",
                        "正在下载并核对图片",
                        "已核对本地文件",
                    ][i],
                    out,
                    &["已找到横屏候选图", "已核对原图链接", "已核对 4K 尺寸与本地文件"][..],
                ),
                Err(e) => return self.finish_guided(Err(e)),
            },
            Work::Terminal(run) if run.task == terminal::Task::ListHome => match run.poll() {
                Ok((i, out)) => (
                    i,
                    ["等待终端打开", "正在列出家目录", "已核对条目数"][i],
                    out,
                    &["终端已启动", "已核对条目数和退出码"][..],
                ),
                Err(e) => return self.finish_guided(Err(e)),
            },
            Work::Terminal(run) => match run.poll() {
                Ok((i, out)) => (
                    i,
                    ["等待终端写入源码", "正在编译", "正在执行程序", "正在核对输出"][i],
                    out,
                    &["已读回源码", "编译通过 · 退出码 0", "退出码 0 · 输出匹配"][..],
                ),
                Err(e) => return self.finish_guided(Err(e)),
            },
            Work::Watch(play) => {
                let Some(player) = &mut self.player else {
                    return self.finish_guided(Err("播放窗口已关闭".into()));
                };
                match play.poll(player) {
                    Ok(out) => (
                        play.step,
                        play.status,
                        out,
                        &["已选中普通视频", "已找到当前播放器", "已确认播放时间递增，开始定位"][..],
                    ),
                    Err(e) => return self.finish_guided(Err(e)),
                }
            }
        };
        let task = job.task_id.get();
        let previous = g.step;
        g.step = step;
        if self.phase.is_none_or(|(title, _)| title != status) {
            self.phase = Some((status, Instant::now()));
            self.task_activity = status.into();
        }
        for label in labels.iter().take(step).skip(previous) {
            self.session.journal().record(
                Some(task),
                Fact::VerifiedResult {
                    text: label.to_string(),
                },
            );
            self.add("进度", label);
        }
        if step != previous || out.is_some() {
            self.session
                .journal()
                .record(Some(task), Fact::Verification { pending: out.is_none() });
            self.persist_session_context();
        }
        if let Some(out) = out {
            self.finish_guided(Ok(out))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_supported_tasks_start() {
        assert_eq!(
            goal("打开终端，输入指令看一下家目录下有哪些文件", false),
            Some(Goal::ListHome)
        );
        for request in [
            "不要打开终端列出家目录下的文件",
            "打开终端查看家目录下的文件并删除",
            "打开终端列出家目录下的文件;pwd",
        ] {
            assert_eq!(goal(request, false), None);
        }
        assert_eq!(
            goal("用内置播放器打开油管随便播放一个视频", false),
            Some(Goal::Video(Site::Youtube, None))
        );
        assert_eq!(
            goal("用内置播放器打开 YouTube 随便播放一个视频，进度条拉到 01:30", false),
            Some(Goal::Video(Site::Youtube, Some(Seek::Seconds(90))))
        );
        assert_eq!(
            goal("在终端中写个helloworld并编译运行", false),
            Some(Goal::Hello(Language::C))
        );
        for words in [
            "打开浏览器、打开哔哩哔哩哔，随便播放一个视频",
            "打开浏览器，然后打开哔哩哔哩，随便播放一个视频",
            "请帮我用浏览器打开B站，随便播放一个视频",
            "打开哔哩哔哩网页，随便播放一个视频",
            "打开 B 站随便放个视频",
            "bilibili 随机播放视频",
        ] {
            assert_eq!(goal(words, false), None);
            assert_eq!(goal(words, true), None);
        }
        assert_eq!(
            goal("用内置播放器打开B站随便放个视频", false),
            Some(Goal::Video(Site::Bilibili, None))
        );
        for text in [
            "打开油管随便播放一个视频",
            "不用内置播放器，打开B站随便播放一个视频",
            "用Edge打开哔哩哔哩，随便播放一个视频",
            "打开默认浏览器，打开哔哩哔哩，随便播放一个视频",
            "在当前标签页打开B站随便播放一个视频",
            "不要在B站随便播放一个视频",
            "打开B站直播随便播放一个视频",
            "不要在终端运行helloworld",
            "打开油管播放一个视频然后打开终端",
            "打开油管播放指定的一个视频",
            "打开油管播放一个视频，进度条拉到",
            "怎么打开油管随便播放一个视频",
            "进度条拉到一分钟",
            "终端写个 Rust hello world 然后运行",
        ] {
            assert_eq!(goal(text, false), None);
        }
        assert_eq!(goal("进度条拉到两分十秒", true), Some(Goal::Seek(Seek::Seconds(130))));
    }
}
