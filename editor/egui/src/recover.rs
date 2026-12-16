// The copy of the song the editor keeps against a crash. While the song has changes no file has,
// the editor writes it every few seconds into `recover/` beside editor.txt; a save, or a close the
// save question let through, takes it away; and an editor starting where one was left behind opens
// it (app.rs, `restore_left_behind`).
//
// Each running editor keeps its own copy, under a name of its own, beside a file it holds a lock on.
// The operating system lets go of the lock however the process ends, a crash included, so a copy
// whose lock can be taken is one no editor is keeping. The copy is written on a thread of its own:
// serialising a long song takes milliseconds in the debug build, the clone handed over microseconds.
//
// An interface's driver that ends the editor is told the same way: sidcore keeps its name in a file
// beside the copy while it opens (`sidcore::set_driver_mark`), so a name left there is the driver the
// editor was opening as it ended.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::SystemTime;

use sidcore::song::Song;

// The files a copy is made of, by extension: the song, the song's own file's path, the lock, the
// two written beside their places before they are renamed into them, and the driver being opened.
const FILES: [&str; 6] = ["sidbase", "path", "lock", "sidbase.tmp", "path.tmp", "driver"];

/// A copy an editor that is no longer running left behind.
pub struct LeftBehind {
    stem: PathBuf,
    /// the song's own file, where it had one
    pub from: Option<PathBuf>,
    /// when the copy was last written
    pub when: SystemTime,
}

impl LeftBehind {
    /// The copy itself, a song file like any other.
    pub fn song(&self) -> PathBuf {
        self.stem.with_extension("sidbase")
    }
}

// Whether an editor still running keeps `stem`: it holds its lock.
fn running(stem: &Path) -> bool {
    let lock = File::options().read(true).write(true).open(stem.with_extension("lock"));
    lock.is_ok_and(|f| f.try_lock().is_err())
}

/// The interface drivers that editors no longer running were opening as they ended. Each is told
/// once: its file goes.
pub fn drivers_left(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "driver") && !running(&p.with_extension("")))
        .filter_map(|p| {
            let name = std::fs::read_to_string(&p).ok();
            let _ = std::fs::remove_file(&p);
            name
        })
        .collect()
}

/// The copies left behind in `dir`, the newest first. What an editor that ended with nothing unsaved
/// left -- its lock alone -- is taken away on the way.
pub fn left_behind(dir: &Path) -> Vec<LeftBehind> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut stems: Vec<PathBuf> = entries.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "lock" || x == "sidbase"))
        .map(|p| p.with_extension(""))
        .collect();
    stems.sort();
    stems.dedup();
    let mut out = Vec::new();
    for stem in stems {
        if running(&stem) {
            continue;
        }
        match std::fs::metadata(stem.with_extension("sidbase")).and_then(|m| m.modified()) {
            Ok(when) => {
                let from = std::fs::read_to_string(stem.with_extension("path")).ok().map(PathBuf::from);
                out.push(LeftBehind { stem, from, when });
            }
            Err(_) => remove(&stem, &FILES),
        }
    }
    out.sort_by(|a, b| b.when.cmp(&a.when));
    out
}

enum Job {
    Keep(Box<Song>, Option<serde_json::Value>, Option<sidcore::import::Record>, Option<PathBuf>),
    Drop,
}

/// This editor's copy.
pub struct Session {
    stem: PathBuf,
    _lock: File,
    jobs: Option<mpsc::Sender<Job>>,
    results: mpsc::Receiver<Result<(), String>>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// whether a copy may stand: one was kept or taken over since the last drop
    kept: bool,
    /// the last write failed
    failing: bool,
}

impl Session {
    /// This editor's copy in `dir`, none written yet.
    pub fn start(dir: &Path) -> Result<Session, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let stem = dir.join(format!("{secs}-{}", std::process::id()));
        let lock = File::create(stem.with_extension("lock")).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| e.to_string())?;
        let (jobs, rx) = mpsc::channel();
        let (tx, results) = mpsc::channel();
        let at = stem.clone();
        let worker = std::thread::Builder::new().name("recover".into()).spawn(move || work(&at, rx, tx))
            .map_err(|e| e.to_string())?;
        Ok(Session { stem, _lock: lock, jobs: Some(jobs), results, worker: Some(worker), kept: false, failing: false })
    }

    /// Where sidcore keeps the name of the interface driver it is opening.
    pub fn driver_mark(&self) -> PathBuf {
        self.stem.with_extension("driver")
    }

    /// Keep `song` as the copy, with the file's `ui` and `import` fields, and the song's own file.
    pub fn keep(&mut self, song: Song, ui: Option<serde_json::Value>, import: Option<sidcore::import::Record>, from: Option<PathBuf>) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job::Keep(Box::new(song), ui, import, from));
        }
        self.kept = true;
    }

    /// No copy: the song is saved, or has no changes.
    pub fn drop_copy(&mut self) {
        if std::mem::take(&mut self.kept) {
            if let Some(jobs) = &self.jobs {
                let _ = jobs.send(Job::Drop);
            }
        }
    }

    /// Take `lb` over as this editor's copy, by renaming it, so that no moment has neither.
    pub fn take(&mut self, lb: &LeftBehind) -> Result<(), String> {
        std::fs::rename(lb.song(), self.stem.with_extension("sidbase")).map_err(|e| e.to_string())?;
        let _ = std::fs::rename(lb.stem.with_extension("path"), self.stem.with_extension("path"));
        remove(&lb.stem, &FILES);
        self.kept = true;
        Ok(())
    }

    /// Where the writes turned: the reason the first of a run of failed writes failed, and `Ok` for
    /// the first that worked after one.
    pub fn turned(&mut self) -> Option<Result<(), String>> {
        let mut out = None;
        while let Ok(r) = self.results.try_recv() {
            out = self.note(r).or(out);
        }
        out
    }

    fn note(&mut self, r: Result<(), String>) -> Option<Result<(), String>> {
        (std::mem::replace(&mut self.failing, r.is_err()) != r.is_err()).then_some(r)
    }

    /// A clean exit: the copy and the lock go, once the thread has written what it was given -- and
    /// the driver's name, unless the driver never answered, which the next start is to read.
    pub fn end(mut self, driver_silent: bool) {
        drop(self.jobs.take());
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        remove(&self.stem, if driver_silent { &FILES[..FILES.len() - 1] } else { &FILES });
    }
}

fn work(stem: &Path, jobs: mpsc::Receiver<Job>, results: mpsc::Sender<Result<(), String>>) {
    let mut last: Option<(String, Option<PathBuf>)> = None;
    for job in jobs {
        match job {
            Job::Keep(song, ui, import, from) => {
                let text = sidcore::file_text(&song, ui, import);
                if last.as_ref().is_some_and(|(t, f)| *t == text && *f == from) {
                    continue;
                }
                let r = write_copy(stem, &text, from.as_deref());
                if r.is_ok() {
                    last = Some((text, from));
                }
                let _ = results.send(r);
            }
            Job::Drop => {
                remove(stem, &["sidbase", "path"]);
                last = None;
            }
        }
    }
}

fn write_copy(stem: &Path, text: &str, from: Option<&Path>) -> Result<(), String> {
    match from {
        Some(from) => put(&stem.with_extension("path"), from.to_string_lossy().as_bytes())?,
        None => remove(stem, &["path"]),
    }
    put(&stem.with_extension("sidbase"), text.as_bytes())
}

// Written whole beside its place and renamed into it, so a crash in the middle leaves the last one whole.
fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| format!("{}: {e}", path.display()))
}

fn remove(stem: &Path, exts: &[&str]) {
    for x in exts {
        let _ = std::fs::remove_file(stem.with_extension(x));
    }
}

