// [INPUT]: 文档路径与AX窗口信息。
// [OUTPUT]: 验证Office文档和编辑器目标。
// [POS]: 由 native/controls/pilot.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(in crate::native) fn office_document_visible(pid: i32, file: &std::path::Path, cancel: &Cancel) -> bool {
    let Ok(path) = file.canonicalize() else {
        return false;
    };
    if !unsafe { ax_ready() } {
        return false;
    }
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && cancel.check().is_ok() {
        let visible = objc2::rc::autoreleasepool(|_| unsafe {
            let Ok((_app, window)) = target(pid) else {
                return false;
            };
            let url = string(window.0, "AXDocument");
            if !url.is_empty() {
                return reqwest::Url::parse(&url)
                    .ok()
                    .and_then(|u| u.to_file_path().ok())
                    .unwrap_or_else(|| std::path::PathBuf::from(url))
                    .canonicalize()
                    .is_ok_and(|p| p == path);
            }
            let title = string(window.0, "AXTitle");
            !title.is_empty() && (file.file_name() == Some(title.as_ref()) || file.file_stem() == Some(title.as_ref()))
        });
        if visible {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

// Only run a non-mutating selection check inside the isolated test document.
pub(in crate::native) unsafe fn verify_editor(pid: i32, file: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if let Ok((app, window)) = target(pid)
            && let Some(url) = string_value(window.0, "AXDocument")
            && reqwest::Url::parse(&url)
                .ok()
                .and_then(|u| u.to_file_path().ok())
                .and_then(|p| p.canonicalize().ok())
                == Some(file.canonicalize().unwrap())
            && let Some(field) = attr(app.0, "AXFocusedUIElement")
            && string_value(field.0, "AXValue").as_deref() == Some(crate::documents::document::SAMPLE)
        {
            println!("TextEdit AXDocument and editor contents match temporary file");
            let token = Cancel::default();
            let lease = token.begin_action().unwrap();
            let mut approved = false;
            let result = drive(
                pid,
                screen_frame().size,
                &token,
                lease,
                Mode::default(),
                &mut |n| {
                    if let Notice::Confirm(_, _, tx, _) = n {
                        assert_eq!(active(), pid);
                        approved = true;
                        tx.send(()).unwrap();
                    }
                },
                |history: &[String],
                 after: Option<video::FrameMark>,
                 _tell: &mut dyn FnMut(Notice),
                 _committed: Option<&Decision>| {
                    if history.is_empty() {
                        assert!(after.is_none());
                        return Ok((Decision::Key { key: "cmd+a".into() }, None));
                    }
                    assert!(after.is_some());
                    assert_eq!(history.len(), 1);
                    assert!(history[0].contains("cmd+a"));
                    let (current_app, current_window) = target(pid).unwrap();
                    assert!(CFEqual(window.0, current_window.0));
                    let current_field = attr(current_app.0, "AXFocusedUIElement").unwrap();
                    assert!(CFEqual(field.0, current_field.0));
                    assert_eq!(
                        string_value(current_field.0, "AXValue").as_deref(),
                        Some(crate::documents::document::SAMPLE)
                    );
                    assert_eq!(
                        string_value(field.0, "AXSelectedText").as_deref(),
                        Some(crate::documents::document::SAMPLE)
                    );
                    Ok((
                        Decision::Done {
                            note: "选区核验通过".into(),
                        },
                        None,
                    ))
                },
            )
            .unwrap();
            token
                .finish_action(lease, crate::desktop::coordinator::ActionOutcome::Succeeded)
                .unwrap();
            assert!(approved && result.message.contains("选区核验通过"));
            println!(
                "Two-round agent fixture: confirmed Cmd+A, re-observed and verified selected text in temporary document"
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(120))
    }
    println!("TextEdit did not expose the exact test document and content, no input sent");
}
