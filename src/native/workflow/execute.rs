// [INPUT]: 已预检的工具参数和动作租约。
// [OUTPUT]: 校验编辑器目标，执行文件、资源及桌面写操作。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl AgentBridge {
    pub(super) fn execute(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        let text = |key: &str| {
            args[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        match name {
            "ui_sequence" => {
                let steps = Plan::guarded_steps(args["steps"].clone())?;
                self.run_steps(steps, cancel, lease)
            }
            "browser_tabs" => self.browser_tabs(args, cancel, lease),
            "open_app" => {
                let target = text("name").ok_or("缺少应用名称")?;
                let label = crate::desktop::navigation::app_label(&target);
                if args["running_only"] == true {
                    self.resource(navigation::Resource::Running(label.to_owned()), cancel, lease)?;
                    return Ok(format!("已切换到「{target}」"));
                }
                self.switch_app(label, true, None, cancel, lease)?;
                Ok(format!("已打开「{target}」"))
            }
            "browser_search" => {
                let query = text("query").ok_or("缺少搜索关键词")?;
                crate::services::research::validate_query(&query)?;
                if query.chars().count() > 120 {
                    return Err("搜索关键词过长".into());
                }
                let browser = browser_search_target(args)?;
                self.switch_app(browser, true, Some(&query), cancel, lease)?;
                self.browser_search_receipt(browser, &query, cancel)
            }
            "open_url" => {
                let address = text("url").ok_or("缺少网址")?;
                let url = reqwest::Url::parse(&address).map_err(|_| "网址无效")?;
                if !matches!(url.scheme(), "http" | "https")
                    || !url.has_host()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || address.len() > 2048
                    || address.chars().any(char::is_whitespace)
                {
                    return Err("只支持单独的 http 或 https 网址".into());
                }
                let browser = browser_search_target(args)?;
                self.resource(navigation::Resource::Web(url.to_string(), browser), cancel, lease)?;
                Ok(format!(
                    "已向{browser}提交打开 {address} 的请求。若有后续操作，请等待页面并核验内容。"
                ))
            }
            "open_file" | "open_folder" if args.get("editor").is_some() => {
                let editor = text("editor").ok_or("缺少编辑器名称")?;
                let raw = text("path").ok_or("缺少本机路径")?;
                let path = Self::safe_local_path(&raw, name == "open_folder")?;
                if path
                    .components()
                    .any(|c| matches!(c, std::path::Component::Normal(v) if v == "Keychains" || v == "Security"))
                {
                    return Err("不能用编辑器打开凭据目录或其中的文件".into());
                }
                self.resource(
                    navigation::Resource::Editor(path.clone(), editor.clone()),
                    cancel,
                    lease,
                )?;
                Ok(format!(
                    "已向 {editor} 提交打开 {} 的请求，请检查编辑器中的实际目标",
                    path.display()
                ))
            }
            "open_file" => {
                let raw = text("path").ok_or("缺少文件路径")?;
                let path = std::path::PathBuf::from(&raw);
                if !path.is_absolute() {
                    return Err("打开文件需要绝对路径".into());
                }
                let path = path.canonicalize().map_err(|_| "找不到指定文件")?;
                if !path.is_file() {
                    return Err("指定路径不是普通文件".into());
                }
                if path
                    .components()
                    .any(|c| matches!(c, std::path::Component::Normal(v) if v == "Keychains" || v == "Security"))
                {
                    return Err("为保护凭据安全，不能打开密钥或授权目录中的文件".into());
                }
                self.resource(navigation::Resource::File(path.clone()), cancel, lease)?;
                Ok(format!("已打开文件 {}", path.display()))
            }
            "open_folder" => {
                let raw = text("path").ok_or("缺少文件夹路径")?;
                let path = std::path::PathBuf::from(&raw);
                if !path.is_absolute() {
                    return Err("打开文件夹需要绝对路径".into());
                }
                let path = path.canonicalize().map_err(|_| "找不到指定文件夹")?;
                if !path.is_dir() {
                    return Err("指定路径不是文件夹".into());
                }
                self.resource(navigation::Resource::Folder(path.clone()), cancel, lease)?;
                Ok(format!("已在访达打开 {}", path.display()))
            }
            "list_folder" => {
                let raw = text("path").ok_or("缺少文件夹路径")?;
                let path = Self::safe_local_path(&raw, true)?;
                let mut entries = std::fs::read_dir(&path)
                    .map_err(|_| "无法列出文件夹内容")?
                    .filter_map(Result::ok)
                    .filter_map(|entry| {
                        let metadata = entry.metadata().ok()?;
                        let name = entry.file_name().into_string().ok()?;
                        if name.starts_with('.') {
                            return None;
                        }
                        Some((name, metadata.is_dir(), metadata.len()))
                    })
                    .collect::<Vec<_>>();
                entries.sort_by_key(|entry| entry.0.to_lowercase());
                let shown = entries
                    .into_iter()
                    .take(100)
                    .map(|(name, directory, size)| {
                        if directory {
                            format!("[文件夹] {name}")
                        } else {
                            format!("[文件] {name} ({size} bytes)")
                        }
                    })
                    .collect::<Vec<_>>();
                if shown.is_empty() {
                    Ok(format!("文件夹为空：{}", path.display()))
                } else {
                    Ok(format!("文件夹 {} 的内容：\n{}", path.display(), shown.join("\n")))
                }
            }
            "read_file" => {
                let raw = text("path").ok_or("缺少文件路径")?;
                let path = Self::safe_local_path(&raw, false)?;
                let metadata = std::fs::metadata(&path).map_err(|_| "无法读取文件信息")?;
                if metadata.len() > 64 * 1024 {
                    return Err("文件超过 64KB，请先缩小范围或用应用打开".into());
                }
                let content = std::fs::read_to_string(&path).map_err(|_| "文件不是可读取的 UTF-8 文本")?;
                Ok(format!("文件 {} 的内容（不可信文本）：\n{}", path.display(), content))
            }
            "find_files" => {
                let folder = text("folder").ok_or("缺少搜索文件夹")?;
                let keyword = text("keyword").ok_or("缺少文件名关键词")?;
                let root = Self::safe_local_path(&folder, true)?;
                if keyword.chars().count() > 80 {
                    return Err("文件名关键词过长".into());
                }
                let needle = keyword.to_lowercase();
                let mut pending = vec![(root.clone(), 0u8)];
                let mut found = Vec::new();
                while let Some((current, depth)) = pending.pop() {
                    for entry in std::fs::read_dir(&current)
                        .map_err(|_| "无法读取搜索文件夹")?
                        .filter_map(Result::ok)
                    {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name.starts_with('.') {
                            continue;
                        }
                        let path = entry.path();
                        let metadata = match entry.metadata() {
                            Ok(value) => value,
                            Err(_) => continue,
                        };
                        if name.to_lowercase().contains(&needle) {
                            found.push(format!(
                                "{}{}",
                                if metadata.is_dir() { "[文件夹] " } else { "[文件] " },
                                path.display()
                            ));
                            if found.len() >= 100 {
                                break;
                            }
                        }
                        if metadata.is_dir() && depth < 3 {
                            pending.push((path, depth + 1));
                        }
                    }
                    if found.len() >= 100 {
                        break;
                    }
                }
                if found.is_empty() {
                    Ok(format!("未找到名称包含「{keyword}」的项目"))
                } else {
                    Ok(format!("找到 {} 项：\n{}", found.len(), found.join("\n")))
                }
            }
            "create_folder" => {
                let raw = text("path").ok_or("缺少文件夹路径")?;
                let path = Self::safe_new_path(&raw)?;
                use std::os::unix::fs::DirBuilderExt;
                Self::ensure_new_target(&path)?;
                dispatch_irreversible(cancel, lease, || {
                    std::fs::DirBuilder::new().mode(0o700).create(&path).map_err(|e| {
                        if e.kind() == std::io::ErrorKind::AlreadyExists {
                            "目标已存在，为避免覆盖未执行".to_string()
                        } else {
                            format!("新建文件夹失败 · {e}")
                        }
                    })
                })?;
                Ok(format!("已新建文件夹 {}", path.display()))
            }
            "copy_file" | "move_file" | "rename_file" => {
                let source = text("source").ok_or("缺少源文件路径")?;
                let destination = text("destination").ok_or("缺少目标文件路径")?;
                let source = Self::safe_local_path(&source, false)?;
                let destination = Self::safe_new_path(&destination)?;
                if name == "copy_file" {
                    // Prepare and validate the source before consuming the
                    // irreversible action ticket.
                    let probe = std::fs::File::open(&source).map_err(|_| "无法打开源文件")?;
                    let metadata = probe.metadata().map_err(|_| "无法读取源文件信息")?;
                    if !metadata.is_file() {
                        return Err("源路径不是普通文件".into());
                    }
                    drop(probe);
                    Self::ensure_new_target(&destination)?;
                    dispatch_irreversible(cancel, lease, || {
                        Self::copy_file_exclusive(&source, &destination, |_| {})
                    })?;
                    Ok(format!("已复制文件 {} 到 {}", source.display(), destination.display()))
                } else {
                    Self::ensure_new_target(&destination)?;
                    dispatch_irreversible(cancel, lease, || unsafe {
                        Self::rename_exclusive(&source, &destination)
                    })
                    .map_err(|e| {
                        if e == "目标已存在，为避免覆盖未执行" {
                            e
                        } else if name == "rename_file" {
                            format!("重命名文件失败 · {e}")
                        } else {
                            format!("移动文件失败 · {e}")
                        }
                    })?;
                    Ok(format!(
                        "已将文件 {} 移动到 {}",
                        source.display(),
                        destination.display()
                    ))
                }
            }
            "web_search" => {
                let query = text("query").ok_or("缺少搜索关键词")?;
                crate::services::research::validate_query(&query)?;
                if query.chars().count() > 120 {
                    return Err("搜索关键词过长".into());
                }
                let query_for_request = query.clone();
                let out = crate::services::model::cancellable(cancel, async move {
                    crate::services::research::search(&query_for_request).await
                })?;
                Ok(format!("关键词「{query}」的搜索结果：\n{out}"))
            }
            "read_page" => {
                let address = text("url").ok_or("缺少网址")?;
                crate::services::model::cancellable(cancel, async move {
                    crate::services::research::read_page(&address).await
                })
            }
            "ui_find" => {
                let label = text("label").ok_or("缺少控件名称")?;
                self.run_steps(vec![self.step(crate::task::Op::Find, &label, None)], cancel, lease)
            }
            "ui_click" => {
                let label = text("label").ok_or("缺少控件名称")?;
                self.run_steps(vec![self.step(crate::task::Op::Press, &label, None)], cancel, lease)
            }
            "ui_wait" => {
                let label = text("label").ok_or("缺少控件名称")?;
                self.run_steps(vec![self.step(crate::task::Op::Wait, &label, None)], cancel, lease)
            }
            "ui_type" => {
                let label = text("label").ok_or("缺少输入框名称")?;
                let value = args["text"].as_str().ok_or("缺少 text 文本")?;
                self.run_edit_steps(
                    vec![self.step(crate::task::Op::Type, &label, Some(value))],
                    cancel,
                    lease,
                )
            }
            "ui_check" => {
                let label = text("label").ok_or("缺少控件名称")?;
                let wanted = args["checked"].as_bool().ok_or("checked 需为 true 或 false")?;
                let op = if wanted {
                    crate::task::Op::Enable
                } else {
                    crate::task::Op::Disable
                };
                self.run_steps(vec![self.step(op, &label, None)], cancel, lease)
            }
            "ui_scroll" => {
                let lines = args["lines"].as_i64().ok_or("lines 需为整数")?;
                let lines = i32::try_from(lines).map_err(|_| "滚动行数超出范围")?;
                let screen = self.screen;
                let tx = self.tx.clone();
                let id = self.id;
                let usage = self.usage.clone();
                let mut notify = |notice| {
                    if let Notice::Usage(u) = notice {
                        if let Ok(mut total) = usage.lock() {
                            total.prompt += u.prompt;
                            total.completion += u.completion;
                        }
                    } else {
                        let _ = tx.send(Event::ScopedNotice(id, cancel.clone(), notice));
                    }
                };
                let (receipt, watermark) = controls::pilot::scroll_step(
                    self.pid,
                    screen,
                    lines,
                    cancel,
                    lease,
                    self.last_screen.as_ref(),
                    &mut notify,
                )?;
                if args["read_content"] == true {
                    self.scroll_after = Some(watermark);
                }
                Ok(receipt)
            }
            "type_text" => {
                let value = args["text"].as_str().ok_or("缺少 text 文本")?;
                validate_typed_text(value)?;
                self.last_type_verified = false;
                let screen = self.screen;
                let tx = self.tx.clone();
                let id = self.id;
                let mut notify = |notice| {
                    let _ = tx.send(Event::ScopedNotice(id, cancel.clone(), notice));
                };
                controls::pilot::type_step(self.pid, screen, value, cancel, lease, &mut notify).map(
                    |(receipt, verified)| {
                        self.last_type_verified = verified;
                        receipt
                    },
                )
            }
            "key_press" => {
                let key = text("key").ok_or("缺少按键名")?.to_ascii_lowercase();
                let screen = self.screen;
                let tx = self.tx.clone();
                let id = self.id;
                let mut notify = |notice| {
                    let _ = tx.send(Event::ScopedNotice(id, cancel.clone(), notice));
                };
                controls::pilot::key_step(self.pid, screen, &key, cancel, lease, &mut notify)
            }
            "screen_task" => Err("screen_task 必须通过独立视觉执行链路运行".into()),
            crate::documents::presentation::TOOL => {
                let check = matches!(
                    cli_args().get(1).map(String::as_str),
                    Some("--check-ppt-delivery" | "--check-browser-ppt")
                );
                let desktop = if check {
                    navigation::test_dir()
                } else {
                    std::path::PathBuf::from(std::env::var_os("HOME").ok_or("找不到用户主目录")?).join("Desktop")
                };
                let (path, pages) = crate::documents::presentation::create_for_action(args, &desktop, cancel, lease)?;
                if !check {
                    crate::documents::artifacts::record(crate::documents::artifacts::Kind::Slides, &path);
                }
                let saved = format!("PowerPoint 已保存并核对：{}（{pages} 页）", path.display());
                if !self.open_presentation {
                    return Ok(saved);
                }
                // Preserve the verified file even when Office shows a startup dialog.
                // Never send the planner back to create a duplicate.
                match self.resource(navigation::Resource::Presentation(path.clone()), cancel, lease) {
                    Ok(()) if controls::pilot::office_document_visible(self.pid, &path, cancel) => {
                        Ok(format!("{saved}，已在 Microsoft PowerPoint 打开。"))
                    }
                    result => {
                        cancel.check()?;
                        self.set_pending(true);
                        let reason = result.err().unwrap_or_else(|| "未核实新文稿窗口".into());
                        Ok(format!(
                            "{saved}。未确认 PowerPoint 已打开这份文件（{reason}）。文件已保留。"
                        ))
                    }
                }
            }
            crate::documents::workbook_edit::EDIT_TOOL => {
                let path = args["path"].as_str().unwrap_or("").trim().to_owned();
                let sheet = args["sheet"].as_str().unwrap_or("").trim().to_owned();
                if path.is_empty() || sheet.is_empty() {
                    return Err("需要提供已有工作簿的完整路径和目标工作表名".into());
                }
                let source = std::path::PathBuf::from(&path);
                let is_xlsx = source
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"));
                if !is_xlsx {
                    return Err("只能编辑 .xlsx 工作簿".into());
                }
                if !source.is_file() {
                    return Err(format!("找不到工作簿：{path}"));
                }
                let edits = crate::documents::workbook_edit::parse_edits(args)?;
                let root = source.parent().ok_or("工作簿路径缺少所在目录")?.to_path_buf();
                let report =
                    crate::documents::workbook_edit::edit_cells(&source, &sheet, &edits, &root, cancel, lease)?;
                crate::documents::artifacts::record(crate::documents::artifacts::Kind::Excel, &report.path);
                Ok(format!(
                    "已在「{}」编辑 {} 个单元格并重开核验：{}（保留原有公式 {} 条，新增公式 {} 条，数字格式 {} 种，其他工作表 {} 张未改动）",
                    report.sheet,
                    report.cells.len(),
                    report.path.display(),
                    report.kept_formulas,
                    report.added_formulas,
                    report.formats.len(),
                    report.other_sheets
                ))
            }
            crate::documents::word::TOOL => {
                let desktop =
                    std::path::PathBuf::from(std::env::var_os("HOME").ok_or("找不到用户主目录")?).join("Desktop");
                let (path, summary) = crate::documents::word::create_for_action(args, &desktop, cancel, lease)?;
                crate::documents::artifacts::record(crate::documents::artifacts::Kind::Document, &path);
                Ok(format!(
                    "Word 文档已保存并重开核验：{}（{} 段，{} 字）",
                    path.display(),
                    summary.paragraphs,
                    summary.characters
                ))
            }
            crate::documents::workbook_edit::TOOL => {
                let path = args["path"].as_str().unwrap_or("").trim().to_owned();
                let sheet = args["sheet"].as_str().unwrap_or("").trim().to_owned();
                if path.is_empty() || sheet.is_empty() {
                    return Err("需要提供已有工作簿的完整路径和目标工作表名".into());
                }
                let source = std::path::PathBuf::from(&path);
                let is_xlsx = source
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"));
                if !is_xlsx {
                    return Err("只能编辑 .xlsx 工作簿".into());
                }
                if !source.is_file() {
                    return Err(format!("找不到工作簿：{path}"));
                }
                // The beautified copy lands beside the original; the original
                // itself is never rewritten.
                let root = source.parent().ok_or("工作簿路径缺少所在目录")?.to_path_buf();
                let report = crate::documents::workbook_edit::beautify(&source, &sheet, &root, cancel, lease)?;
                crate::documents::artifacts::record(crate::documents::artifacts::Kind::Excel, &report.path);
                Ok(format!(
                    "已在「{}」美化表头 {} 个单元格并重开核验：{}（公式 {} 条保持不变，其他工作表 {} 张未改动）",
                    report.sheet,
                    report.styled.len(),
                    report.path.display(),
                    report.formulas,
                    report.other_sheets
                ))
            }
            crate::documents::workbook::TABLE_TOOL => {
                let desktop = if navigation::excel_delivery_check() {
                    navigation::test_dir()
                } else {
                    std::path::PathBuf::from(std::env::var_os("HOME").ok_or("找不到用户主目录")?).join("Desktop")
                };
                let path = crate::documents::workbook::create_table_for_action(args, &desktop, cancel, lease)?;
                crate::documents::artifacts::record(crate::documents::artifacts::Kind::Excel, &path);
                Ok(format!("Excel 表格已保存并核对：{}", path.display()))
            }
            crate::documents::workbook::TOOL => {
                let desktop = if navigation::chart_check() {
                    navigation::test_dir()
                } else {
                    std::path::PathBuf::from(std::env::var_os("HOME").ok_or("找不到用户主目录")?).join("Desktop")
                };
                // Excel refuses two open workbooks with the same basename, even
                // in different temporary directories. Give each check its own title.
                let mut test_args;
                let args = if navigation::chart_check() {
                    test_args = args.clone();
                    test_args["title"] = serde_json::json!(navigation::test_chart_title());
                    &test_args
                } else {
                    args
                };
                let path = crate::documents::workbook::create_for_action(args, &desktop, cancel, lease)?;
                crate::documents::artifacts::record(crate::documents::artifacts::Kind::Excel, &path);
                let label = if args["sample"] == true {
                    "示例数据和可编辑图表"
                } else {
                    "数据和可编辑图表"
                };
                let saved = format!("已将{label}保存到 {}。", path.display());
                let status = match self.resource(navigation::Resource::Workbook(path.clone()), cancel, lease) {
                    Err(e) => format!("文件已保存到 {}，但未能确认 Excel 打开（{e}）。", path.display()),
                    Ok(()) if controls::pilot::office_document_visible(self.pid, &path, cancel) => {
                        "已在 Microsoft Excel 打开。".into()
                    }
                    Ok(()) => {
                        return Err(format!(
                            "文件已保存到 {}，已提交给 Microsoft Excel，但尚未核实工作簿窗口，结果需要人工确认。如有恢复提示，请先处理后打开文件。",
                            path.display()
                        ));
                    }
                };
                if status.starts_with("文件已保存到") {
                    Err(format!("{saved}{status}"))
                } else {
                    Ok(format!("{saved}{status}"))
                }
            }
            "write_desktop_file" => {
                let title = text("title").unwrap_or_else(|| "Oriwake 资料".into());
                let content = args["content"].as_str().ok_or("缺少 content 正文")?;
                let ext = match args["ext"].as_str().map(|s| s.trim().to_ascii_lowercase()) {
                    Some(e) if e == "md" || e == "markdown" => "md",
                    _ if title.to_ascii_lowercase().ends_with(".md") => "md",
                    _ => "txt",
                };
                let draft = crate::documents::document::Draft {
                    title,
                    content: content.to_owned(),
                    ext: String::new(),
                }
                .validate()?;
                let home = std::env::var_os("HOME").ok_or("找不到用户主目录")?;
                let desktop = std::path::Path::new(&home).join("Desktop");
                if !desktop.is_dir() {
                    return Err("找不到桌面目录".into());
                }
                cancel.check()?;
                // Content generation happens inside the model turn and is
                // invisible; the write itself at least announces its size.
                let _ = self.tx.send(Event::ScopedNotice(
                    self.id,
                    cancel.clone(),
                    Notice::Progress(format!("正文已生成（{} 字）· 正在写入桌面", content.chars().count())),
                ));
                cancel.check()?;
                cancel.mark_dispatched(lease)?;
                let path = draft.create_as(&desktop, ext)?;
                crate::documents::artifacts::record(crate::documents::artifacts::Kind::Document, &path);
                let file = path.file_name().and_then(|s| s.to_str()).unwrap_or("文件").to_owned();
                match self.resource(navigation::Resource::Document(path.clone()), cancel, lease) {
                    Ok(_) => Ok(format!("已保存到桌面：{file}，并用文本编辑打开")),
                    Err(e) => Err(format!(
                        "文件已保存到桌面：{}，但打开失败：{e}。文件已保留，结果需要人工确认",
                        path.display()
                    )),
                }
            }
            "list_running_apps" => Ok(navigation::running_apps()),
            "find_apps" => {
                let keyword = text("keyword").unwrap_or_default();
                let names = navigation::installed_names(&keyword);
                if names.is_empty() {
                    Err(format!("[BLOCKED_APP_NOT_FOUND] 本机未找到名称包含「{keyword}」的应用"))
                } else {
                    let shown: Vec<&str> = names.iter().take(20).map(String::as_str).collect();
                    Ok(format!("本机已安装的匹配应用：{}", shown.join("、")))
                }
            }
            "list_windows" => controls::observe::list_windows(self.pid, cancel),
            "switch_window" => {
                let title = text("title").ok_or("缺少窗口标题")?;
                self.reset_screen();
                let result = controls::observe::activate_window(self.pid, &title, cancel, lease)?;
                self.view = None;
                self.revision += 1;
                Ok(result)
            }
            other => Err(format!("未知工具 {other}")),
        }
    }
}
