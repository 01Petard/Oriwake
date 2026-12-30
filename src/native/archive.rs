// [INPUT]: history::Store和会话快照。
// [OUTPUT]: 恢复历史和未完成任务提示，禁止自动重放。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use crate::conversation::history::{Item, Record, Row, Store};
use island::*;
use std::path::PathBuf;
const PAGE: usize = 5;
pub(super) struct Archive {
    db: RefCell<Option<Store>>,
    pub view: Obj,
    pub visible: bool,
    field: Obj,
    tip: Obj,
    rows: Vec<(Obj, Obj, Obj, Obj)>,
    actions: Obj,
    pin: Obj,
    delete: Obj,
    files: Obj,
    prev: Obj,
    next: Obj,
    list: Vec<Row>,
    offset: usize,
    editing: Option<i64>,
    confirm: bool,
    query: String,
}
impl Archive {
    pub unsafe fn build(chat: Obj, d: Obj) -> Self {
        icon(
            chat,
            d,
            "历史对话",
            50,
            rect(292., 413., 36., 36.),
            "clock.arrow.circlepath",
        );
        let view = group(chat, rect(0., 0., WIDTH, CHAT));
        card(view, rect(0., 0., WIDTH, CHAT), paper(), 25., true);
        label(view, "历史对话", rect(24., 410., 180., 30.), 17., true);
        flat(view, d, "临时对话", 54, rect(272., 407., 88., 34.));
        flat(view, d, "新对话", 9, rect(364., 407., 88., 34.));
        icon(view, d, "返回对话", 51, rect(469., 407., 36., 34.), "xmark");
        card(view, rect(23., 355., 490., 40.), wash(), 12., false);
        let field = plain(
            view,
            "搜索或重命名",
            "搜索标题和消息…",
            rect(36., 362., 462., 24.),
            false,
        );
        let mut rows = Vec::new();
        for i in 0..PAGE {
            let y = 298. - i as f64 * 51.;
            let b = flat(view, d, "", 60 + i as isize, rect(22., y + 14., 328., 28.));
            let _: () = msg_send![b,setAlignment:0isize];
            let cell: Obj = msg_send![b, cell];
            let _: () = msg_send![cell,setLineBreakMode:4isize];
            let time = label(view, "", rect(355., y + 8., 113., 22.), 11., false);
            let more = icon(
                view,
                d,
                "管理对话",
                70 + i as isize,
                rect(474., y + 2., 36., 36.),
                "ellipsis",
            );
            let detail = label(view, "", rect(21., y - 2., 330., 18.), 11., false);
            let _: () = msg_send![detail,setLineBreakMode:4usize];
            rows.push((b, time, more, detail));
        }
        let tip = label(view, "", rect(24., 32., 336., 30.), 12., false);
        let prev = icon(view, d, "上一页", 52, rect(414., 30., 38., 36.), "chevron.left");
        let next = icon(view, d, "下一页", 53, rect(472., 30., 38., 36.), "chevron.right");
        let actions = group(view, rect(22., 105., 490., 235.));
        label(
            actions,
            "编辑上方标题后点击保存名称",
            rect(4., 193., 474., 26.),
            13.,
            false,
        );
        pill(actions, d, "保存名称", 55, rect(2., 139., 110., 36.), true);
        let pin = pill(actions, d, "置顶", 56, rect(121., 139., 98., 36.), false);
        pill(actions, d, "导出 Markdown", 57, rect(228., 139., 146., 36.), false);
        let delete = pill(actions, d, "删除", 58, rect(383., 139., 104., 36.), false);
        let files = pill(actions, d, "在访达中显示成果文件", 59, rect(2., 80., 219., 36.), false);
        flat(actions, d, "返回列表", 75, rect(0., 14., 94., 36.));
        hide(view, true);
        Self {
            db: RefCell::new(None),
            view,
            visible: false,
            field,
            tip,
            rows,
            actions,
            pin,
            delete,
            files,
            prev,
            next,
            list: vec![],
            offset: 0,
            editing: None,
            confirm: false,
            query: String::new(),
        }
    }
    fn store<T>(&self, f: impl FnOnce(&mut Store) -> Result<T, String>) -> Result<T, String> {
        let mut db = self.db.borrow_mut();
        f(db.as_mut().ok_or("本地历史不可用，当前对话仅在内存中保留")?)
    }
    pub(super) fn close_db(&self) {
        self.db.replace(None);
    }
    pub unsafe fn close(&mut self) {
        self.visible = false;
        hide(self.view, true);
    }
    pub unsafe fn tick(&mut self) {
        if self.visible && self.editing.is_none() && text(self.field) != self.query {
            self.query = text(self.field);
            self.offset = 0;
            if let Err(e) = self.paint() {
                set(self.tip, &e)
            }
        }
    }
    unsafe fn paint(&mut self) -> Result<(), String> {
        self.editing = None;
        self.confirm = false;
        hide(self.actions, true);
        if text(self.field) != self.query {
            set(self.field, &self.query);
        }
        self.list = self.store(|s| s.list(&self.query))?;
        let total = self.list.len();
        self.offset = self.offset.min(total.saturating_sub(1) / PAGE * PAGE);
        for (i, &(b, t, m, detail)) in self.rows.iter().enumerate() {
            let row = self.list.get(self.offset + i);
            for v in [b, t, m, detail] {
                hide(v, row.is_none());
            }
            if let Some(row) = row {
                let title = format!("{}{}", if row.pinned { "★  " } else { "" }, row.title);
                let _: () = msg_send![b,setTitle:&*ns(&title)];
                let _: () = msg_send![b,setToolTip:&*ns(&row.title)];
                let _: () = msg_send![b,setAccessibilityLabel:&*ns(&title)];
                set(t, &row.time);
                set(detail, &row.detail);
            }
        }
        hide(self.prev, self.offset == 0);
        hide(self.next, self.offset + PAGE >= total);
        set(self.tip, &format!("本机 · 当前接口 · {total} 条对话"));
        Ok(())
    }
    unsafe fn edit(&mut self, index: usize) -> Result<(), String> {
        let Some(row) = self.list.get(self.offset + index) else {
            return Ok(());
        };
        let record = self.store(|s| s.read(row.id))?;
        self.editing = Some(row.id);
        self.confirm = false;
        for &(b, t, m, detail) in &self.rows {
            for v in [b, t, m, detail] {
                hide(v, true)
            }
        }
        hide(self.prev, true);
        hide(self.next, true);
        hide(self.actions, false);
        set(self.field, &row.title);
        let _: () = msg_send![self.pin,setTitle:&*ns(if row.pinned{"取消置顶"}else{"置顶"})];
        let _: () = msg_send![self.delete,setTitle:&*ns("删除")];
        hide(
            msg_send![self.files, superview],
            !record.items.iter().any(|i| matches!(i, Item::File(_))),
        );
        set(self.tip, "删除对话不会删除已生成的文件");
        Ok(())
    }
}
impl App {
    pub(super) unsafe fn init_archive(&mut self) -> Result<(), String> {
        let db =
            if cli_args().iter().skip(1).any(|a| {
                a.starts_with("--check-") || matches!(a.as_str(), "--smoke" | "--bench" | "--settings-preview")
            }) {
                Store::memory()?
            } else {
                let home = std::env::var_os("HOME").ok_or("未找到主目录")?;
                Store::open(&PathBuf::from(home).join("Library/Application Support/WaLi-Skydive/wali.db"))?
            };
        self.archive.db.replace(Some(db));
        self.restore_archive()
    }
    pub(super) unsafe fn restore_archive(&mut self) -> Result<(), String> {
        let id = self.archive.store(|db| {
            db.scope(self.profile.url.as_str())?;
            Ok(db.current)
        })?;
        if let Some(id) = id {
            self.load_chat(id)?;
        }
        Ok(())
    }
    pub(super) unsafe fn persist_session_context_result(&self) -> Result<(), String> {
        if self.demo.active || self.headless {
            return Ok(());
        }
        let context = self.session.checkpoint();
        self.archive.store(|store| store.checkpoint(&context))
    }
    pub(super) unsafe fn persist_session_context(&self) {
        if let Err(error) = self.persist_session_context_result() {
            set(self.status, &error);
        }
    }
    pub(super) unsafe fn remember_item(&self, item: Item) {
        if self.demo.active || self.headless {
            return;
        }
        let context = self.session.checkpoint();
        if let Err(e) = self.archive.store(|s| s.append(&item, &context)) {
            set(self.status, &e)
        }
    }
    pub(super) unsafe fn reset_chat(&mut self) {
        self.session.reset();
        self.last_action = None;
        self.last_search = None;
        self.last_utterance = None;
        self.unmatched_app = None;
        self.last_label = None;
        self.run_prompt = 0;
        self.run_completion = 0;
        self.clear_log();
        set(self.entry, "");
        self.archive.close();
        let _: Bool = msg_send![self.w,makeFirstResponder:self.entry];
    }
    unsafe fn load_chat(&mut self, id: i64) -> Result<(), String> {
        let record = self.archive.store(|db| db.read(id))?;
        self.stop();
        self.archive.store(|db| db.select(Some(id)))?;
        self.reset_chat();
        self.session.restore_checkpoint(&record.context)?;
        let mut transcript = self.transcript.borrow_mut();
        transcript.replaying = true;
        let mut pending = false;
        for item in &record.items {
            match item {
                Item::Line(who, msg) => {
                    pending = crate::desktop::outcome::TaskOutcome::from_label(who).is_none() && who != "已停止";
                    if who == "智能体 · 调用"
                        && let Some(query) = crate::services::research::logged_query(msg)
                    {
                        self.last_search = Some(query);
                    }
                    self.fragment(&format!("{who}\n"), true);
                    self.append(&format!("{msg}\n\n"));
                    transcript.push(who, msg);
                }
                Item::Usage(model, p, c, secs) => {
                    pending = false;
                    transcript.finish_answer(model, *p, *c, *secs)
                }
                Item::Interrupted => {
                    pending = false;
                    transcript.end_activity()
                }
                Item::File(_) => {}
            }
        }
        if pending {
            transcript.end_activity();
        } else {
            transcript.finish_replayed_activity();
        }
        let journal = self.session.journal();
        let unfinished = journal
            .largest_task_id()
            .and_then(|id| journal.task(id))
            .filter(|state| !state.ended && !state.goal.is_empty());
        if let Some(state) = &unfinished {
            let goal = state.goal.chars().take(240).collect::<String>();
            let last = state
                .verified
                .last()
                .map(|s| s.chars().take(140).collect::<String>())
                .unwrap_or_else(|| "还没有已核实的结果".into());
            let guard = if state.in_flight || state.pending {
                "上次操作的结果未知，请先检查现场。"
            } else {
                "请先核对现场。"
            };
            transcript.push(
                "Oriwake",
                &format!(
                    "**上次任务尚未完成**\n\n{goal}\n\n上次进度 · {last}\n\n{guard} 确认继续时，请重新提交剩余目标。"
                ),
            );
        }
        transcript.finish_replay();
        drop(transcript);
        set(
            self.status,
            if unfinished.is_some() {
                "有未完成任务 · 未自动执行"
            } else {
                "已恢复对话 · 不会自动执行历史操作"
            },
        );
        self.refresh_surface();
        Ok(())
    }
    pub(super) unsafe fn history_action(&mut self, tag: isize) -> Result<(), String> {
        match tag {
            9 | 54 => {
                self.stop();
                self.archive.store(|s| {
                    s.select(None)?;
                    s.temporary = tag == 54;
                    Ok(())
                })?;
                self.reset_chat();
                set(
                    self.status,
                    if tag == 54 {
                        "临时对话 · 不保存到本机历史"
                    } else {
                        "新对话"
                    },
                );
                self.refresh_surface();
            }
            50 => {
                if self.demo.active
                    || self.job.is_some()
                    || self.session.busy
                    || self.mic_on
                    || self.access.visible
                    || self.suspended.is_some()
                    || self.session.has_queued()
                {
                    return Err("请先结束任务、听写或练习，再查看历史".into());
                }
                self.archive.offset = 0;
                self.archive.query.clear();
                self.archive.paint()?;
                self.archive.visible = true;
                hide(self.archive.view, false);
                let _: Bool = msg_send![self.w,makeFirstResponder:self.archive.field];
            }
            51 => {
                self.archive.close();
                let _: Bool = msg_send![self.w,makeFirstResponder:self.entry];
            }
            52 | 53 => {
                self.archive.offset = if tag == 52 {
                    self.archive.offset.saturating_sub(PAGE)
                } else {
                    self.archive.offset + PAGE
                };
                self.archive.paint()?;
            }
            60..=64 => {
                if let Some(row) = self.archive.list.get(self.archive.offset + (tag - 60) as usize) {
                    self.load_chat(row.id)?
                }
            }
            70..=74 => self.archive.edit((tag - 70) as usize)?,
            75 => self.archive.paint()?,
            _ => {
                let Some(id) = self.archive.editing else {
                    return Ok(());
                };
                match tag {
                    55 => self.archive.store(|db| db.rename(id, &text(self.archive.field)))?,
                    56 => self.archive.store(|db| db.pin(id))?,
                    58 => {
                        if !self.archive.confirm {
                            self.archive.confirm = true;
                            let _: () = msg_send![self.archive.delete,setTitle:&*ns("确认删除")];
                            return Ok(());
                        }
                        let active = self.archive.store(|db| {
                            let current = db.current == Some(id);
                            db.delete(id)?;
                            Ok(current)
                        })?;
                        if active {
                            self.reset_chat();
                            set(self.status, "已删除对话");
                            return Ok(());
                        }
                    }
                    57 | 59 => {
                        let record = self.archive.store(|db| db.read(id))?;
                        let files = if tag == 57 {
                            vec![export_chat(&record)?]
                        } else {
                            existing_files(&record)
                        };
                        if files.is_empty() {
                            return Err("文件已移动或删除".into());
                        }
                        let urls: Obj = msg_send![class!(NSMutableArray), array];
                        for p in files {
                            let url: Obj = msg_send![class!(NSURL),fileURLWithPath:&*ns(&p.to_string_lossy())];
                            let _: () = msg_send![urls,addObject:url];
                        }
                        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
                        let _: () = msg_send![ws,activateFileViewerSelectingURLs:urls];
                        return Ok(());
                    }
                    _ => return Ok(()),
                }
                self.archive.paint()?;
            }
        }
        Ok(())
    }
    pub(super) unsafe fn history_error(&self, e: &str) {
        set(
            if self.archive.visible {
                self.archive.tip
            } else {
                self.status
            },
            e,
        )
    }
}
fn export_chat(r: &Record) -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("未找到主目录")?;
    write_markdown(r, &PathBuf::from(home).join("Desktop"))
}
fn existing_files(r: &Record) -> Vec<PathBuf> {
    r.items
        .iter()
        .filter_map(|i| match i {
            Item::File(p) if p.is_file() => Some(p.clone()),
            _ => None,
        })
        .collect()
}
fn write_markdown(r: &Record, root: &std::path::Path) -> Result<PathBuf, String> {
    let mut content = format!("# {}\n", r.title);
    for item in &r.items {
        if let Item::Line(role, msg) = item {
            content.push_str(&format!("\n## {role}\n\n{msg}\n"));
        }
    }
    let draft = crate::documents::document::Draft {
        title: "Oriwake 对话".into(),
        content,
        ext: String::new(),
    };
    draft.create_as(root, "md")
}

#[test]
fn export_and_locate_recorded_files() {
    let root = std::env::temp_dir().join(format!("wali-chat-export-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let mut record = Record {
        title: "整理资料".into(),
        context: "private context".into(),
        items: vec![
            Item::Line("你".into(), "生成文档".into()),
            Item::Line("Oriwake".into(), "已生成".into()),
        ],
    };
    let path = write_markdown(&record, &root).unwrap();
    let exported = std::fs::read_to_string(&path).unwrap();
    assert!(exported.contains("## Oriwake") && exported.contains("生成文档") && !exported.contains("private context"));
    record.items.push(Item::File(path.clone()));
    assert_eq!(existing_files(&record), std::slice::from_ref(&path));
    std::fs::remove_file(path).unwrap();
    assert!(existing_files(&record).is_empty());
    std::fs::remove_dir(root).unwrap();
}
