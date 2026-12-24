//! Bounded local timing records. Never record prompts, frames, URLs or replies.
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    time::Instant,
};

pub struct Span {
    id: u64,
    kind: &'static str,
    start: Instant,
}

impl Span {
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn elapsed(&self) -> std::time::Duration {
        self.start.elapsed()
    }
    pub fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
    pub fn new(kind: &'static str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            kind,
            start: Instant::now(),
        }
    }

    pub fn record(&self, phase: &'static str, metrics: Value) {
        static EPOCH: OnceLock<Instant> = OnceLock::new();
        static LOGGER: OnceLock<Option<SyncSender<String>>> = OnceLock::new();
        static DROPPED: AtomicU64 = AtomicU64::new(0);
        if cfg!(test) {
            return;
        }
        let epoch = EPOCH.get_or_init(Instant::now);
        let Some(sender) = LOGGER.get_or_init(|| {
            let path = std::env::var_os("WALI_PERF_LOG")
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| {
                        std::path::PathBuf::from(home)
                            .join("Library/Application Support/WaLi-Skydive/performance.jsonl")
                    })
                })?;
            let (tx, rx) = mpsc::sync_channel(256);
            std::thread::Builder::new()
                .name("wali-performance".into())
                .spawn(move || {
                    let _ = write_records(&path, rx, 4_000_000);
                })
                .ok()?;
            Some(tx)
        }) else {
            return;
        };
        let event = json!({"pid":std::process::id(), "span":self.id, "kind":self.kind,
            "phase":phase, "at_ms":epoch.elapsed().as_millis(),
            "elapsed_ms":self.start.elapsed().as_millis(), "dropped":DROPPED.load(Ordering::Relaxed), "metrics":metrics});
        if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) =
            sender.try_send(event.to_string())
        {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn write_records(
    path: &std::path::Path,
    rx: mpsc::Receiver<String>,
    limit: u64,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let open = || OpenOptions::new().create(true).append(true).open(path);
    let mut file = open()?;
    let mut bytes = file.metadata()?.len();
    for record in rx {
        if bytes >= limit {
            drop(file);
            fs::rename(path, path.with_extension("previous.jsonl"))?;
            file = open()?;
            bytes = 0;
        }
        writeln!(file, "{record}")?;
        bytes += record.len() as u64 + 1;
    }
    Ok(())
}

impl Drop for Span {
    fn drop(&mut self) {
        self.record("end", json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writer_rotates_complete_records_and_preserves_the_previous_file() {
        let directory = std::env::temp_dir().join(format!(
            "wali-perf-{}-{}",
            std::process::id(),
            Span::new("test").id()
        ));
        let path = directory.join("performance.jsonl");
        let (tx, rx) = mpsc::channel();
        for n in 0..3 {
            tx.send(json!({"n":n,"padding":"x".repeat(50)}).to_string())
                .unwrap();
        }
        drop(tx);
        write_records(&path, rx, 100).unwrap();
        let prior = fs::read_to_string(path.with_extension("previous.jsonl")).unwrap();
        let current = fs::read_to_string(&path).unwrap();
        let records: Vec<Value> = prior
            .lines()
            .chain(current.lines())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            records
                .iter()
                .map(|r| r["n"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(current.lines().count(), 1);
        fs::remove_dir_all(directory).unwrap();
    }
}
