// The file window: where every file the editor reads or writes is picked -- a song, a song to
// import, an instrument file -- drawn over the editor rather than asked of the system, so it is the
// same on every system, needs none of a system's dialog libraries, and can say what a SIDbase song
// holds before it is opened. A folder is read, and a file looked into, on a thread of their own: a
// slow disk, or a share that has gone away, waits there and never in the window.

use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use eframe::egui;
use egui::{Rect, Sense};

/// What a file window asks for: its title and its button's word, the kinds of file it offers -- a
/// name and the extensions it takes -- the folder it opens in, for a save the name it suggests,
/// and whether a song's instruments may be asked for instead of the song.
pub struct Spec {
    pub title: &'static str,
    pub verb: &'static str,
    pub filters: &'static [(&'static str, &'static [&'static str])],
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
    pub save: bool,
    pub instruments: bool,
}

/// What the list is sorted by, folders first whatever it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Name,
    Size,
    Modified,
}

/// How the window was left set for the next one: its sort, the way round, and its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub sort: Sort,
    pub down: bool,
    pub size: Option<egui::Vec2>,
}

impl Default for Look {
    fn default() -> Self {
        Look { sort: Sort::Name, down: false, size: None }
    }
}

/// How a file window ended: a file picked, a song's instruments asked for, or nothing.
pub enum Answer {
    Pick(PathBuf),
    Instruments(PathBuf),
    Cancel,
}

#[derive(Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

// What the panel beside the list says about the file picked out.
enum Info {
    Song(sidcore::FileInfo),
    Import(sidcore::import::Peek),
    Instruments(Vec<String>),
    Unreadable(String),
}

type Listing = (PathBuf, Result<Vec<Entry>, String>, Vec<String>);

pub struct Browser {
    spec: Spec,
    dir: PathBuf,
    back: Vec<PathBuf>,
    ahead: Vec<PathBuf>,
    entries: Vec<Entry>,
    listing: Option<mpsc::Receiver<Listing>>,
    // why the folder cannot be shown
    unread: Option<String>,
    // which of `spec.filters` shows, its length for every file
    filter: usize,
    hidden: bool,
    name: String,
    sel: Option<PathBuf>,
    // the list scrolls to the entry picked out, once it was picked by a key: there, from the next pass
    reveal: bool,
    scroll_to: Option<f32>,
    info: Option<(PathBuf, Option<Info>)>,
    looking: Option<mpsc::Receiver<(PathBuf, Info)>>,
    // a save over this file, waiting for a yes
    replace: Option<PathBuf>,
    new_dir: Option<String>,
    path_text: Option<String>,
    // the short names of a folder's path parts (`short_parts`), read with its listing
    short: Option<(PathBuf, Vec<String>)>,
    places: Vec<(String, PathBuf)>,
    drives: Vec<(String, PathBuf)>,
    // the drives, and the folders kept as bookmarks, still being found
    found: Option<mpsc::Receiver<(Vec<(String, PathBuf)>, Vec<(String, PathBuf)>)>>,
    recent: Vec<PathBuf>,
    // the search box typing over the list opens: what it holds, when that last changed, and whether
    // it opened this pass
    search: Option<(String, f64, bool)>,
    said: Option<String>,
    dropped: Option<PathBuf>,
    // the pass the window opened on, which gives the name field the keys in a save
    fresh: bool,
    look: Look,
    // a heading clicked: the list sorted again at the next pass
    resort: bool,
    // back, forward, up and a new folder
    icons: [egui_daw::SvgIcon; 4],
    // before a name in the list: a folder, a song, instruments (`kind`)
    kinds: [egui_daw::SvgIcon; 3],
}

// A song the window plays stops with the window, however it goes.
impl Drop for Browser {
    fn drop(&mut self) {
        sidcore::file_play_stop();
    }
}

impl Browser {
    pub fn open(spec: Spec, recent: &[PathBuf], song_dir: Option<PathBuf>, look: Look) -> Browser {
        let dir = spec.dir.clone().filter(|d| d.is_dir())
            .or_else(|| song_dir.clone().filter(|d| d.is_dir()))
            .or_else(|| recent.first().cloned().filter(|d| d.is_dir()))
            .or_else(home)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"));
        let name = spec.name.clone().unwrap_or_default();
        let mut b = Browser {
            spec,
            dir: dir.clone(),
            back: Vec::new(),
            ahead: Vec::new(),
            entries: Vec::new(),
            listing: None,
            unread: None,
            filter: 0,
            hidden: false,
            name,
            sel: None,
            reveal: false,
            scroll_to: None,
            info: None,
            looking: None,
            replace: None,
            new_dir: None,
            path_text: None,
            short: None,
            places: places(song_dir.as_deref()),
            drives: Vec::new(),
            found: Some(find_drives()),
            recent: recent.to_vec(),
            search: None,
            said: None,
            dropped: None,
            fresh: true,
            look,
            resort: false,
            icons: [
                egui_daw::SvgIcon::from_svg(include_str!("../icons/arrow-left.svg")),
                egui_daw::SvgIcon::from_svg(include_str!("../icons/arrow-right.svg")),
                egui_daw::SvgIcon::from_svg(include_str!("../icons/arrow-up.svg")),
                egui_daw::SvgIcon::from_svg(include_str!("../icons/folder-plus.svg")),
            ],
            kinds: [
                egui_daw::SvgIcon::from_svg(include_str!("../icons/folder.svg")),
                egui_daw::SvgIcon::from_svg(include_str!("../icons/file-music.svg")),
                egui_daw::SvgIcon::from_svg(include_str!("../icons/piano.svg")),
            ],
        };
        b.read(dir);
        b
    }

    /// The sort and the size it was left at, for the next window to open on.
    pub fn look(&self) -> Look {
        self.look
    }

    fn sort(&mut self) {
        sort_entries(&mut self.entries, self.look.sort, self.look.down);
    }

    /// A file dropped on the window while this one is open: taken as the pick where it is a kind
    /// this window offers, and a folder is gone into.
    pub fn drop_pick(&mut self, path: PathBuf) -> bool {
        if path.is_dir() {
            self.go(path);
            return true;
        }
        let ok = self.spec.filters.iter().any(|f| has_ext(&path, f.1));
        if ok && !self.spec.save {
            self.dropped = Some(path);
        }
        ok && !self.spec.save
    }

    // Read `dir` on a thread; the list stays as it is until the answer comes.
    fn read(&mut self, dir: PathBuf) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = std::fs::read_dir(&dir).map_err(|e| e.to_string()).map(|rd| {
                let v: Vec<Entry> = rd.flatten().map(|e| {
                    let path = e.path();
                    // a link is shown as what it leads to
                    let md = std::fs::metadata(&path).ok();
                    let dir = md.as_ref().is_some_and(|m| m.is_dir());
                    Entry {
                        name: e.file_name().to_string_lossy().into_owned(),
                        dir,
                        // a folder's own length is its listing's, nothing a sort by size should see
                        size: md.as_ref().filter(|_| !dir).map_or(0, |m| m.len()),
                        modified: md.and_then(|m| m.modified().ok()),
                        path,
                    }
                }).collect();
                v
            });
            let short = short_parts(&dir);
            let _ = tx.send((dir, r, short));
        });
        self.listing = Some(rx);
    }

    fn go(&mut self, dir: PathBuf) {
        if dir == self.dir {
            return;
        }
        self.back.push(std::mem::replace(&mut self.dir, dir.clone()));
        self.ahead.clear();
        self.moved(dir);
    }

    fn moved(&mut self, dir: PathBuf) {
        (self.sel, self.info, self.replace, self.said, self.path_text, self.search) = (None, None, None, None, None, None);
        if !self.spec.save {
            self.name.clear();
        }
        self.read(dir);
    }

    fn back(&mut self) {
        if let Some(d) = self.back.pop() {
            self.ahead.push(std::mem::replace(&mut self.dir, d.clone()));
            self.moved(d);
        }
    }

    fn ahead(&mut self) {
        if let Some(d) = self.ahead.pop() {
            self.back.push(std::mem::replace(&mut self.dir, d.clone()));
            self.moved(d);
        }
    }

    fn up(&mut self) {
        if let Some(p) = self.dir.parent().map(Path::to_path_buf) {
            let was = self.dir.clone();
            self.go(p);
            // the folder come out of, picked out in its parent
            self.sel = Some(was);
            self.reveal = true;
        }
    }

    // The entries shown, as indices into `entries`: the folders, and the files of the kind chosen.
    fn shown(&self) -> Vec<usize> {
        let exts = self.spec.filters.get(self.filter).map(|f| f.1);
        (0..self.entries.len()).filter(|&i| {
            let e = &self.entries[i];
            (self.hidden || !e.name.starts_with('.')) && (e.dir || exts.is_none_or(|x| has_ext(&e.path, x)))
        }).collect()
    }

    // Pick out an entry, a file's name into the name field, and what it holds looked into. A song
    // playing (`info_column`'s Play) goes on to the song picked out, and stops at anything else.
    // The places in `shown` of the names the search box's `text` finds: those beginning with it, or
    // with none, those holding it, whatever their case.
    fn found(&self, shown: &[usize], text: &str) -> Vec<usize> {
        let t = text.to_lowercase();
        if t.is_empty() {
            return Vec::new();
        }
        let names = |hit: &dyn Fn(&str) -> bool| (0..shown.len()).filter(|&k| hit(&self.entries[shown[k]].name.to_lowercase())).collect::<Vec<_>>();
        let begin = names(&|n| n.starts_with(&t));
        if begin.is_empty() { names(&|n| n.contains(&t)) } else { begin }
    }

    fn select(&mut self, e: &Entry) {
        self.sel = Some(e.path.clone());
        self.replace = None;
        if sidcore::file_play_state().0.is_some_and(|p| p != e.path) {
            if !e.dir && has_ext(&e.path, &["sidbase"]) {
                sidcore::file_play(e.path.clone());
            } else {
                sidcore::file_play_stop();
            }
        }
        if !e.dir {
            self.name = e.name.clone();
            self.peek(e.path.clone());
        }
    }

    fn peek(&mut self, path: PathBuf) {
        if self.info.as_ref().is_some_and(|i| i.0 == path) {
            return;
        }
        self.info = Some((path.clone(), None));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send((path.clone(), look_into(&path)));
        });
        self.looking = Some(rx);
    }

    // An entry double-clicked or Entered: a folder is gone into, a file taken.
    fn activate(&mut self, e: &Entry) -> Option<Answer> {
        if e.dir {
            self.go(e.path.clone());
            return None;
        }
        self.select(e);
        self.confirm()
    }

    // The button: a save to the name in the field, asking before it goes over a file; an open of
    // the file picked out, or of the name typed.
    fn confirm(&mut self) -> Option<Answer> {
        let typed = self.name.trim().to_string();
        if typed.is_empty() {
            return None;
        }
        let mut path = self.dir.join(&typed);
        if path.is_dir() {
            self.go(path);
            // a folder typed over a save's name is gone into, and the name it suggested is back
            if self.spec.save {
                self.name = self.spec.name.clone().unwrap_or_default();
            }
            return None;
        }
        if !self.spec.save {
            if path.is_file() {
                return Some(Answer::Pick(path));
            }
            self.said = Some(format!("There is no file called {typed} here."));
            return None;
        }
        // a save is of a kind it offers: a name of none of them takes the chosen kind's extension,
        // added to what was typed, before anything is asked about the file of that name
        if let Some(ext) = self.ext().filter(|_| !self.spec.filters.iter().any(|f| has_ext(&path, f.1))) {
            let mut s = path.into_os_string();
            s.push(format!(".{ext}"));
            path = s.into();
        }
        if !path.parent().is_some_and(Path::is_dir) {
            self.said = Some(format!("There is no folder for {typed}."));
            return None;
        }
        if path.exists() && self.replace.as_ref() != Some(&path) {
            self.replace = Some(path);
            return None;
        }
        Some(Answer::Pick(path))
    }

    // The extension of the kind of file chosen, which a name typed without one is saved with.
    fn ext(&self) -> Option<&'static str> {
        self.spec.filters.get(self.filter).and_then(|f| f.1.first().copied())
    }

    // A kind of file chosen in a save puts its extension on the name, where the name has one of
    // the kinds offered.
    fn set_filter(&mut self, f: usize) {
        self.filter = f;
        if !self.spec.save {
            return;
        }
        let Some(ext) = self.ext() else { return };
        let path = Path::new(&self.name);
        let known = self.spec.filters.iter().any(|f| has_ext(path, f.1));
        if known {
            self.name = path.with_extension(ext).to_string_lossy().into_owned();
        }
    }

    fn take_threads(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.listing {
            match rx.try_recv() {
                Ok((dir, r, short)) => {
                    self.listing = None;
                    if dir == self.dir {
                        match r {
                            Ok(v) => (self.entries, self.unread) = (v, None),
                            Err(e) => (self.entries, self.unread) = (Vec::new(), Some(e)),
                        }
                        self.sort();
                        self.short = Some((dir, short));
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.listing = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.looking {
            match rx.try_recv() {
                Ok((path, info)) => {
                    self.looking = None;
                    if let Some(i) = self.info.as_mut().filter(|i| i.0 == path) {
                        i.1 = Some(info);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.looking = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.found {
            if let Ok((drives, marks)) = rx.try_recv() {
                (self.drives, self.found) = (drives, None);
                // the bookmarks are places, each once
                for m in marks {
                    if !self.places.iter().any(|p| p.1 == m.1) {
                        self.places.push(m);
                    }
                }
            }
        }
        if self.listing.is_some() || self.looking.is_some() || self.found.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    /// One pass of the window, with the keys the editor held back for it. Some when it has ended.
    pub fn show(&mut self, ctx: &egui::Context, keys: Vec<egui::Event>) -> Option<Answer> {
        ctx.input_mut(|i| i.events.extend(keys));
        self.take_threads(ctx);
        if let Some(p) = self.dropped.take() {
            return Some(Answer::Pick(p));
        }
        if std::mem::take(&mut self.resort) {
            self.sort();
        }
        // a save's kind of file is the one its name's extension says, and the list shows those
        if self.spec.save {
            if let Some(i) = self.target_ext().and_then(|e| self.spec.filters.iter().position(|f| f.1.contains(&e.as_str()))) {
                self.filter = i;
            }
        }
        let pal = super::pal();
        let shown = self.shown();
        let at = self.sel.as_ref().and_then(|s| shown.iter().position(|&i| self.entries[i].path == *s));
        let typing = ctx.egui_wants_keyboard_input();
        let mut answer = None;
        let mut pick: Option<usize> = None;
        let mut act: Option<usize> = None;
        let (now, esc) = ctx.input(|i| (i.time, i.key_pressed(egui::Key::Escape)));
        if esc {
            if self.path_text.is_some() || self.new_dir.is_some() || self.replace.is_some() || self.search.is_some() {
                (self.path_text, self.new_dir, self.replace, self.search) = (None, None, None, None);
            } else {
                return Some(Answer::Cancel);
            }
        }
        // the search box goes once nothing was typed in it for a while, as Nemo's does
        match &self.search {
            Some(s) if now - s.1 > SEARCH_IDLE => self.search = None,
            Some(s) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(SEARCH_IDLE - (now - s.1))),
            None => {}
        }
        // ...and while it has the keys, Up and Down pick the name it finds before or after the one
        // picked, and Enter opens the one picked
        if self.search.is_some() && ctx.memory(|m| m.has_focus(search_id())) {
            let (up, down, enter) = ctx.input_mut(|i| (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                                                      i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                                                      i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)));
            if up || down {
                let found = self.found(&shown, &self.search.as_ref().map_or(String::new(), |s| s.0.clone()));
                let to = match at {
                    Some(a) if down => found.iter().copied().find(|&k| k > a),
                    Some(a) => found.iter().copied().rev().find(|&k| k < a),
                    None => found.first().copied(),
                };
                if let Some(k) = to {
                    pick = Some(k);
                    self.reveal = true;
                }
                if let Some(s) = self.search.as_mut() {
                    s.1 = now;
                }
            }
            if enter {
                act = at;
                self.search = None;
            }
        }
        // Ctrl+L types a path from any field: a save's name field has the keys from the start
        if self.path_text.is_none() && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::L)) {
            self.path_text = Some(self.dir.to_string_lossy().into_owned());
        }
        if !typing {
            let mut to: Option<isize> = None;
            let n = shown.len() as isize;
            let cur = at.map_or(-1, |a| a as isize);
            ctx.input(|i| {
                let k = |key| i.key_pressed(key);
                if i.modifiers.alt {
                    if k(egui::Key::ArrowLeft) { to = Some(-2); }
                    if k(egui::Key::ArrowRight) { to = Some(-3); }
                    if k(egui::Key::ArrowUp) { to = Some(-4); }
                    return;
                }
                if k(egui::Key::ArrowDown) { to = Some((cur + 1).min(n - 1)); }
                if k(egui::Key::ArrowUp) { to = Some((cur - 1).max(0)); }
                if k(egui::Key::PageDown) { to = Some((cur + 10).min(n - 1)); }
                if k(egui::Key::PageUp) { to = Some((cur - 10).max(0)); }
                if k(egui::Key::Home) { to = Some(0); }
                if k(egui::Key::End) { to = Some(n - 1); }
                if k(egui::Key::Backspace) { to = Some(-4); }
                if k(egui::Key::Enter) { to = Some(-5); }
            });
            match to {
                Some(-2) => self.back(),
                Some(-3) => self.ahead(),
                Some(-4) => self.up(),
                Some(-5) => act = at,
                Some(t) if t >= 0 && n > 0 => {
                    pick = Some(t as usize);
                    self.reveal = true;
                }
                _ => {}
            }
            // typed over the list, the first letters open the search box holding them, and pick out
            // the first name it finds
            let text: String = ctx.input(|i| i.events.iter().filter_map(|e| match e {
                egui::Event::Text(t) => Some(t.clone()),
                _ => None,
            }).collect());
            if !text.is_empty() && !ctx.input(|i| i.modifiers.command) {
                if let Some(&k) = self.found(&shown, &text).first() {
                    pick = Some(k);
                    self.reveal = true;
                }
                self.search = Some((text, now, true));
            }
        }
        if let Some(k) = pick {
            let e = self.entries[shown[k]].clone();
            self.select(&e);
        }
        if let Some(k) = act {
            let e = self.entries[shown[k]].clone();
            answer = self.activate(&e);
        }
        // the size it was left at, or the one it opens at, inside the editor's window and its margin
        let screen = ctx.content_rect();
        let pad = egui_daw::ts(16.0);
        let room = egui::vec2(screen.width() - 2.0 * pad - 48.0, screen.height() - 2.0 * pad - 64.0).max(egui::vec2(200.0, 200.0));
        let least = egui::vec2(egui_daw::ts(560.0), egui_daw::ts(340.0)).min(room);
        let size = self.look.size.unwrap_or(egui::vec2(egui_daw::ts(820.0), egui_daw::ts(520.0))).clamp(least, room);
        let (w, h) = (size.x, size.y);
        let row_h = egui_daw::ts(19.0);
        let dim = |t: &str| egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(11.0));
        let shown = self.shown();
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(pad.min(100.0) as i8));
        egui::Modal::new(egui::Id::unique("files")).frame(frame).show(ctx, |ui| {
            ui.set_width(w);
            ui.set_height(h);
            ui.label(egui::RichText::new(self.spec.title).size(egui_daw::ts(14.0)));
            ui.add_space(4.0);
            ui.add_space(4.0);
            // where it is: back, ahead, up, the folder's path -- a click on a part goes there, on
            // the rest types a path -- and a new folder
            let mut go_to: Option<PathBuf> = None;
            ui.horizontal(|ui| {
                if nav(ui, pal, &self.icons[0], !self.back.is_empty(), "Back (Alt+Left)") {
                    self.back();
                }
                if nav(ui, pal, &self.icons[1], !self.ahead.is_empty(), "Forward (Alt+Right)") {
                    self.ahead();
                }
                if nav(ui, pal, &self.icons[2], self.dir.parent().is_some(), "Up a folder (Backspace)") {
                    self.up();
                }
                ui.add_space(6.0);
                let rest = ui.available_width() - egui_daw::ts(110.0);
                let mut typed_path: Option<String> = None;
                if let Some(t) = self.path_text.as_mut() {
                    let r = ui.add(egui::TextEdit::singleline(t).desired_width(rest).margin(egui_daw::FIELD_MARGIN));
                    super::take_keys(&r);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        typed_path = Some(t.trim().to_string());
                    }
                } else {
                    // No scroll area: at a fractional scale its content rounds a pixel past it and
                    // shows a bar over the path. The parts take a box of their own, and where they do
                    // not fit whole the folders from the left take their short names.
                    let bar_h = row_h.max(ui.spacing().interact_size.y);
                    let (bar, _) = ui.allocate_exact_size(egui::vec2(rest.max(0.0), bar_h), Sense::hover());
                    shot("path bar", bar);
                    let parts = segments(&self.dir);
                    let short = self.short.as_ref().filter(|s| s.0 == self.dir && s.1.len() == parts.len()).map(|s| &s.1);
                    // a frameless button is as wide as its text
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let gap = ui.spacing().item_spacing.x;
                    let wide = |t: &str| ui.ctx().fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), egui::Color32::PLACEHOLDER).size().x) + gap;
                    let full_w: Vec<f32> = parts.iter().map(|p| wide(&p.0)).collect();
                    let short_w: Vec<f32> = short.map_or_else(|| full_w.clone(), |s| s.iter().map(|t| wide(t)).collect());
                    let seps = (1..parts.len()).filter(|&k| parts[k - 1].0 != "/").count() as f32 * wide("/");
                    let need = |n: usize| seps + short_w[..n].iter().sum::<f32>() + full_w[n..].iter().sum::<f32>() + egui_daw::ts(40.0);
                    let n_short = (0..=parts.len()).find(|&n| need(n) <= bar.width()).unwrap_or(parts.len());
                    // too long even shortened, the parts end where the box does and the root end is
                    // cut off, so the folder shown stays in sight
                    let over = (need(n_short) - bar.width()).max(0.0);
                    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(bar.with_min_x(bar.left() - over)).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    c.set_clip_rect(bar.intersect(ui.clip_rect()));
                    for (k, (name, p)) in parts.iter().enumerate() {
                        // between the parts, the root's own "/" standing for its separator
                        if k > 0 && parts[k - 1].0 != "/" {
                            c.label(egui::RichText::new("/").color(pal.text_dim));
                        }
                        let label = short.filter(|_| k < n_short).map_or(name, |s| &s[k]);
                        let r = c.add(egui::Button::new(label.as_str()).frame(false)).on_hover_text(p.to_string_lossy());
                        if r.clicked() {
                            go_to = Some(p.clone());
                        }
                    }
                    let free = c.allocate_response(egui::vec2(c.available_width().max(0.0), row_h), Sense::click());
                    if free.on_hover_text("Click to type a path (Ctrl+L)").clicked() {
                        self.path_text = Some(self.dir.to_string_lossy().into_owned());
                    }
                }
                // a path typed: a folder is gone to, a file taken -- for a save, its name to save under
                if let Some(t) = typed_path {
                    self.path_text = None;
                    let p = PathBuf::from(&t);
                    if p.is_dir() {
                        go_to = Some(p);
                    } else if p.is_file() && !self.spec.save {
                        answer = Some(Answer::Pick(p));
                    } else if self.spec.save && p.file_name().is_some() && p.parent().is_some_and(Path::is_dir) {
                        self.name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        go_to = p.parent().map(Path::to_path_buf);
                    } else {
                        self.said = Some(format!("There is no folder or file {t}."));
                    }
                }
                let mut made: Option<String> = None;
                if let Some(t) = self.new_dir.as_mut() {
                    let r = ui.add(egui::TextEdit::singleline(t).hint_text("new folder").desired_width(egui_daw::ts(100.0)).margin(egui_daw::FIELD_MARGIN));
                    super::take_keys(&r);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        made = Some(t.trim().to_string());
                    }
                } else {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if nav(ui, pal, &self.icons[3], true, "New folder") {
                            self.new_dir = Some(String::new());
                        }
                    });
                }
                if let Some(n) = made.filter(|n| !n.is_empty()) {
                    self.new_dir = None;
                    let d = self.dir.join(&n);
                    match std::fs::create_dir(&d) {
                        Ok(()) => go_to = Some(d),
                        Err(e) => self.said = Some(format!("No new folder {n}: {e}.")),
                    }
                }
            });
            if let Some(p) = go_to {
                self.go(p);
            }
            ui.add_space(8.0);
            // the places, the folder, and what the file picked out holds, as the width allows
            let body_h = (h - egui_daw::ts(132.0)).max(row_h * 4.0);
            let (body, _) = ui.allocate_exact_size(egui::vec2(w, body_h), Sense::hover());
            let (gap, inset) = (egui_daw::ts(10.0), egui_daw::ts(8.0));
            let (places_w, info_w) = (egui_daw::ts(160.0), egui_daw::ts(240.0));
            let list_min = egui_daw::ts(240.0);
            let show_info = w - places_w - info_w - 2.0 * gap >= list_min;
            let show_places = w - places_w - gap >= list_min;
            let mut x = body.left();
            let mut col = |cw: f32| {
                let r = Rect::from_min_size(egui::pos2(x, body.top()), egui::vec2(cw, body_h));
                x += cw + gap;
                r
            };
            let places_r = show_places.then(|| col(places_w));
            let list_w = w - places_r.map_or(0.0, |r| r.width() + gap) - if show_info { info_w + gap } else { 0.0 };
            let list_r = col(list_w);
            let info_r = show_info.then(|| col(info_w));
            if let Some(r) = places_r {
                ui.painter().rect_filled(r, 4.0, pal.well);
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(inset)));
                if let Some(p) = self.places_column(&mut c, pal) {
                    self.go(p);
                }
            }
            {
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(list_r));
                let (clicked, double) = self.list_column(&mut c, pal, &shown, row_h);
                if let Some(k) = clicked {
                    let e = self.entries[shown[k]].clone();
                    self.select(&e);
                    self.search = None;
                }
                if let Some(k) = double {
                    let e = self.entries[shown[k]].clone();
                    answer = self.activate(&e);
                }
            }
            // the search box, under the list at its right, as GTK's stands, in the line of the message
            // under it and its font, so it covers no name the list picks out: an edit finds again from
            // the top
            let mut edited = None;
            // what it holds finds something, or it holds nothing yet
            let found = self.search.as_ref().is_none_or(|s| s.0.is_empty() || !self.found(&shown, &s.0).is_empty());
            if let Some((text, at, opened)) = self.search.as_mut() {
                let r = Rect::from_min_size(egui::pos2(list_r.right() - egui_daw::ts(200.0).min(list_r.width()), list_r.bottom() + 4.0),
                                            egui::vec2(egui_daw::ts(200.0).min(list_r.width()), egui_daw::ts(16.0)));
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
                let f = c.add(egui::TextEdit::singleline(text).id(search_id()).hint_text("search").desired_width(r.width())
                    .font(egui_daw::prop(11.0)).text_color(if found { pal.text } else { pal.warn }).margin(egui::Margin::symmetric(4, 1)));
                shot("search", f.rect);
                // opened with what was typed, the cursor after it
                if std::mem::take(opened) {
                    let mut st = egui::text_edit::TextEditState::load(ui.ctx(), search_id()).unwrap_or_default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))));
                    st.store(ui.ctx(), search_id());
                }
                super::take_keys(&f);
                if f.changed() {
                    *at = now;
                    edited = Some(text.clone());
                }
            }
            if let Some(&k) = edited.and_then(|t| self.found(&shown, &t).first().copied()).as_ref() {
                let e = self.entries[shown[k]].clone();
                self.select(&e);
                self.reveal = true;
            }
            if let Some(r) = info_r {
                ui.painter().rect_filled(r, 4.0, pal.well);
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(inset)));
                if let Some(p) = self.info_column(&mut c, pal) {
                    answer = Some(Answer::Instruments(p));
                }
            }
            ui.add_space(8.0);
            // a save over a file there already asks first
            if let Some(p) = self.replace.clone() {
                ui.horizontal(|ui| {
                    let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.label(egui::RichText::new(format!("{n} is there already. Replace it?")).color(pal.warn));
                    let yes = ui.button("Replace");
                    shot("Replace", yes.rect);
                    if yes.clicked() {
                        answer = Some(Answer::Pick(p.clone()));
                    }
                    let no = ui.button("Keep it");
                    shot("Keep it", no.rect);
                    if no.clicked() {
                        self.replace = None;
                    }
                });
            } else if let Some(s) = &self.said {
                ui.label(egui::RichText::new(s).color(pal.warn).size(egui_daw::ts(11.0)));
            } else {
                ui.label(dim(" "));
            }
            // laid from the right -- the buttons, the dot files, the kinds of file where there is a
            // choice -- and the name field takes the room they leave
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = !self.name.trim().is_empty();
                let verb = ui.add_enabled(ready, egui::Button::new(self.spec.verb));
                shot(self.spec.verb, verb.rect);
                if verb.clicked() {
                    answer = self.confirm();
                }
                let cancel = ui.button("Cancel");
                shot("Cancel", cancel.rect);
                if cancel.clicked() {
                    answer = Some(Answer::Cancel);
                }
                // framed lit or not, so the pointer on it moves nothing beside it
                let hidden = ui.add(egui::Button::new("Hidden files").selected(self.hidden)).on_hover_text("Show the files and folders whose names begin with a dot");
                shot("Hidden files", hidden.rect);
                if hidden.clicked() {
                    self.hidden = !self.hidden;
                }
                let mut names: Vec<&str> = self.spec.filters.iter().map(|f| f.0).collect();
                if !self.spec.save {
                    names.push("All files");
                }
                if names.len() > 1 {
                    let mut f = self.filter;
                    let kinds = egui_daw::Segmented::new(&mut f, &names).show(ui, pal);
                    shot("kinds", kinds.rect);
                    if f != self.filter {
                        self.set_filter(f);
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label(if self.spec.save { "Save as" } else { "Name" });
                    let r = ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(ui.available_width() - 6.0).margin(egui_daw::FIELD_MARGIN));
                    shot("name", r.rect);
                    if self.fresh && self.spec.save {
                        r.request_focus();
                    }
                    if r.changed() {
                        (self.replace, self.said) = (None, None);
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        answer = self.confirm();
                    }
                });
            });
            // A corner to drag the window larger or smaller by. It stands centred, so it grows by
            // twice the drag each way and the corner stays under the pointer.
            let g = egui_daw::ts(12.0);
            let corner = ui.max_rect().right_bottom() + egui::vec2(pad, pad) * 0.6;
            let grip = Rect::from_min_max(corner - egui::vec2(g, g), corner);
            let r = ui.interact(grip, ui.scope_id().with("files_grip"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeNwSe);
            shot("grip", grip);
            if r.dragged() {
                self.look.size = Some((size + r.drag_delta() * 2.0).clamp(least, room));
            }
            let ink = if r.hovered() || r.dragged() { pal.text } else { pal.text_dim };
            for k in 1..=3 {
                let d = g * k as f32 / 3.0;
                ui.painter().line_segment([corner - egui::vec2(d, 0.0), corner - egui::vec2(0.0, d)], egui::Stroke::new(1.0, ink));
            }
        });
        self.fresh = false;
        answer
    }

    // The extension a save would get: the name's own, or the kind of file chosen's.
    fn target_ext(&self) -> Option<String> {
        Path::new(self.name.trim()).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
            .or_else(|| self.ext().map(str::to_string))
    }

    // Home and its folders, the song's own folder, the recent ones and the drives. Some where one
    // was clicked.
    fn places_column(&self, ui: &mut egui::Ui, pal: &egui_daw::Palette) -> Option<PathBuf> {
        let mut to = None;
        egui::ScrollArea::vertical().id_salt("files_places").show(ui, |ui| {
            let mut group = |ui: &mut egui::Ui, head: &str, items: &[(String, PathBuf)]| {
                if items.is_empty() {
                    return;
                }
                ui.label(egui::RichText::new(head).color(pal.text_dim).size(egui_daw::ts(10.0)));
                for (label, p) in items {
                    let here = *p == self.dir;
                    if ui.selectable_label(here, label).on_hover_text(p.to_string_lossy()).clicked() {
                        to = Some(p.clone());
                    }
                }
                ui.add_space(6.0);
            };
            group(ui, "PLACES", &self.places);
            let recent: Vec<(String, PathBuf)> = self.recent.iter().map(|p| (short_name(p), p.clone())).collect();
            group(ui, "RECENT", &recent);
            group(ui, "DRIVES", &self.drives);
        });
        to
    }

    // The folder's entries: a click picks one out, a double-click goes into a folder or takes a file.
    fn list_column(&mut self, ui: &mut egui::Ui, pal: &egui_daw::Palette, shown: &[usize], row_h: f32) -> (Option<usize>, Option<usize>) {
        let (mut clicked, mut double) = (None, None);
        let w = ui.available_width();
        let (size_w, date_w) = (egui_daw::ts(64.0), egui_daw::ts(118.0));
        let font = egui_daw::prop(12.0);
        // The headings sort by their column, a second click the other way round; the new order is
        // taken at the next pass, so this one's rows are all of one order.
        let (r, _) = ui.allocate_exact_size(egui::vec2(w, row_h), Sense::hover());
        let (name_end, size_end) = (r.right() - size_w - date_w - 12.0, r.right() - date_w - 4.0);
        let left = egui::Align2::LEFT_CENTER;
        for (by, label, cr, align) in [
            (Sort::Name, "Name", Rect::from_min_max(r.min, egui::pos2(name_end, r.max.y)), left),
            (Sort::Size, "Size", Rect::from_min_max(egui::pos2(name_end, r.min.y), egui::pos2(size_end, r.max.y)), egui::Align2::RIGHT_CENTER),
            (Sort::Modified, "Modified", Rect::from_min_max(egui::pos2(size_end + 4.0, r.min.y), r.max), left),
        ] {
            let resp = ui.interact(cr, ui.scope_id().with(("files_head", label)), Sense::click());
            shot(label, cr);
            let on = self.look.sort == by;
            let ink = if on || resp.hovered() { pal.text } else { pal.text_dim };
            let at = if align == left { egui::pos2(cr.left() + 4.0, cr.center().y) } else { egui::pos2(cr.right() - 4.0, cr.center().y) };
            let t = ui.painter().text(at, align, label, egui_daw::prop(11.0), ink);
            if on {
                // a small triangle beside the heading: pointing up, the least first
                let (x, y, s) = (if align == left { t.right() + 7.0 } else { t.left() - 7.0 }, cr.center().y, 3.0);
                let pts = if self.look.down {
                    vec![egui::pos2(x - s, y - s * 0.6), egui::pos2(x + s, y - s * 0.6), egui::pos2(x, y + s * 0.8)]
                } else {
                    vec![egui::pos2(x - s, y + s * 0.6), egui::pos2(x + s, y + s * 0.6), egui::pos2(x, y - s * 0.8)]
                };
                ui.painter().add(egui::Shape::convex_polygon(pts, ink, egui::Stroke::NONE));
            }
            if resp.clicked() {
                // a date sorts newest first, the rest from the least
                (self.look.sort, self.look.down) = if on { (by, !self.look.down) } else { (by, by == Sort::Modified) };
                self.resort = true;
            }
        }
        ui.painter().hline(r.x_range(), r.bottom(), egui::Stroke::new(1.0, pal.line));
        if let Some(why) = &self.unread {
            ui.label(egui::RichText::new(format!("This folder cannot be read: {why}.")).color(pal.warn));
            return (None, None);
        }
        if shown.is_empty() {
            let t = if self.listing.is_some() { "Reading..." } else { "Nothing here of the kind shown." };
            ui.label(egui::RichText::new(t).color(pal.text_dim));
            return (None, None);
        }
        // until a folder gone to is read, the rows are the last one's, where the entry is not
        let reveal = self.listing.is_none() && std::mem::take(&mut self.reveal);
        let mut area = egui::ScrollArea::vertical().id_salt(("files_list", self.dir.clone())).auto_shrink([false, false]);
        if let Some(y) = self.scroll_to.take() {
            area = area.vertical_scroll_offset(y);
        }
        let pitch = row_h + ui.spacing().item_spacing.y;
        // A folder's name in bold, and a file of a kind SIDbase reads marked: every other file is
        // drawn bare, lined up under the names that have an icon.
        let bold = egui_daw::text::bold(ui.ctx(), egui_daw::ts(12.0)).unwrap_or_else(|| font.clone());
        let icon_w = (row_h * 0.75).round();
        let out = area.show_rows(ui, row_h, shown.len(), |ui, range| {
                for k in range {
                    let e = &self.entries[shown[k]];
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(w, row_h), Sense::click());
                    shot(&format!("row:{}", e.name), r);
                    let picked = self.sel.as_ref() == Some(&e.path);
                    if picked {
                        ui.painter().rect_filled(r, 2.0, pal.accent.gamma_multiply(0.45));
                    } else if resp.hovered() {
                        ui.painter().rect_filled(r, 2.0, pal.control_hover);
                    }
                    let p = ui.painter_at(r);
                    let name = if e.dir { format!("{}/", e.name) } else { e.name.clone() };
                    let name_r = Rect::from_min_max(r.min, egui::pos2(r.right() - size_w - date_w - 12.0, r.bottom()));
                    let np = ui.painter_at(name_r);
                    let icon = Rect::from_min_size(egui::pos2(r.left() + 4.0, r.center().y - icon_w * 0.5), egui::vec2(icon_w, icon_w));
                    let drawn = kind(e);
                    if let Some(k) = drawn {
                        let ink = if e.dir { pal.text } else { pal.accent_lit };
                        self.kinds[k].draw_stroked(&np, icon, ink, icon_w / 12.0);
                    }
                    let f = if e.dir { bold.clone() } else { font.clone() };
                    np.text(egui::pos2(icon.right() + 6.0, r.center().y), egui::Align2::LEFT_CENTER, name, f, pal.text);
                    if !e.dir {
                        p.text(egui::pos2(r.right() - date_w - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, size_text(e.size), font.clone(), pal.text_dim);
                    }
                    if let Some(t) = e.modified {
                        let s = chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string();
                        p.text(egui::pos2(r.right() - date_w, r.center().y), egui::Align2::LEFT_CENTER, s, font.clone(), pal.text_dim);
                    }
                    if resp.double_clicked() {
                        double = Some(k);
                    } else if resp.clicked() {
                        clicked = Some(k);
                    }
                }
            });
        // An entry picked by a key may be past the rows drawn, which only the ones in view are: the
        // next pass scrolls it into view.
        if reveal {
            if let Some(k) = self.sel.as_ref().and_then(|s| shown.iter().position(|&i| self.entries[i].path == *s)) {
                let (top, seen) = (k as f32 * pitch, out.inner_rect.height());
                let at = out.state.clamped_offset().y;
                if top < at {
                    self.scroll_to = Some(top);
                } else if top + pitch > at + seen {
                    self.scroll_to = Some(top + pitch - seen);
                }
                if self.scroll_to.is_some() {
                    ui.ctx().request_repaint();
                }
            }
        }
        (clicked, double)
    }

    // What the file picked out holds: a song's title, author, length and instruments, the format,
    // title and author of a song to import, an instrument file's instruments. Some where a song's instruments
    // were asked for.
    fn info_column(&self, ui: &mut egui::Ui, pal: &egui_daw::Palette) -> Option<PathBuf> {
        let Some((path, info)) = &self.info else { return None };
        let mut asked = None;
        let dim = |t: String| egui::RichText::new(t).color(pal.text_dim).size(egui_daw::ts(11.0));
        egui::ScrollArea::vertical().id_salt("files_info").show(ui, |ui| {
            ui.set_width(ui.available_width());
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match info {
                None => {
                    ui.label(egui::RichText::new(&file).strong());
                    ui.label(dim("Looking...".into()));
                }
                Some(Info::Unreadable(why)) => {
                    ui.label(egui::RichText::new(&file).strong());
                    ui.label(egui::RichText::new(why).color(pal.warn).size(egui_daw::ts(11.0)));
                }
                Some(Info::Song(s)) => {
                    ui.label(egui::RichText::new(&file).strong().size(egui_daw::ts(13.0)));
                    ui.add_space(6.0);
                    // what a SID player shows, as the Export page's The file sets it
                    ui.label(egui::RichText::new("THE FILE").color(pal.text_dim).size(egui_daw::ts(10.0)));
                    egui::Grid::new("files_psid").num_columns(2).spacing([egui_daw::ts(10.0), 2.0]).show(ui, |ui| {
                        for (label, v) in [("Title", &s.title), ("Author", &s.author), ("Released", &s.released)] {
                            ui.label(dim(label.to_string()));
                            if v.is_empty() {
                                ui.label(dim("-".into()));
                            } else {
                                ui.label(v.as_str());
                            }
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    let length = s.seconds.map_or("its length cannot be told".to_string(), |t| {
                        let t = t.round() as u64;
                        format!("{}:{:02}", t / 60, t % 60)
                    });
                    ui.label(dim(format!("{length} at {:.1} BPM", s.bpm)));
                    let chip = if s.model == sidcore::song::SID_MODEL_6581 { "6581" } else { "8580" };
                    let from = match origin_name(s.origin) {
                        Some(o) if s.origin != sidcore::song::ORIGIN_SIDBASE => format!("{chip}, from {o}"),
                        _ => chip.to_string(),
                    };
                    ui.label(dim(from));
                    ui.add_space(6.0);
                    // heard from its start without opening it, the song in the editor pausing
                    if !self.spec.save {
                        let (playing, failed) = sidcore::file_play_state();
                        let on = playing.as_ref() == Some(path);
                        let r = ui.button(if on { "Stop" } else { "Play" })
                            .on_hover_text(if on { "Stop it" } else { "Hear it without opening it" });
                        shot("Play", r.rect);
                        if r.clicked() {
                            if on {
                                sidcore::file_play_stop();
                            } else {
                                sidcore::file_play(path.clone());
                            }
                        }
                        if let Some((_, why)) = failed.filter(|f| f.0 == *path) {
                            ui.label(egui::RichText::new(format!("It does not play: {why}")).color(pal.warn).size(egui_daw::ts(11.0)));
                        }
                        // the reason, from the thread that found it, without waiting for the pointer
                        if playing.is_some() {
                            ui.ctx().request_repaint_after(Duration::from_millis(250));
                        }
                        ui.add_space(6.0);
                    }
                    let n = s.instruments.len();
                    ui.label(format!("{n} instrument{}", if n == 1 { "" } else { "s" }));
                    if self.spec.instruments && n > 0 {
                        let r = ui.button("Load instruments from this song...").on_hover_text("Take only its instruments, over the open one, and leave the open song as it is");
                        shot("Load instruments from this song...", r.rect);
                        if r.clicked() {
                            asked = Some(path.clone());
                        }
                    }
                    for (i, name) in s.instruments.iter().enumerate() {
                        ui.label(egui::RichText::new(format!("{i:02X} {}", if name.is_empty() { "(unnamed)" } else { name })).monospace().size(egui_daw::ts(11.0)));
                    }
                }
                Some(Info::Import(m)) => {
                    let title = if m.title.is_empty() { file.clone() } else { m.title.clone() };
                    ui.label(egui::RichText::new(title).strong().size(egui_daw::ts(13.0)));
                    if !m.author.is_empty() {
                        ui.label(&m.author);
                    }
                    if let Some(midi) = &m.midi {
                        let n = midi.parts.len();
                        ui.label(dim(format!("A MIDI file of {n} part{}, at {:.2} BPM", if n == 1 { "" } else { "s" }, midi.bpm)));
                        for p in &midi.parts {
                            ui.label(egui::RichText::new(format!("{}: {} notes", p.name, p.notes)).size(egui_daw::ts(11.0)));
                        }
                    } else {
                        let kind = m.format.name();
                        ui.label(dim(format!("A {kind} song{}", if m.subtunes > 1 { format!(", {} subtunes", m.subtunes) } else { String::new() })));
                    }
                }
                Some(Info::Instruments(names)) => {
                    ui.label(egui::RichText::new(&file).strong());
                    let n = names.len();
                    ui.label(format!("{n} instrument{}", if n == 1 { "" } else { "s" }));
                    for (i, name) in names.iter().enumerate() {
                        ui.label(egui::RichText::new(format!("{i:02X} {}", if name.is_empty() { "(unnamed)" } else { name })).monospace().size(egui_daw::ts(11.0)));
                    }
                }
            }
        });
        asked
    }
}

// Folders first, then files, each by the column chosen, the way round asked, ties by name. A folder's
// size is not counted, so by size the folders stand in name order.
fn sort_entries(v: &mut [Entry], by: Sort, down: bool) {
    v.sort_by(|a, b| {
        let name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
        b.dir.cmp(&a.dir).then_with(|| {
            let o = match by {
                Sort::Name => name(),
                Sort::Size => a.size.cmp(&b.size).then_with(name),
                Sort::Modified => a.modified.cmp(&b.modified).then_with(name),
            };
            if down { o.reverse() } else { o }
        })
    });
}

// An icon button for the window's top row, faded and deaf where it has nothing to do.
fn nav(ui: &mut egui::Ui, pal: &egui_daw::Palette, icon: &egui_daw::SvgIcon, on: bool, tip: &'static str) -> bool {
    let r = ui.add_enabled_ui(on, |ui| {
        if !on {
            ui.multiply_opacity(0.35);
        }
        egui_daw::IconButton::new(icon).framed().size(26.0).show(ui, pal).on_hover_text(tip)
    })
    .inner;
    shot(tip, r.rect);
    r.clicked()
}

fn shot(_: &str, _: Rect) {}

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

// The files SIDbase reads: songs, its own and the trackers' and MIDI files it imports, and
// instrument files.
// How long the search box stays with nothing typed in it, in seconds.
const SEARCH_IDLE: f64 = 5.0;

fn search_id() -> egui::Id {
    egui::Id::unique("files_search")
}

const SONGS: &[&str] = &["sidbase", "sng", "sf2", "swm", "mid", "midi"];
const INSTRUMENTS: &[&str] = &["sidins", "ins"];

// The icon an entry is drawn with, an index into `Browser::kinds`: None for a file SIDbase does not read.
fn kind(e: &Entry) -> Option<usize> {
    if e.dir {
        Some(0)
    } else if has_ext(&e.path, SONGS) {
        Some(1)
    } else if has_ext(&e.path, INSTRUMENTS) {
        Some(2)
    } else {
        None
    }
}

fn origin_name(o: u8) -> Option<&'static str> {
    use sidcore::song::*;
    match o {
        ORIGIN_SIDBASE => Some("SIDbase"),
        ORIGIN_NATIVE => Some("CensorEd"),
        ORIGIN_GT => Some("GoatTracker"),
        ORIGIN_SF2 => Some("SidFactory2"),
        ORIGIN_SW => Some("SID-Wizard"),
        _ => None,
    }
}

// What the panel says about a file, by its extension. Read on a thread: a song is packed to time it.
fn look_into(path: &Path) -> Info {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !has_ext(path, SONGS) && !has_ext(path, INSTRUMENTS) {
        return Info::Unreadable("SIDbase does not look into this kind of file.".into());
    }
    let raw = match std::fs::read(path) {
        Ok(r) => r,
        Err(e) => return Info::Unreadable(format!("It cannot be read: {e}.")),
    };
    match ext.as_str() {
        "sidbase" => match std::str::from_utf8(&raw).map_err(|e| e.to_string()).and_then(sidcore::file_info) {
            Ok(i) => Info::Song(i),
            Err(e) => Info::Unreadable(format!("Not a song SIDbase can open: {e}.")),
        },
        "sidins" | "ins" => match sidcore::instfile::read_instruments(&raw) {
            Ok(v) => Info::Instruments(v.into_iter().map(|d| d.name).collect()),
            Err(e) => Info::Unreadable(format!("Not an instrument file SIDbase can read: {e}.")),
        },
        _ => match sidcore::import::peek(&raw) {
            Ok(p) => Info::Import(p),
            Err(e) => Info::Unreadable(format!("Not a song SIDbase can import: {e}.")),
        },
    }
}

fn size_text(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{} KB", n.div_ceil(1024)),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

fn short_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

// The folder's path as the parts a click goes back to, the drive or the root first.
fn segments(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut at = PathBuf::new();
    for c in dir.components() {
        at.push(c);
        match c {
            // a drive's root follows its letter in one part
            Component::RootDir if !out.is_empty() => {
                if let Some(last) = out.last_mut() {
                    last.1 = at.clone();
                }
            }
            Component::RootDir => out.push(("/".into(), at.clone())),
            _ => out.push((c.as_os_str().to_string_lossy().into_owned(), at.clone())),
        }
    }
    out
}

// `segments`' names as a shell prompt shortens a path: each folder to the shortest start of its
// name no other folder beside it begins with. The root, the first folder in it and the last part
// stay whole.
fn short_parts(dir: &Path) -> Vec<String> {
    let parts = segments(dir);
    let last = parts.len().saturating_sub(1);
    parts.iter().enumerate().map(|(k, (name, p))| {
        if k < 2 || k == last {
            return name.clone();
        }
        let others: Vec<String> = p.parent().and_then(|up| std::fs::read_dir(up).ok()).map(|rd| rd.flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink() && e.path().is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        unique_start(name, &others)
    }).collect()
}

// The shortest start of `name` that none of `others` but itself begins with -- all of it where
// another begins with the whole name.
fn unique_start(name: &str, others: &[String]) -> String {
    name.char_indices().map(|(i, c)| &name[..i + c.len_utf8()])
        .find(|s| others.iter().all(|o| o == name || !o.starts_with(s)))
        .unwrap_or(name).to_string()
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).filter(|p| p.is_dir())
}

// Home and the folders a desktop gives it -- the ones its user-dirs file says, where there is one --
// and the open song's own folder.
fn places(song_dir: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let Some(h) = home() else { return out };
    out.push(("Home".to_string(), h.clone()));
    let xdg = user_dirs(&h);
    for (label, key) in [("Desktop", "XDG_DESKTOP_DIR"), ("Documents", "XDG_DOCUMENTS_DIR"), ("Music", "XDG_MUSIC_DIR"), ("Downloads", "XDG_DOWNLOAD_DIR")] {
        let p = xdg.iter().find(|(k, _)| k == key).map(|(_, p)| p.clone())
            .or_else(|| Some(h.join(label)).filter(|p| p.is_dir()))
            .or_else(|| Some(h.join("OneDrive").join(label)).filter(|p| p.is_dir()));
        if let Some(p) = p.filter(|p| p.is_dir() && *p != h) {
            out.push((label.to_string(), p));
        }
    }
    if let Some(d) = song_dir {
        out.push(("This song's folder".to_string(), d.to_path_buf()));
    }
    out
}

// `user-dirs.dirs`, where the desktop keeps the folders it names: `XDG_MUSIC_DIR="$HOME/Music"`.
fn user_dirs(home: &Path) -> Vec<(String, PathBuf)> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let Ok(text) = std::fs::read_to_string(base.join("user-dirs.dirs")) else { return Vec::new() };
    text.lines().filter_map(|l| {
        let (k, v) = l.split_once('=')?;
        let v = v.trim().trim_matches('"');
        let p = match v.strip_prefix("$HOME") {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(v),
        };
        Some((k.trim().to_string(), p))
    }).collect()
}

// The drives and the folders kept as bookmarks, found on a thread: a drive that is not there, or a
// share gone away, can keep a look at it waiting for seconds.
fn find_drives() -> mpsc::Receiver<(Vec<(String, PathBuf)>, Vec<(String, PathBuf)>)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out: Vec<(String, PathBuf)> = Vec::new();
        if cfg!(windows) {
            for c in b'C'..=b'Z' {
                let p = PathBuf::from(format!("{}:\\", c as char));
                if p.is_dir() {
                    out.push((format!("{}:", c as char), p));
                }
            }
        } else {
            out.push(("/".to_string(), PathBuf::from("/")));
            let user = std::env::var("USER").unwrap_or_default();
            let roots: Vec<PathBuf> = if cfg!(target_os = "macos") {
                vec![PathBuf::from("/Volumes")]
            } else {
                vec![PathBuf::from("/media").join(&user), PathBuf::from("/run/media").join(&user), PathBuf::from("/mnt")]
            };
            for r in roots {
                if let Ok(rd) = std::fs::read_dir(&r) {
                    for e in rd.flatten() {
                        if e.path().is_dir() {
                            out.push((e.file_name().to_string_lossy().into_owned(), e.path()));
                        }
                    }
                }
            }
        }
        let marks = home().map_or_else(Vec::new, |h| bookmarks(&h));
        let _ = tx.send((out, marks));
    });
    rx
}

// The folders a GTK file manager keeps as bookmarks: `file:///home/me/My%20songs songs` a line.
fn bookmarks(home: &Path) -> Vec<(String, PathBuf)> {
    let Ok(text) = std::fs::read_to_string(home.join(".config/gtk-3.0/bookmarks")) else { return Vec::new() };
    text.lines().filter_map(|l| {
        let (uri, label) = l.split_once(' ').map_or((l, None), |(u, n)| (u, Some(n)));
        let p = PathBuf::from(unescape(uri.strip_prefix("file://")?));
        p.is_dir().then(|| (label.map_or_else(|| short_name(&p), str::to_string), p))
    }).collect()
}

// A file URI's %XX bytes back to the bytes they stand for.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

