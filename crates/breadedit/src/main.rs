//! The text editor for Bread OS. The text is held and saved by
//! `breadedit-engine`.

mod doc;
mod keep;
mod keys;
mod look;
mod one;

use std::{
    cell::RefCell,
    ops::Range,
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

use breadedit_engine::{
    Colours, Encoding, Find, Problem, Spelling, Stamp, dictionary, find_all, replacements,
};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, Timer, TimerMode, VecModel};

use doc::{Doc, marked, pieces};
use keep::{Kept, Open, Session, Settings, Task};

slint::include_modules!();

const USAGE: &str = "Usage: breadedit [FILE]...

Opens the files, or what was open the last time.";

/// No more than this is lost if the power goes.
const DRAFT: Duration = Duration::from_secs(1);
/// Drawing waits no longer than this for the colours of code.
const COLOURS: Duration = Duration::from_millis(8);
/// Clicks this near to each other count as one.
const CLICKS: Duration = Duration::from_millis(400);

/// What a question is about.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    Close(u64),
    Changed(u64),
    Encoding(u64),
    Quit,
}

/// What a line of the menu does.
enum Does {
    Change(Range<usize>, String),
    Learn(String),
    Command(&'static str),
}

struct App {
    kept: Kept,
    settings: Settings,
    docs: Vec<Doc>,
    current: usize,
    next: u64,
    ask: Option<Ask>,
    /// The tab goes once it is saved.
    closing: Option<u64>,
    closed: Vec<PathBuf>,
    find: Find,
    finds: Vec<Range<usize>>,
    /// The text that `finds` are of.
    finds_of: Option<(u64, u64)>,
    /// How often, when and where was clicked.
    click: (u32, Instant, usize),
    /// What the click selected, which dragging adds to.
    grab: Range<usize>,
    timer: Timer,
    /// Asks again for colours that took too long.
    colouring: Timer,
    spelling: Option<Spelling>,
    menu: Vec<Does>,
}

type Shared = Rc<RefCell<App>>;

fn model<T: Clone + 'static>(all: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(all))
}

impl App {
    fn doc(&mut self) -> &mut Doc {
        &mut self.docs[self.current]
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.docs.iter().position(|d| d.id == id)
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    fn add_new(&mut self) {
        let id = self.id();
        self.docs.push(Doc::new(id));
        self.current = self.docs.len() - 1;
    }

    fn open(&mut self, path: &Path) -> Result<(), String> {
        let path = std::fs::canonicalize(path)
            .or_else(|_| std::path::absolute(path))
            .map_err(|e| e.to_string())?;
        if let Some(n) = self.docs.iter().position(|d| d.path.as_ref() == Some(&path)) {
            self.current = n;
            return Ok(());
        }
        let id = self.id();
        let doc = Doc::open(id, &path).map_err(|why| format!("{}: {why}", path.display()))?;
        // An empty new text has done its duty.
        if self.docs.get(self.current).is_some_and(Doc::is_blank) {
            let old = std::mem::replace(&mut self.docs[self.current], doc);
            self.kept.give(Task::Forget(old.id));
        } else {
            self.docs.push(doc);
            self.current = self.docs.len() - 1;
        }
        Ok(())
    }

    /// What was open the last time, and every draft whatever the session says.
    fn restore(&mut self) -> Result<(), String> {
        let (mut drafts, next) = self.kept.drafts().map_err(|e| e.to_string())?;
        self.next = next;
        let session = self.kept.session();
        let mut current = None;
        for (n, open) in session.open.iter().enumerate() {
            let draft = open
                .draft
                .and_then(|id| drafts.iter().position(|(d, _)| *d == id));
            if let Some(at) = draft {
                let (id, draft) = drafts.remove(at);
                self.docs.push(Doc::recovered(id, draft));
            } else if let Some(path) = open.path.as_ref().filter(|p| p.exists()) {
                let id = self.id();
                // One that cannot be read now is not worth a complaint.
                let Ok(mut doc) = Doc::open(id, path) else {
                    continue;
                };
                doc.text.select(open.cursor, open.cursor);
                self.docs.push(doc);
            } else {
                continue;
            }
            if n == session.current {
                current = Some(self.docs.len() - 1);
            }
        }
        for (id, draft) in drafts {
            self.docs.push(Doc::recovered(id, draft));
        }
        self.current = current.unwrap_or(0);
        Ok(())
    }

    fn save_session(&self) {
        let open = self.docs.iter().filter(|d| !d.is_blank()).map(|d| Open {
            path: d.path.clone(),
            draft: d.drafted.map(|_| d.id),
            cursor: d.text.selection().head,
        });
        let blank = self.docs[..self.current].iter().filter(|d| d.is_blank()).count();
        let session = Session {
            open: open.collect(),
            current: self.current - blank,
        };
        // It only costs the user a click, and drafts are found without it.
        if let Err(why) = self.kept.save_session(&session) {
            eprintln!("breadedit: the open files are not remembered: {why}");
        }
    }

    /// Give every change that is not kept yet to the thread that keeps them.
    fn keep_drafts(&mut self) {
        let mut any = false;
        for doc in &mut self.docs {
            let version = doc.text.version();
            if doc.text.is_changed() && !doc.is_blank() {
                if doc.drafted != Some(version) {
                    self.kept.give(Task::Keep(doc.id, Box::new(doc.draft())));
                    any |= doc.drafted.replace(version).is_none();
                }
            } else if doc.drafted.take().is_some() {
                self.kept.give(Task::Forget(doc.id));
                any = true;
            }
        }
        if any {
            self.save_session();
        }
    }

    fn look_for(&mut self) -> Result<(), String> {
        let doc = &self.docs[self.current];
        let of = (doc.id, doc.text.version());
        if self.finds_of == Some(of) {
            return Ok(());
        }
        self.finds = Vec::new();
        self.finds_of = Some(of);
        if !self.find.what.is_empty() {
            self.finds = find_all(&doc.text.rope().to_string(), &self.find)?;
        }
        Ok(())
    }

    fn found(&mut self) -> Option<usize> {
        let range = self.doc().text.selection().range();
        self.finds
            .binary_search_by_key(&range.start, |f| f.start)
            .ok()
            .filter(|n| self.finds[*n] == range)
    }

    /// Select the next one, or the one before, or the nearest if `by` is 0.
    fn go_to_find(&mut self, by: i32) {
        if self.finds.is_empty() {
            return;
        }
        let range = self.doc().text.selection().range();
        let last = self.finds.len() - 1;
        let n = match by {
            ..0 => self
                .finds
                .partition_point(|f| f.start < range.start)
                .checked_sub(1)
                .unwrap_or(last),
            0 => self.finds.partition_point(|f| f.start < range.start),
            _ => {
                let place = if range.is_empty() {
                    range.start
                } else {
                    range.start + 1
                };
                self.finds.partition_point(|f| f.start < place)
            }
        };
        let find = self.finds[if n > last { 0 } else { n }].clone();
        self.doc().text.select(find.start, find.end);
        self.doc().reveal();
    }
}

fn home(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_ref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Put everything that can change on the window.
fn draw(window: &Editor, app: &Shared) {
    let mut app = app.borrow_mut();
    let app = &mut *app;
    let bar = window.get_bar();
    let finding = (bar == 1 || bar == 2) && !app.find.what.is_empty();
    let found = if finding { app.look_for() } else { Ok(()) };
    let which = if finding { app.found() } else { None };
    window.set_found(
        match (&found, which) {
            _ if !finding => String::new(),
            (Err(_), _) => "Not a pattern".into(),
            _ if app.finds.is_empty() => "None".into(),
            (_, Some(n)) => format!("{} of {}", n + 1, app.finds.len()),
            _ => app.finds.len().to_string(),
        }
        .into(),
    );

    let settings = &app.settings;
    window.global::<Theme>().set_text_editor(settings.size as f32);
    window.set_wrap(settings.wrap);
    window.set_numbers(settings.numbers);
    window.set_spaces(settings.spaces);
    window.set_spelling(settings.spelling);
    window.set_tab_width(settings.tab as i32);
    window.set_tabs(model(
        app.docs
            .iter()
            .map(|d| Tab {
                title: d.title().into(),
                changed: d.text.is_changed() && !d.is_blank(),
            })
            .collect(),
    ));
    window.set_current(app.current as i32);

    let doc = &mut app.docs[app.current];
    let view = &mut doc.view;
    let turned = view.columns != window.get_columns() as usize || view.wrap != settings.wrap;
    view.columns = window.get_columns() as usize;
    view.rows = window.get_rows() as usize;
    view.wrap = settings.wrap;
    view.tab = settings.tab;
    if turned {
        view.left = if view.wrap { 0 } else { view.left };
    }
    let rope = doc.text.rope();
    let selection = doc.text.selection();
    let (cursor, column) = view.find(rope, selection.head);
    // One is cut off at the top and one at the bottom.
    let mut more = view.clone();
    more.rows += 2;
    let shown = more.shown(rope);
    let first = shown.first().map_or(0, |s| s.spot.line);
    let end = shown.last().map_or(0, |s| s.spot.line + 1);
    let brackets = doc.text.brackets().filter(|_| selection.is_empty());
    let (spans, certain) = doc.spans(first..end, COLOURS);
    let (view, rope) = (&doc.view, doc.text.rope());
    if !certain {
        let weak = window.as_weak();
        app.colouring.start(TimerMode::Repeated, COLOURS, move || {
            if let Some(window) = weak.upgrade() {
                with_app(|app| read_on(&window, app, first));
            }
        });
    } else {
        app.colouring.stop();
    }
    let prose = doc.colours.as_ref().is_none_or(Colours::is_prose);
    let spelling = app.spelling.as_ref();
    let mut wrong: (usize, Vec<Range<usize>>) = (usize::MAX, Vec::new());
    let seen = view.left..if view.wrap {
        usize::MAX
    } else {
        view.left + view.columns + 2
    };
    let finds: &[Range<usize>] = if finding { &app.finds } else { &[] };
    let lines = shown.iter().enumerate().map(|(n, row)| {
        let start = rope.line_to_char(row.spot.line);
        let last = shown.get(n + 1).is_none_or(|next| next.spot.row == 0);
        let mut marks = Vec::new();
        let mut mark = |range: &Range<usize>, kind: i32| {
            if let Some((from, width)) = marked(range, start, &row.row, last) {
                marks.push(Mark {
                    from: from as i32 - view.left as i32,
                    width: width as i32,
                    kind,
                });
            }
        };
        let (from, to) = (start + row.row.range.start, start + row.row.range.end);
        let near = finds.partition_point(|f| f.end <= from);
        for (n, find) in finds
            .iter()
            .enumerate()
            .skip(near)
            .take_while(|(_, f)| f.start < to)
        {
            mark(find, if Some(n) == which { 2 } else { 1 });
        }
        for place in brackets.iter().flat_map(|(a, b)| [*a, *b]) {
            // The start of the next row is the end of this one too.
            if (from..to).contains(&place) {
                mark(&(place..place + 1), 3);
            }
        }
        if let Some(spelling) = spelling {
            if wrong.0 != row.spot.line {
                let text = rope.line(row.spot.line).to_string();
                let spans = spans.get(row.spot.line - first).map(|s| s.as_slice());
                wrong = (row.spot.line, spelling.wrong(&text, spans, prose));
            }
            for word in &wrong.1 {
                let word = start + word.start..start + word.end;
                // It may not be finished yet.
                if word.end != selection.head && word.start <= to && word.end > from {
                    mark(&word, 4);
                }
            }
        }
        if which.is_none() {
            mark(&selection.range(), 0);
        }
        Line {
            number: if row.spot.row == 0 {
                (row.spot.line + 1).to_string()
            } else {
                String::new()
            }
            .into(),
            current: row.spot.line == cursor.line && selection.is_empty(),
            pieces: model(
                pieces(
                    &row.text,
                    &row.row,
                    seen.clone(),
                    spans.get(row.spot.line - first).map_or(&[], |s| s),
                )
                .into_iter()
                .map(|(text, column, kind)| Piece {
                    kind: kind as i32,
                    text: text.into(),
                    column: column as i32 - view.left as i32,
                })
                .collect(),
            ),
            marks: model(marks),
        }
    });
    window.set_lines(model(lines.collect()));
    let row = shown.iter().position(|s| s.spot == cursor);
    let inside = column >= view.left && (view.wrap || column <= view.left + view.columns);
    window.set_cursor_row(row.filter(|_| inside).map_or(-1, |n| n as i32));
    window.set_cursor_column(column as i32 - view.left as i32);
    window.set_shift(doc.over * window.get_row_height());
    let all = rope.len_lines();
    window.set_digits(all.to_string().len() as i32);
    // By lines, since the rows of the whole text are not known.
    let last = all.saturating_sub(view.rows);
    let is_all = view.top.line == 0 && view.top.row == 0 && shown.len() <= view.rows;
    window.set_bar_size(if is_all {
        1.0
    } else {
        (view.rows as f32 / all as f32).min(0.98)
    });
    window.set_bar_from(if last == 0 {
        0.0
    } else {
        (view.top.line as f32 / last as f32).min(1.0)
    });
    window.set_empty(doc.text.is_empty());
    let place = match &doc.path {
        Some(path) => home(path),
        None if doc.text.is_empty() => String::new(),
        None => "Not saved in a file yet, but kept if you close the window".into(),
    };
    window.set_status(place.into());
    let line = rope.char_to_line(selection.head);
    let in_line = selection.head - rope.line_to_char(line) + 1;
    let mut about = format!("Line {}, column {in_line}  ·  {}", line + 1, doc.about());
    if !selection.is_empty() {
        about = format!("{} selected  ·  {about}", selection.range().len());
    }
    window.set_about(about.into());
}

/// Read a little more of the code, and draw once it is enough.
fn read_on(window: &Editor, app: &Shared, line: usize) {
    let done = {
        let mut app = app.borrow_mut();
        let doc = app.doc();
        let rope = doc.text.rope();
        doc.colours.as_mut().is_none_or(|c| c.go_on(rope, line, COLOURS))
    };
    if done {
        draw(window, app);
    }
}

/// After the text may have changed.
fn changed(window: &Editor, app: &Shared) {
    draw(window, app);
    let running = app.borrow().timer.running();
    if !running {
        let weak = Rc::downgrade(app);
        app.borrow().timer.start(TimerMode::SingleShot, DRAFT, move || {
            if let Some(app) = weak.upgrade() {
                app.borrow_mut().keep_drafts();
            }
        });
    }
}

fn say(window: &Editor, what: impl Into<slint::SharedString>) {
    window.set_message(what.into());
}

fn ask(window: &Editor, app: &Shared, what: Ask, title: String, note: &str, answers: &[&str]) {
    app.borrow_mut().ask = Some(what);
    window.set_ask_note(note.into());
    window.set_answers(model(answers.iter().map(|a| (*a).into()).collect()));
    window.set_ask(title.into());
}

fn open_all(window: &Editor, app: &Shared, paths: &[PathBuf]) {
    for path in paths {
        if let Err(why) = app.borrow_mut().open(path) {
            say(window, why);
        }
    }
    app.borrow().save_session();
    changed(window, app);
}

/// Let the user choose a file, and go on once that is done.
fn choose_file(
    window: &Editor,
    ask: impl FnOnce() -> Vec<PathBuf> + Send + 'static,
    then: impl FnOnce(&Editor, Vec<PathBuf>) + Send + 'static,
) {
    let window = window.as_weak();
    std::thread::spawn(move || {
        let chosen = ask();
        let _ = window.upgrade_in_event_loop(move |window| then(&window, chosen));
    });
}

thread_local! {
    /// For what comes back from another thread.
    static APP: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

fn with_app(then: impl FnOnce(&Shared)) {
    let app = APP.with_borrow(Clone::clone);
    if let Some(app) = app {
        then(&app);
    }
}

fn folder(app: &Shared) -> Option<PathBuf> {
    let mut app = app.borrow_mut();
    app.doc()
        .path
        .as_ref()
        .and_then(|p| p.parent())
        .map(Path::to_owned)
}

fn choose_open(window: &Editor, app: &Shared) {
    let folder = folder(app);
    let ask = move || {
        let mut dialog = rfd::FileDialog::new().set_title("Open");
        if let Some(folder) = folder {
            dialog = dialog.set_directory(folder);
        }
        dialog.pick_files().unwrap_or_default()
    };
    choose_file(window, ask, |window, paths| {
        if !paths.is_empty() {
            with_app(|app| open_all(window, app, &paths));
        }
    });
}

fn save_as(window: &Editor, app: &Shared, id: u64) {
    let folder = folder(app);
    let name = {
        let app = app.borrow();
        let Some(n) = app.index(id) else { return };
        let title = app.docs[n].title().replace('/', "-");
        if app.docs[n].path.is_some() {
            title
        } else {
            format!("{title}.txt")
        }
    };
    let ask = move || {
        let mut dialog = rfd::FileDialog::new().set_title("Save").set_file_name(name);
        if let Some(folder) = folder {
            dialog = dialog.set_directory(folder);
        }
        dialog.save_file().into_iter().collect()
    };
    choose_file(window, ask, move |window, paths| {
        with_app(|app| match paths.first() {
            // Whether to replace what is there was asked by the dialog.
            Some(path) => match Stamp::of(path) {
                Ok(known) => write(window, app, id, path, known.as_ref()),
                Err(why) => say(window, format!("Not saved. {why}")),
            },
            None => app.borrow_mut().closing = None,
        });
    });
}

fn write(window: &Editor, app: &Shared, id: u64, path: &Path, known: Option<&Stamp>) {
    let Some(n) = app.borrow().index(id) else { return };
    let done = app.borrow_mut().docs[n].save(path, known);
    match done {
        Ok(()) => {
            say(window, "");
            let closes = {
                let mut app = app.borrow_mut();
                app.keep_drafts();
                app.save_session();
                app.closing.take() == Some(id)
            };
            if closes {
                close(window, app, id);
            }
            draw(window, app);
        }
        Err(Problem::Changed) => ask(
            window,
            app,
            Ask::Changed(id),
            "Another program changed this file".into(),
            "Saving now would write over those changes. Save as another file to keep both.",
            &["Save as…", "Write over it", "Read it again"],
        ),
        Err(Problem::CannotWrite(c)) => ask(
            window,
            app,
            Ask::Encoding(id),
            format!("This file cannot hold \"{c}\""),
            "It is in an old encoding that has no such character. Unicode has all of them.",
            &["Save as Unicode"],
        ),
        Err(why) => {
            app.borrow_mut().closing = None;
            say(window, format!("Not saved. {why}"));
        }
    }
}

fn save(window: &Editor, app: &Shared, id: u64) {
    let place = {
        let app = app.borrow();
        let Some(n) = app.index(id) else { return };
        app.docs[n].path.clone().map(|p| (p, app.docs[n].stamp.clone()))
    };
    match place {
        Some((path, stamp)) => write(window, app, id, &path, stamp.as_ref()),
        None => save_as(window, app, id),
    }
}

/// Close a text that is safe, or that the user gave up.
fn close(window: &Editor, app: &Shared, id: u64) {
    {
        let mut app = app.borrow_mut();
        let Some(n) = app.index(id) else { return };
        let doc = app.docs.remove(n);
        app.kept.give(Task::Forget(id));
        app.closed.extend(doc.path);
        if app.docs.is_empty() {
            app.add_new();
        }
        if app.current > n || app.current >= app.docs.len() {
            app.current -= 1;
        }
        app.save_session();
    }
    draw(window, app);
}

fn shut(window: &Editor, app: &Shared, n: usize) {
    let (id, title, safe) = {
        let app = app.borrow();
        let Some(doc) = app.docs.get(n) else { return };
        (doc.id, doc.title(), !doc.text.is_changed() || doc.is_blank())
    };
    if safe {
        close(window, app, id);
        return;
    }
    app.borrow_mut().current = n;
    draw(window, app);
    let note = "Your changes are gone for good if you do not save them.";
    ask(
        window,
        app,
        Ask::Close(id),
        format!("Save \"{title}\"?"),
        note,
        &["Save", "Throw away"],
    );
}

fn answer(window: &Editor, app: &Shared, n: i32) {
    window.set_ask("".into());
    window.invoke_begin();
    let Some(asked) = app.borrow_mut().ask.take() else {
        return;
    };
    match (asked, n) {
        (Ask::Close(id), 0) => {
            app.borrow_mut().closing = Some(id);
            save(window, app, id);
        }
        (Ask::Close(id), 1) => close(window, app, id),
        (Ask::Changed(id), 0) => save_as(window, app, id),
        (Ask::Changed(id), 1) => {
            let path = app
                .borrow()
                .index(id)
                .and_then(|n| app.borrow().docs[n].path.clone());
            let Some(path) = path else { return };
            match Stamp::of(&path) {
                Ok(known) => write(window, app, id, &path, known.as_ref()),
                Err(why) => say(window, format!("Not saved. {why}")),
            }
        }
        (Ask::Changed(id), 2) => {
            app.borrow_mut().closing = None;
            let index = app.borrow().index(id);
            let done = index.map(|n| app.borrow_mut().docs[n].reload());
            if let Some(Err(why)) = done {
                say(window, why.to_string());
            }
            changed(window, app);
        }
        (Ask::Encoding(id), 0) => {
            if let Some(n) = app.borrow().index(id) {
                app.borrow_mut().docs[n].format.encoding = Encoding::Utf8;
            }
            save(window, app, id);
        }
        (Ask::Quit, 0) => {
            let _ = slint::quit_event_loop();
        }
        _ => app.borrow_mut().closing = None,
    }
}

/// Whether the window may go. What is not saved in a file is kept as a draft.
fn may_quit(window: &Editor, app: &Shared) -> bool {
    let safe = {
        let mut app = app.borrow_mut();
        app.keep_drafts();
        app.save_session();
        app.kept.finish()
    };
    if !safe {
        let note = "What is not saved in a file is lost if you close the window now.";
        ask(
            window,
            app,
            Ask::Quit,
            "Your changes could not be kept".into(),
            note,
            &["Close anyway"],
        );
    }
    safe
}

/// Another program may have written to the file meanwhile.
fn came_back(window: &Editor, app: &Shared) {
    let said = {
        let mut app = app.borrow_mut();
        let doc = app.doc();
        let Some(path) = &doc.path else { return };
        // One that is gone is still here, and can be saved again.
        let Ok(Some(now)) = Stamp::of(path) else { return };
        if doc.stamp.as_ref() == Some(&now) {
            return;
        }
        if doc.text.is_changed() {
            Some("Another program changed this file. Save to choose what to keep.".to_owned())
        } else {
            doc.reload().err().map(|why| why.to_string())
        }
    };
    say(window, said.unwrap_or_default());
    draw(window, app);
}

fn pointer(window: &Editor, app: &Shared, what: i32, row: i32, column: f32, extend: bool) {
    {
        let mut app = app.borrow_mut();
        let app = &mut *app;
        let doc = &mut app.docs[app.current];
        let place = doc.view.under(doc.text.rope(), row as isize, column.max(0.0));
        let unit = |doc: &Doc, clicks: u32| match clicks {
            1 => place..place,
            2 => doc.text.word_at(place),
            _ => doc.text.line_at(place),
        };
        match what {
            0 => {
                let (times, when, last) = app.click;
                let again = when.elapsed() < CLICKS && last == place && !extend;
                let times = if again { times % 3 + 1 } else { 1 };
                app.click = (times, Instant::now(), place);
                let anchor = doc.text.selection().anchor;
                app.grab = if extend { anchor..anchor } else { unit(doc, times) };
                let to = if extend { place } else { app.grab.end };
                doc.text.select(app.grab.start, to);
            }
            1 => {
                let to = unit(doc, app.click.0);
                if to.start < app.grab.start {
                    doc.text.select(app.grab.end, to.start);
                } else {
                    doc.text.select(app.grab.start, to.end.max(app.grab.end));
                }
                doc.reveal();
            }
            _ => {
                let text = doc.text.selected();
                if !text.is_empty() {
                    keys::set_selected(text);
                }
                return;
            }
        }
    }
    draw(window, app);
}

fn replace(window: &Editor, app: &Shared, all: bool) {
    let with = window.get_with();
    let mut said = String::new();
    {
        let mut app = app.borrow_mut();
        if app.look_for().is_err() || app.finds.is_empty() {
            return;
        }
        let which = app.found();
        if !all && which.is_none() {
            app.go_to_find(0);
        } else {
            let text = app.doc().text.rope().to_string();
            let mut new = replacements(&text, &app.find, &with).unwrap_or_default();
            if let Some(n) = which.filter(|_| !all) {
                new = new.into_iter().skip(n).take(1).collect();
                let doc = app.doc();
                let end = new
                    .first()
                    .map_or(0, |(range, with)| range.start + with.chars().count());
                doc.text.replace(&new);
                doc.text.select(end, end);
                app.look_for().ok();
                app.go_to_find(0);
            } else {
                app.doc().text.replace(&new);
                said = format!("Replaced {}", new.len());
            }
        }
    }
    say(window, said);
    changed(window, app);
}

fn set(window: &Editor, app: &Shared, name: &str, to: i32) {
    let done = {
        let mut app = app.borrow_mut();
        let settings = &mut app.settings;
        match name {
            "wrap" => settings.wrap = to != 0,
            "numbers" => settings.numbers = to != 0,
            "spaces" => settings.spaces = to != 0,
            "spelling" => settings.spelling = to != 0,
            "tab" => settings.tab = to.clamp(1, 16) as usize,
            _ => settings.size = to.clamp(8, 48) as u32,
        }
        app.kept.save_settings(&app.settings)
    };
    if let Err(why) = done {
        say(window, format!("The settings are not kept: {why}"));
    }
    if name == "spelling" {
        app.borrow_mut().spelling = None;
        load_spelling(window, app);
    }
    draw(window, app);
}

/// Reading the dictionary takes a moment, so it comes later.
fn load_spelling(window: &Editor, app: &Shared) {
    let dictionary = dictionary();
    let note = match &dictionary {
        Some(path) => format!(
            "With the dictionary {}",
            path.file_name().unwrap_or_default().display()
        ),
        None => "Install a dictionary first, such as hunspell-en_us".into(),
    };
    window.set_spelling_note(note.into());
    let Some(dictionary) = dictionary.filter(|_| app.borrow().settings.spelling) else {
        return;
    };
    let (weak, own) = (window.as_weak(), app.borrow().kept.words());
    std::thread::spawn(move || {
        let done = Spelling::open(&dictionary, own);
        let _ = weak.upgrade_in_event_loop(move |window| {
            with_app(|app| {
                if !app.borrow().settings.spelling {
                    return;
                }
                match done {
                    Ok(spelling) => app.borrow_mut().spelling = Some(spelling),
                    Err(why) => {
                        window.set_spelling_note(format!("The dictionary cannot be read: {why}").into())
                    }
                }
                draw(&window, app);
            });
        });
    });
}

/// Fill the menu for a place in the text, or for the cursor if `row` is less
/// than nothing.
fn offer(window: &Editor, app: &Shared, row: i32, column: f32) {
    let choices = {
        let mut app = app.borrow_mut();
        let app = &mut *app;
        let doc = &mut app.docs[app.current];
        if row >= 0 {
            let place = doc.view.under(doc.text.rope(), row as isize, column.max(0.0));
            let range = doc.text.selection().range();
            if range.is_empty() || !range.contains(&place) {
                doc.text.select(place, place);
            }
        }
        let mut all: Vec<(Does, String, &str)> = Vec::new();
        let selection = doc.text.selection();
        if let Some(spelling) = &app.spelling {
            let line = doc.text.rope().char_to_line(selection.head);
            let start = doc.text.rope().line_to_char(line);
            let text = doc.text.rope().line(line).to_string();
            let prose = doc.colours.as_ref().is_none_or(Colours::is_prose);
            let spans = doc.spans(line..line + 1, COLOURS).0;
            let wrong = spelling.wrong(&text, spans.first().map(|s| s.as_slice()), prose);
            let at = selection.head - start;
            if let Some(word) = wrong.into_iter().find(|w| w.start <= at && at <= w.end) {
                let range = start + word.start..start + word.end;
                let word = doc.text.rope().slice(range.clone()).to_string();
                for new in spelling.suggest(&word) {
                    all.push((Does::Change(range.clone(), new.clone()), new, ""));
                }
                all.push((
                    Does::Learn(word.clone()),
                    format!("Add \"{word}\" to the dictionary"),
                    "",
                ));
            }
        }
        let mut add = |does, text: &str, keys| all.push((Does::Command(does), text.into(), keys));
        if doc.text.can_undo() {
            add("undo", "Undo", "Ctrl+Z");
        }
        if doc.text.can_redo() {
            add("redo", "Redo", "Ctrl+Shift+Z");
        }
        if !selection.is_empty() {
            add("cut", "Cut", "Ctrl+X");
            add("copy", "Copy", "Ctrl+C");
        }
        add("paste", "Paste", "Ctrl+V");
        add("select-all", "Select all", "Ctrl+A");
        add("save-as", "Save as…", "Ctrl+Shift+S");
        let choices = all.iter().map(|(does, text, keys)| Choice {
            text: text.into(),
            keys: (*keys).into(),
            strong: matches!(does, Does::Change(..)),
        });
        let choices = choices.collect();
        app.menu = all.into_iter().map(|(does, ..)| does).collect();
        choices
    };
    draw(window, app);
    window.set_menu(model(choices));
}

fn pick(window: &Editor, app: &Shared, n: i32) {
    window.set_menu(model(Vec::new()));
    window.invoke_begin();
    let mut menu = std::mem::take(&mut app.borrow_mut().menu);
    if n < 0 || n as usize >= menu.len() {
        return;
    }
    match menu.swap_remove(n as usize) {
        Does::Change(range, new) => {
            {
                let mut app = app.borrow_mut();
                let text = &mut app.doc().text;
                let end = range.start + new.chars().count();
                text.replace(&[(range, new)]);
                text.select(end, end);
            }
            changed(window, app);
        }
        Does::Learn(word) => {
            let done = app.borrow_mut().spelling.as_mut().map(|s| s.learn(&word));
            if let Some(Err(why)) = done {
                say(window, format!("The word is not kept: {why}"));
            }
            draw(window, app);
        }
        Does::Command(what) => command(window, app, what),
    }
}

/// Change the text in a way that has a name.
fn edit(window: &Editor, app: &Shared, what: &str) {
    let pasted = if what == "paste" {
        window.invoke_pasted().replace("\r\n", "\n")
    } else {
        String::new()
    };
    match what {
        "cut" | "copy" => keys::copy(window, app, what == "cut"),
        _ => {
            let mut app = app.borrow_mut();
            let text = &mut app.doc().text;
            match what {
                "undo" => drop(text.undo()),
                "redo" => drop(text.redo()),
                "paste" => text.paste(&pasted),
                _ => text.select(0, text.len()),
            }
        }
    }
    if what != "copy" && what != "select-all" {
        app.borrow_mut().doc().reveal();
    }
    changed(window, app);
}

fn command(window: &Editor, app: &Shared, what: &str) {
    let (id, size) = {
        let mut app = app.borrow_mut();
        (app.doc().id, app.settings.size as i32)
    };
    match what {
        "new" => {
            app.borrow_mut().add_new();
            draw(window, app);
        }
        "open" => choose_open(window, app),
        "save" => save(window, app, id),
        "save-as" => save_as(window, app, id),
        "close" => {
            let n = app.borrow().current;
            shut(window, app, n);
        }
        "reopen" => {
            let path = app.borrow_mut().closed.pop();
            open_all(window, app, path.as_slice());
        }
        "smaller" => set(window, app, "size", size - 1),
        "larger" => set(window, app, "size", size + 1),
        "size" => set(window, app, "size", Settings::default().size as i32),
        "paste-selected" => {
            let text = keys::selected();
            app.borrow_mut().doc().text.paste(&text);
            changed(window, app);
        }
        "undo" | "redo" | "cut" | "copy" | "paste" | "select-all" => edit(window, app, what),
        "find" | "replace" => {
            let text = {
                let mut app = app.borrow_mut();
                let text = &app.doc().text;
                if text.is_many_lines() {
                    String::new()
                } else {
                    text.selected()
                }
            };
            if !text.is_empty() {
                window.set_what(text.into());
            }
            window.invoke_open_bar(if what == "find" { 1 } else { 2 });
        }
        _ => {}
    }
}

fn connect(window: &Editor, app: &Shared) {
    macro_rules! on {
        ($set:ident, |$window:ident, $app:ident $(, $arg:ident)*| $body:expr) => {{
            let (weak, app) = (window.as_weak(), app.clone());
            window.$set(move |$($arg),*| {
                let Some($window) = weak.upgrade() else { return Default::default() };
                let ($window, $app) = (&$window, &app);
                $body
            });
        }};
    }
    on!(on_laid_out, |window, app| draw(window, app));
    on!(on_typed, |window, app, text| {
        {
            let mut app = app.borrow_mut();
            app.doc().text.type_in(&text);
            app.doc().reveal();
        }
        say(window, "");
        changed(window, app);
    });
    on!(on_key, |window, app, key, control, shift, alt| {
        keys::press(window, app, &key, control, shift, alt)
    });
    on!(on_point, |window, app, what, row, column, extend| {
        pointer(window, app, what, row, column, extend)
    });
    on!(on_offer, |window, app, row, column| offer(
        window, app, row, column
    ));
    on!(on_pick, |window, app, n| pick(window, app, n));
    on!(on_wheel, |window, app, x, y| {
        app.borrow_mut().doc().wheel(x, y);
        draw(window, app);
    });
    on!(on_drag_bar, |window, app, to| {
        {
            let mut app = app.borrow_mut();
            let doc = app.doc();
            let last = doc.text.rope().len_lines().saturating_sub(doc.view.rows);
            doc.view.top = breadedit_engine::Spot {
                line: (last as f32 * to).round() as usize,
                row: 0,
            };
            doc.view.scroll(doc.text.rope(), 0);
            doc.over = 0.0;
        }
        draw(window, app);
    });
    on!(on_command, |window, app, what| command(window, app, &what));
    on!(on_choose, |window, app, n| {
        {
            let mut app = app.borrow_mut();
            app.current = (n as usize).min(app.docs.len() - 1);
        }
        draw(window, app);
        came_back(window, app);
    });
    on!(on_shut, |window, app, n| shut(window, app, n as usize));
    on!(on_answer, |window, app, n| answer(window, app, n));
    on!(on_came_back, |window, app| came_back(window, app));
    on!(on_find_changed, |window, app| {
        {
            let mut app = app.borrow_mut();
            app.find = Find {
                what: window.get_what().into(),
                same_case: window.get_same_case(),
                whole_words: window.get_whole_words(),
                pattern: window.get_pattern(),
            };
            app.finds_of = None;
            if window.get_bar() != 0 && app.look_for().is_ok() {
                app.go_to_find(0);
            }
            app.finds_of = None;
        }
        draw(window, app);
    });
    on!(on_find, |window, app, by| {
        {
            let mut app = app.borrow_mut();
            if app.look_for().is_ok() {
                app.go_to_find(by);
            }
        }
        draw(window, app);
    });
    on!(on_replace, |window, app, all| replace(window, app, all));
    on!(on_go_to, |window, app, line| {
        if let Ok(line) = line.trim().parse::<usize>() {
            let mut app = app.borrow_mut();
            let doc = app.doc();
            let place = doc.text.line_start(line.saturating_sub(1));
            doc.text.select(place, place);
            doc.reveal();
        }
        draw(window, app);
    });
    on!(on_set, |window, app, name, to| set(window, app, &name, to));
    let (weak, app) = (window.as_weak(), app.clone());
    window.window().on_close_requested(move || match weak.upgrade() {
        Some(window) if !may_quit(&window, &app) => CloseRequestResponse::KeepWindowShown,
        _ => CloseRequestResponse::HideWindow,
    });
}

fn run(paths: &[PathBuf]) -> Result<(), String> {
    let config = keep::folder("XDG_CONFIG_HOME", ".config").ok_or("There is no home folder")?;
    let state = keep::folder("XDG_STATE_HOME", ".local/state").ok_or("There is no home folder")?;
    let text = |why: slint::PlatformError| why.to_string();
    slint::BackendSelector::new().select().map_err(text)?;
    slint::set_xdg_app_id("breadedit").map_err(text)?;
    let window = Editor::new().map_err(text)?;
    let weak = window.as_weak();
    let failed = move |why: String| {
        let _ = weak.upgrade_in_event_loop(move |window| say(&window, why));
    };
    let kept = Kept::open(&config, &state, failed).map_err(|why| why.to_string())?;
    let kept = kept.ok_or("Another breadedit is open and does not answer")?;
    let app = Rc::new(RefCell::new(App {
        settings: kept.settings(),
        kept,
        docs: Vec::new(),
        current: 0,
        next: 1,
        ask: None,
        closing: None,
        closed: Vec::new(),
        find: Find::default(),
        finds: Vec::new(),
        finds_of: None,
        click: (0, Instant::now(), 0),
        grab: 0..0,
        timer: Timer::default(),
        colouring: Timer::default(),
        spelling: None,
        menu: Vec::new(),
    }));
    if let Err(why) = app.borrow_mut().restore() {
        say(
            &window,
            format!("What was open the last time cannot be read: {why}"),
        );
    }
    if app.borrow().docs.is_empty() {
        app.borrow_mut().add_new();
    }
    APP.set(Some(app.clone()));
    connect(&window, &app);
    let _look = look::follow(&window);
    load_spelling(&window, &app);
    open_all(&window, &app, paths);
    app.borrow_mut().doc().reveal();
    let weak = window.as_weak();
    one::listen(move |paths| {
        let _ = weak.upgrade_in_event_loop(move |window| {
            with_app(|app| open_all(&window, app, &paths));
        });
    });
    window.invoke_begin();
    let done = window.run().map_err(text);
    // The drafts are finished when this goes, so nothing may still hold it.
    APP.set(None);
    app.borrow_mut().keep_drafts();
    app.borrow().kept.finish();
    done
}

/// Let breadd know of a panic, so that the user can report it. The message stays
/// out of it, since it can quote what the user has open.
fn report_panics() {
    use bread_utils::bug::panic::{Config, configure};
    configure(Config {
        app: "edit".into(),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        socket: bread_shared::resolve_socket_path(),
        include_message: false,
    });
}

fn main() -> ExitCode {
    report_panics();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("-V" | "--version") => println!("breadedit {}", env!("CARGO_PKG_VERSION")),
        Some("-h" | "--help") => println!("{USAGE}"),
        Some(option) if option.starts_with("--") && option != "--" => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
        _ => {
            let paths = args.iter().filter(|a| *a != "--");
            let paths: Vec<PathBuf> = paths.filter_map(|a| std::path::absolute(a).ok()).collect();
            if one::hand_over(&paths) {
                return ExitCode::SUCCESS;
            }
            if let Err(why) = run(&paths) {
                eprintln!("breadedit: {why}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}
