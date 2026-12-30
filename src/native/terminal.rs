// [INPUT]: 固定的家目录查询或用户确认的编译示例。
// [OUTPUT]: 独立终端会话、目录计数或编译运行回执。
// [POS]: 由 guided.rs 调度，不把用户文本或文件名拼进命令。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    process::Command,
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Language {
    C,
    Cpp,
}
impl Language {
    fn recipe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::C => (
                "main.c",
                "clang",
                "#include <stdio.h>\nint main(void) { puts(\"Hello, World!\"); return 0; }\n",
            ),
            Self::Cpp => (
                "main.cpp",
                "clang++",
                "#include <iostream>\nint main() { std::cout << \"Hello, World!\" << std::endl; }\n",
            ),
        }
    }
    pub(super) fn preview(self) -> String {
        let (file, compiler, src) = self.recipe();
        format!(
            "在独立终端的临时目录中写入 {file}。\n\n```c\n{src}```\n\n`/usr/bin/{compiler} {file} -o hello && ./hello`\n\n确认后保留源码和编译产物。"
        )
    }
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Task {
    ListHome,
    Compile(Language),
}
impl Task {
    fn script(self) -> &'static str {
        match self {
            Self::ListHome => "ListHome.command",
            Self::Compile(_) => "Hello.command",
        }
    }
}
pub(super) struct Run {
    dir: PathBuf,
    pub(super) task: Task,
    started: Instant,
    finished: bool,
    paused: Option<Instant>,
}
impl Drop for Run {
    fn drop(&mut self) {
        if !self.finished {
            let _ = fs::write(self.dir.join("cancel"), b"");
        }
    }
}
impl Run {
    pub(super) fn launch(task: Task) -> Result<Self, String> {
        if matches!(task, Task::Compile(_))
            && !Command::new("/usr/bin/xcode-select")
                .arg("-p")
                .output()
                .is_ok_and(|v| v.status.success())
        {
            return Err("未找到 Xcode 命令行工具，未执行编译。".into());
        }
        let mut run = Self::prepare(task).map_err(|e| format!("无法创建独立工作目录 · {e}"))?;
        let status = Command::new("/usr/bin/open")
            .args(["-a", "Terminal"])
            .arg(run.dir.join(task.script()))
            .spawn()
            .map_err(|e| format!("终端无法启动 · {e}"))?;
        std::thread::spawn(move || {
            let mut child = status;
            let _ = child.wait();
        });
        run.started = Instant::now();
        Ok(run)
    }
    fn prepare(task: Task) -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let kind = if task == Task::ListHome { "list" } else { "hello" };
        let dir = std::env::temp_dir().join(format!("Oriwake-{kind}-{}-{unique}-{sequence}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let path = dir.join(task.script());
        // 由同一终端进程写状态文件。授权一次有效，迟到启动和重复打开均不得重跑。
        let header = r#"#!/bin/zsh -f
set -u
cd -- "${0:A:h}" || exit 1
umask 077
export PATH=/usr/bin:/bin
/bin/mkdir .started 2>/dev/null || exit 1
trap 'print -r -- stopped > stopped' EXIT
guard() {
  while [[ -e pause && ! -e cancel ]]; do
    (( $(/bin/date +%s) - $(/usr/bin/stat -f %m permit) < 5 )) || exit 1
    /bin/sleep .2
  done
  [[ ! -e cancel && -e permit ]] || exit 1
  (( $(/bin/date +%s) - $(/usr/bin/stat -f %m permit) < 5 )) || exit 1
}
guard
"#;
        let body = match task {
            Task::ListHome => r#"setopt pipefail
print -r -- '→ /bin/ls -1qF "$HOME"'
/bin/ls -1qF "$HOME" | {
  integer entries=0
  while IFS= read -r item; do
    print -r -- "$item" || exit 1
    (( ++entries ))
  done
  print $entries > count
}
rc=$?
print $rc > exited
exit $rc
"#
            .to_owned(),
            Task::Compile(language) => {
                let (file, compiler, src) = language.recipe();
                r#"run_step() {
  "$@" &
  local child=$!
  while kill -0 $child 2>/dev/null; do
    if [[ -e cancel ]]; then kill -TERM $child 2>/dev/null; wait $child; exit 1; fi
    /bin/sleep .05
  done
  wait $child
}
print 'Oriwake · Hello World'
print '→ @FILE@'
/bin/cat > @FILE@ <<'SOURCE'
@SOURCE@SOURCE
/bin/cat @FILE@
guard
print '→ /usr/bin/@CC@ @FILE@ -o hello'
run_step /usr/bin/@CC@ @FILE@ -o hello 2> compiler.log
rc=$?
/bin/cat compiler.log
print $rc > compiled
(( rc == 0 )) || exit $rc
guard
print '→ ./hello'
run_step ./hello > stdout
rc=$?
/bin/cat stdout
print $rc > exited
"#
                .replace("@FILE@", file)
                .replace("@SOURCE@", src)
                .replace("@CC@", compiler)
            }
        };
        fs::write(&path, format!("{header}{body}"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        fs::write(dir.join("permit"), b"")?;
        Ok(Self {
            dir,
            task,
            started: Instant::now(),
            finished: false,
            paused: None,
        })
    }
    pub(super) fn pause(&mut self, paused: bool) -> Result<(), String> {
        if paused == self.paused.is_some() {
            return Ok(());
        }
        let flag = self.dir.join("pause");
        if paused {
            fs::write(flag, b"")
        } else {
            fs::write(self.dir.join("permit"), b"").and_then(|_| fs::remove_file(flag))
        }
        .map_err(|e| format!("终端暂停状态更新失败 · {e}"))?;
        if paused {
            self.paused = Some(Instant::now());
        } else if let Some(start) = self.paused.take() {
            self.started += start.elapsed();
        }
        Ok(())
    }
    pub(super) fn renew(&self) -> Result<(), String> {
        fs::write(self.dir.join("permit"), b"").map_err(|_| "终端工作目录不可用".into())
    }
    pub(super) fn poll(&mut self) -> Result<(usize, Option<String>), String> {
        let read = |name: &str| fs::read_to_string(self.dir.join(name)).unwrap_or_default();
        let path = self.dir.display();
        if self.started.elapsed().as_secs() > 60 {
            return Err(format!("终端等待超时 · 请检查 {path}"));
        }
        self.renew()?;
        let stopped = self.dir.join("stopped").exists();
        let exited = read("exited");
        let Task::Compile(language) = self.task else {
            if !stopped {
                return Ok((usize::from(self.dir.join(".started").exists()), None));
            }
            if exited.trim() != "0" {
                return Err("终端未能列出家目录，请查看终端中的提示".into());
            }
            let count = read("count")
                .trim()
                .parse::<usize>()
                .map_err(|_| "未读到家目录条目数")?;
            self.finished = true;
            return Ok((
                2,
                Some(format!(
                    "已在终端列出家目录的 {count} 个非隐藏条目。以 / 结尾的是文件夹。"
                )),
            ));
        };
        let (file, _, src) = language.recipe();
        let written = read(file) == src;
        let built = read("compiled");
        if !built.trim().is_empty() && built.trim() != "0" {
            return Err(format!("编译失败 · 查看 {path}/compiler.log"));
        }
        if !exited.trim().is_empty() {
            if !written || built.trim() != "0" || exited.trim() != "0" || read("stdout") != "Hello, World!\n" {
                return Err(format!("输出或退出码不符合预期 · 检查 {path}"));
            }
            self.finished = true;
            return Ok((
                3,
                Some(format!(
                    "编译和运行退出码均为 0。\n\n`Hello, World!`\n\n源码在 {path}/{file}。"
                )),
            ));
        }
        if stopped {
            return Err(format!("终端提前退出 · 检查 {path}"));
        }
        Ok((
            if written && built.trim() == "0" {
                2
            } else if written {
                1
            } else {
                0
            },
            None,
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_listing_is_shallow_and_verifies_exit() {
        let mut run = Run::prepare(Task::ListHome).unwrap();
        let home = run.dir.join("home");
        fs::create_dir_all(home.join("folder")).unwrap();
        for file in ["folder/child", ".hidden", "a b", "a;echo hello"] {
            fs::write(home.join(file), "private contents").unwrap();
        }
        let output = Command::new(run.dir.join(run.task.script()))
            .env("HOME", home)
            .output()
            .unwrap();
        assert!(output.status.success());
        let shown = String::from_utf8(output.stdout).unwrap();
        assert!(shown.contains("folder/") && shown.contains("a b") && shown.contains("a;echo hello"));
        assert!(!shown.contains("child") && !shown.contains("hidden") && !shown.contains("private contents"));
        assert!(run.poll().unwrap().1.unwrap().contains(" 3 个"));
        fs::write(run.dir.join("exited"), "1").unwrap();
        assert!(run.poll().is_err());
        fs::remove_dir_all(&run.dir).unwrap();
    }
    #[test]
    fn both_recipes_require_real_outputs_and_statuses() {
        for lang in [Language::C, Language::Cpp] {
            let mut run = Run::prepare(Task::Compile(lang)).unwrap();
            let script = run.dir.join("Hello.command");
            let out = Command::new(&script).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert!(run.poll().unwrap().1.unwrap().contains("Hello, World!"));
            fs::write(run.dir.join("stdout"), "wrong").unwrap();
            assert!(run.poll().is_err());
            assert!(!Command::new(&script).status().unwrap().success());
            fs::remove_dir_all(&run.dir).unwrap();
        }
    }
    #[test]
    fn pause_prevents_writes_and_cancellation_releases_a_waiting_terminal() {
        let mut run = Run::prepare(Task::Compile(Language::C)).unwrap();
        run.pause(true).unwrap();
        let path = run.dir.clone();
        let mut child = Command::new(path.join("Hello.command")).spawn().unwrap();
        for _ in 0..100 {
            if path.join(".started").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(path.join(".started").exists());
        assert!(!path.join("main.c").exists());
        drop(run);
        assert!(!child.wait().unwrap().success());
        assert!(!path.join("main.c").exists());
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn late_terminal_cannot_start_after_cancellation() {
        let run = Run::prepare(Task::Compile(Language::C)).unwrap();
        let path = run.dir.clone();
        drop(run);
        assert!(!Command::new(path.join("Hello.command")).status().unwrap().success());
        assert!(!path.join("main.c").exists());
        fs::remove_dir_all(path).unwrap();
    }
}
