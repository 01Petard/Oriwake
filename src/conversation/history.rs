// [INPUT]: rusqlite与会话快照。
// [OUTPUT]: 按模型接口存取本机对话。
// [POS]: 由 conversation/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Store display events separately from bounded model context. Replaying an
// event must never dispatch a command or re-use a live desktop handle.
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum Item {
    Line(String, String),
    Usage(String, u64, u64, f64),
    File(PathBuf),
    Interrupted,
}
pub struct Row {
    pub id: i64,
    pub title: String,
    pub pinned: bool,
    pub time: String,
    pub detail: String,
}
pub struct Record {
    pub context: String,
    pub items: Vec<Item>,
    pub title: String,
}
type Result<T> = std::result::Result<T, String>;
pub struct Store {
    db: Connection,
    pub current: Option<i64>,
    scope: String,
    pub temporary: bool,
}
fn err(e: impl std::fmt::Display) -> String {
    format!("本地历史记录不可用 · {e}")
}
impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let dir = path.parent().ok_or("历史目录无效")?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(err)?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .map_err(err)?;
        Self::init(Connection::open(path).map_err(err)?)
    }
    pub fn memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(err)?)
    }
    fn init(db: Connection) -> Result<Self> {
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS chats(id INTEGER PRIMARY KEY AUTOINCREMENT,scope TEXT NOT NULL,title TEXT NOT NULL,pinned INTEGER DEFAULT 0,updated INTEGER,context TEXT DEFAULT '');
        CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY,chat INTEGER REFERENCES chats(id) ON DELETE CASCADE,body TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS by_chat ON events(chat,id);
        CREATE TABLE IF NOT EXISTS active(scope TEXT PRIMARY KEY,chat INTEGER REFERENCES chats(id) ON DELETE SET NULL);").map_err(err)?;
        Ok(Self {
            db,
            current: None,
            scope: String::new(),
            temporary: false,
        })
    }
    pub fn scope(&mut self, scope: &str) -> Result<()> {
        self.current = None;
        self.scope = scope.into();
        self.current = self
            .db
            .query_row("SELECT chat FROM active WHERE scope=?", [scope], |r| r.get(0))
            .optional()
            .map_err(err)?
            .flatten();
        self.temporary = false;
        Ok(())
    }
    pub fn select(&mut self, id: Option<i64>) -> Result<()> {
        if let Some(id) = id {
            self.title(id)?;
        }
        self.db
            .execute(
                "INSERT OR REPLACE INTO active(scope,chat) VALUES(?,?)",
                params![self.scope, id],
            )
            .map_err(err)?;
        self.current = id;
        self.temporary = false;
        Ok(())
    }
    // Update the authoritative runtime checkpoint without inventing a UI row.
    pub fn checkpoint(&mut self, context: &str) -> Result<()> {
        if self.temporary {
            return Ok(());
        }
        let id = self.current.ok_or("会话尚未建立，不能保存执行检查点")?;
        let updated = self
            .db
            .execute(
                "UPDATE chats SET context=? WHERE id=? AND scope=?",
                params![context, id, self.scope],
            )
            .map_err(err)?;
        if updated != 1 {
            return Err("会话检查点目标已改变，本步工具未执行".into());
        }
        Ok(())
    }
    pub fn append(&mut self, item: &Item, context: &str) -> Result<()> {
        if self.temporary {
            return Ok(());
        }
        let tx = self.db.transaction().map_err(err)?;
        let id = if let Some(id) = self.current {
            id
        } else {
            let Item::Line(role, msg) = item else {
                return Ok(());
            };
            if role != "你" {
                return Ok(());
            }
            let title: String = msg
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(40)
                .collect();
            tx.execute("INSERT INTO chats(scope,title) VALUES(?,?)", params![self.scope, title])
                .map_err(err)?;
            let id = tx.last_insert_rowid();
            tx.execute(
                "INSERT OR REPLACE INTO active(scope,chat) VALUES(?,?)",
                params![self.scope, id],
            )
            .map_err(err)?;
            id
        };
        tx.execute(
            "INSERT INTO events(chat,body) VALUES(?,?)",
            params![id, serde_json::to_string(item).map_err(err)?],
        )
        .map_err(err)?;
        tx.execute(
            "UPDATE chats SET updated=unixepoch(),context=? WHERE id=?",
            params![context, id],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        self.current = Some(id);
        Ok(())
    }
    pub fn list(&self, search: &str) -> Result<Vec<Row>> {
        let mut q = self
            .db
            .prepare(
                "SELECT id,title,pinned,strftime('%m-%d %H:%M',updated,'unixepoch','localtime'),
                (SELECT body FROM events WHERE chat=c.id ORDER BY id DESC LIMIT 1)
             FROM chats c WHERE scope=?1 AND (?2='' OR instr(lower(title),lower(?2))>0 OR
                EXISTS(SELECT 1 FROM events WHERE chat=c.id AND instr(lower(body),lower(?2))>0))
             ORDER BY pinned DESC,updated DESC,id DESC",
            )
            .map_err(err)?;
        q.query_map(params![self.scope, search.trim()], |r| {
            Ok(Row {
                id: r.get(0)?,
                title: r.get(1)?,
                pinned: r.get(2)?,
                time: r.get(3)?,
                detail: match serde_json::from_str::<Item>(&r.get::<_, String>(4)?) {
                    Ok(Item::Usage(model, p, c, secs)) if p + c > 0 => {
                        format!("{model}  ·  {secs:.1} 秒  ·  {} tokens", p + c)
                    }
                    Ok(Item::Usage(_, _, _, secs)) => format!("本地处理  ·  {secs:.1} 秒"),
                    Ok(Item::Interrupted) => "已中断".into(),
                    _ => "对话记录".into(),
                },
            })
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)
    }
    fn title(&self, id: i64) -> Result<String> {
        self.db
            .query_row(
                "SELECT title FROM chats WHERE id=? AND scope=?",
                params![id, self.scope],
                |r| r.get(0),
            )
            .map_err(err)
    }
    pub fn read(&self, id: i64) -> Result<Record> {
        let title = self.title(id)?;
        let context = self
            .db
            .query_row("SELECT context FROM chats WHERE id=?", [id], |r| r.get(0))
            .map_err(err)?;
        let mut q = self
            .db
            .prepare("SELECT body FROM events WHERE chat=? ORDER BY id")
            .map_err(err)?;
        let mut items = Vec::new();
        for row in q.query_map([id], |r| r.get::<_, String>(0)).map_err(err)? {
            items.push(serde_json::from_str(&row.map_err(err)?).map_err(err)?);
        }
        Ok(Record { context, items, title })
    }
    pub fn rename(&self, id: i64, title: &str) -> Result<()> {
        if title.trim().is_empty() {
            return Err("请输入对话名称".into());
        }
        self.db
            .execute(
                "UPDATE chats SET title=? WHERE id=? AND scope=?",
                params![title.trim(), id, self.scope],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn pin(&self, id: i64) -> Result<()> {
        self.db
            .execute(
                "UPDATE chats SET pinned=NOT pinned WHERE id=? AND scope=?",
                params![id, self.scope],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn delete(&mut self, id: i64) -> Result<()> {
        self.db
            .execute("DELETE FROM chats WHERE id=? AND scope=?", params![id, self.scope])
            .map_err(err)?;
        if self.current == Some(id) {
            self.current = None;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reopen_search_switch_and_delete() {
        let file = std::env::temp_dir().join(format!("wali-history-{}.db", std::process::id()));
        let mut s = Store::open(&file).unwrap();
        s.scope("local").unwrap();
        let line = Item::Line("你".into(), "打开 Excel".into());
        s.append(&line, "ctx").unwrap();
        let id = s.current.unwrap();
        drop(s);
        let mut s = Store::open(&file).unwrap();
        s.scope("local").unwrap();
        assert_eq!(s.current, Some(id));
        assert_eq!(s.read(id).unwrap().items, [line]);
        assert_eq!(s.read(id).unwrap().context, "ctx");
        s.rename(id, "工作").unwrap();
        s.pin(id).unwrap();
        s.select(None).unwrap();
        s.append(&Item::Line("你".into(), "新消息".into()), "").unwrap();
        assert_eq!(s.list("").unwrap()[0].id, id);
        assert_eq!(s.list("excel").unwrap()[0].title, "工作");
        s.scope("remote").unwrap();
        assert!(s.read(id).is_err() && s.list("").unwrap().is_empty());
        s.scope("local").unwrap();
        s.select(Some(id)).unwrap();
        s.delete(id).unwrap();
        assert!(s.list("Excel").unwrap().is_empty());
        s.temporary = true;
        s.append(&Item::Line("你".into(), "临时".into()), "").unwrap();
        assert_eq!(s.list("").unwrap().len(), 1);
        drop(s);
        std::fs::remove_file(file).unwrap();
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;
    #[test]
    fn checkpoint_requires_a_persistent_chat_and_respects_temporary_mode() {
        let mut store = Store::memory().unwrap();
        store.scope("model").unwrap();
        assert!(store.checkpoint("events").is_err());
        store.temporary = true;
        store.checkpoint("private events").unwrap();
        assert!(store.current.is_none());
        assert!(store.list("").unwrap().is_empty());
    }
}
