// [INPUT]: 屏幕内容与文件路径。
// [OUTPUT]: 滚动读回并约束文件独占操作。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl AgentBridge {
    pub(super) fn scroll_read(
        &mut self,
        args: &serde_json::Value,
        lines: i32,
        pages: u32,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        let content_only = match args.get("content_only") {
            None => self
                .last_screen
                .as_ref()
                .is_some_and(|read| read.requested_content_only()),
            Some(value) => value.as_bool().ok_or("content_only 必须为布尔值，本步未执行")?,
        };
        let initial = u32::from(
            self.last_screen
                .as_ref()
                .is_none_or(|read| read.requested_content_only() != content_only),
        );
        if self.screen_reads + pages + initial > 8 {
            return Err("看屏读取预算不足，本步未执行，请减少读取段数或根据已有资料回答".into());
        }
        self.capture()?;
        if initial != 0 {
            self.reset_screen();
            self.screen_reads += 1;
            let result = self.read_visible(content_only, cancel);
            self.protect_result(result)?;
        }
        if pages == 1 {
            return self.scroll_read_step(args, lines, cancel, lease);
        }
        let mut output = String::new();
        const LIMIT: usize = 5200;
        for page in 1..=pages {
            cancel.check()?;
            let checkpoint = cancel.dispatch_checkpoint();
            let observation = match self.scroll_read_step(args, lines, cancel, lease) {
                Ok(observation) => observation,
                Err(error) if self.record_write_protection(&error).is_some() => {
                    return Err(crate::harness::WRITE_PROTECTION_BLOCK.into());
                }
                Err(e) if !output.is_empty() => {
                    let partial = format!("第 {page} 段停止：{e}\n以下是此前已核实的文字：\n{output}");
                    return if cancel.dispatched_since(checkpoint) {
                        Err(partial)
                    } else {
                        Ok(partial)
                    };
                }
                Err(e) => return Err(e),
            };
            output.push_str(&format!("第 {page} 段：\n"));
            let remaining = LIMIT.saturating_sub(output.chars().count());
            let truncated = observation.chars().count() > remaining;
            output.extend(observation.chars().take(remaining));
            output.push('\n');
            if truncated || output.chars().count() >= LIMIT {
                output.push_str("本次返回已达文字容量，停止进一步滚动；尾部可能截断。\n");
                break;
            }
            if self.stagnant_scroll == Some(lines.signum()) {
                output.push_str("当前方向无文字进展，已停止后续滚动。\n");
                break;
            }
        }
        Ok(output)
    }
    fn scroll_read_step(
        &mut self,
        args: &serde_json::Value,
        lines: i32,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        cancel.check()?;
        let checkpoint = cancel.dispatch_checkpoint();
        let previous = self.last_screen.as_ref().ok_or("需要先读取当前目标窗口")?;
        if !previous.still_current(self.pid, cancel)? {
            self.reset_screen();
            self.view = None;
            self.revision += 1;
            return Err("目标窗口已变化，滚动未提交，请重新读取当前窗口".into());
        }
        if self.stagnant_scroll == Some(lines.signum()) {
            return Err("该方向滚动后文字没有变化，请根据已有内容回答或改用其他方式".into());
        }
        let before = previous.text.clone();
        let content_only = previous.requested_content_only();
        self.screen_reads += 1;
        let previous_pending = self.pending;
        if let Err(e) = self.execute("ui_scroll", args, cancel, lease) {
            self.scroll_after = None;
            self.set_pending(scroll_failure_pending_transition(
                previous_pending,
                cancel.dispatched_since(checkpoint),
            ));
            return Err(e);
        }
        self.set_pending(true);
        let receipt = self.read_visible(content_only, cancel);
        let result = self.protect_result(receipt);
        if result.is_ok() && self.last_screen.as_ref().is_some_and(|read| read.text == before) {
            self.stagnant_scroll = Some(lines.signum());
        }
        result
    }
    pub(super) fn read_visible(&mut self, content_only: bool, cancel: &Cancel) -> Result<String, String> {
        let timing = crate::diagnostics::performance::Span::new("screen_read");
        let previous_pending = self.pending;
        timing.record(
            "begin",
            serde_json::json!({"task_id":self.id,"after_scroll":self.scroll_after.is_some()}),
        );
        // A stream's latest buffer can still belong to the previous app just
        // after a switch. For the first read of a target, force a capture with
        // the current filter before interpreting pixels as that target.
        if self.last_screen.is_none() && self.scroll_after.is_none() {
            controls::pilot::verify_target(self.pid)?;
            let capture = video::current_capture();
            video::Reference::snapshot(capture, cancel)?;
            timing.record("fresh_snapshot", serde_json::json!({}));
        }
        let prefetched = self.prefetch.as_mut().and_then(|job| job.take_ready());
        let mut read = controls::pilot::read_screen(
            self.pid,
            self.screen,
            self.scroll_after,
            self.last_screen.as_ref(),
            content_only,
            prefetched.as_ref(),
            cancel,
        )?;
        // OCR can finish while the application is still rendering the result.
        // If the first fresh frame has identical text, inspect the current
        // frame once more before declaring that scrolling made no progress.
        if self.scroll_after.is_some() && self.last_screen.as_ref().is_some_and(|old| old.text == read.text) {
            let latest =
                controls::pilot::read_screen(self.pid, self.screen, None, Some(&read), content_only, None, cancel)?;
            if !read.same_target(&latest) {
                return Err("滚动核验期间窗口变化，无法确认结果".into());
            }
            read = latest;
            timing.record("late_readback", serde_json::json!({}));
        }
        let changed = self
            .last_screen
            .as_ref()
            .is_none_or(|old| !old.same_target(&read) || old.text != read.text);
        let after_scroll = self.scroll_after.take().is_some();
        if changed {
            self.revision += 1;
            self.stagnant_scroll = None;
        }
        self.set_pending(scroll_pending_after_read(
            previous_pending,
            after_scroll,
            changed,
            !read.text.trim().is_empty(),
        ));
        let content = read.text.clone();
        let source = visible_source(read.requested_content_only(), read.actual_content_only(), read.ax_text);
        self.last_screen = Some(read);
        timing.record(
            "observed",
            serde_json::json!({"changed":changed,"chars":content.chars().count()}),
        );
        let status = if after_scroll && changed {
            "滚动后已读取新画面"
        } else if after_scroll {
            "滚动后文字没有变化，请勿重复滚动"
        } else {
            BROWSER_SEARCH_READ_MARKER
        };
        Ok(format!("{status}\n窗口观察：{source}。\n{content}"))
    }
    pub(super) fn safe_local_path(raw: &str, directory: bool) -> Result<std::path::PathBuf, String> {
        let path = std::path::PathBuf::from(raw);
        if !path.is_absolute() {
            return Err("本机路径必须是绝对路径".into());
        }
        let path = path.canonicalize().map_err(|_| "找不到指定路径")?;
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or("找不到用户主目录")?;
        let blocked = [
            home.join(".ssh"),
            home.join("Library/Keychains"),
            std::path::PathBuf::from("/Library/Keychains"),
            std::path::PathBuf::from("/System"),
            std::path::PathBuf::from("/private/var/db"),
        ];
        if blocked.iter().any(|root| path.starts_with(root)) {
            return Err("为保护凭据和系统数据，不能访问该目录".into());
        }
        let metadata = std::fs::metadata(&path).map_err(|_| "无法读取路径信息")?;
        if directory && !metadata.is_dir() {
            return Err("指定路径不是文件夹".into());
        }
        if !directory && !metadata.is_file() {
            return Err("指定路径不是普通文件".into());
        }
        Ok(path)
    }

    pub(super) fn safe_new_path(raw: &str) -> Result<std::path::PathBuf, String> {
        let path = std::path::PathBuf::from(raw);
        if !path.is_absolute() {
            return Err("本机路径必须是绝对路径".into());
        }
        let parent = path.parent().ok_or("目标路径没有父文件夹")?;
        let parent = Self::safe_local_path(parent.to_string_lossy().as_ref(), true)?;
        let name = path.file_name().ok_or("目标路径缺少文件名")?;
        if name.to_string_lossy().is_empty()
            || name.to_string_lossy().starts_with('.')
            || name.to_string_lossy().chars().any(char::is_control)
        {
            return Err("目标文件名无效".into());
        }
        let target = parent.join(name);
        // The actual create/link operation below owns the no-overwrite
        // decision atomically, including races with another writer.
        Ok(target)
    }

    pub(super) fn ensure_new_target(path: &std::path::Path) -> Result<(), String> {
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Ok(_) => Err("目标已存在，为避免覆盖未执行".into()),
            Err(error) => Err(format!("无法检查目标路径 · {error}")),
        }
    }

    pub(super) fn copy_file_exclusive(
        source: &std::path::Path,
        destination: &std::path::Path,
        after_write: impl FnOnce(&std::path::Path),
    ) -> Result<(), String> {
        use std::io::{Read, Seek};
        use std::os::unix::fs::OpenOptionsExt;

        let mut input = std::fs::File::open(source).map_err(|_| "无法打开源文件")?;
        let expected_len = input.metadata().map_err(|_| "无法读取源文件信息")?.len();
        let mut output = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(destination)
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    "目标已存在，为避免覆盖未执行".to_string()
                } else {
                    format!("无法创建目标文件 · {e}")
                }
            })?;
        let copied = std::io::copy(&mut input, &mut output)
            .map_err(|e| format!("{} 已创建，写入或核对失败 · {e}", destination.display()))?;
        output
            .sync_all()
            .map_err(|e| format!("{} 已创建，写入或核对失败 · {e}", destination.display()))?;
        drop(output);
        // The test hook runs after the target exists and is durable. Any
        // verification failure below deliberately leaves that file in place.
        after_write(destination);
        if copied != expected_len {
            return Err(format!(
                "{} 已创建，但长度与源文件不一致（{} != {}）",
                destination.display(),
                copied,
                expected_len
            ));
        }
        input.rewind().map_err(|e| format!("无法回读源文件核对 · {e}"))?;
        let mut source_bytes = Vec::with_capacity(expected_len as usize);
        let mut target_bytes = Vec::with_capacity(expected_len as usize);
        input
            .read_to_end(&mut source_bytes)
            .map_err(|e| format!("无法回读源文件核对 · {e}"))?;
        std::fs::File::open(destination)
            .and_then(|mut target| target.read_to_end(&mut target_bytes))
            .map_err(|e| format!("{} 已创建，无法回读核对 · {e}", destination.display()))?;
        if source_bytes.len() as u64 != expected_len || source_bytes != target_bytes {
            return Err(format!("{} 内容未通过核对，请检查文件", destination.display()));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) unsafe fn rename_exclusive(
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> Result<(), String> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        const RENAME_EXCL: u32 = 0x0000_0004;
        #[link(name = "System")]
        unsafe extern "C" {
            fn renamex_np(old: *const i8, new: *const i8, flags: u32) -> i32;
        }
        let old = CString::new(source.as_os_str().as_bytes()).map_err(|_| "源路径包含无效字符".to_string())?;
        let new = CString::new(destination.as_os_str().as_bytes()).map_err(|_| "目标路径包含无效字符".to_string())?;
        if unsafe { renamex_np(old.as_ptr(), new.as_ptr(), RENAME_EXCL) } == 0 {
            Ok(())
        } else {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                Err("目标已存在，为避免覆盖未执行".into())
            } else {
                Err(format!("独占重命名失败 · {error}"))
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) unsafe fn rename_exclusive(
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> Result<(), String> {
        let _ = (source, destination);
        Err("当前平台不支持原子独占重命名".into())
    }
}
