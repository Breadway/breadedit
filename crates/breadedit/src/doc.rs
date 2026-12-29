//! One open text: what it says, where it is from and what is seen of it.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

use breadedit_engine::{
    Colours, Draft, Encoding, Ending, Format, Kind, Loaded, Problem, Row, Span, Stamp, Text, View, load, save,
};

use crate::keep::Settings;

pub struct Doc {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub stamp: Option<Stamp>,
    pub format: Format,
    pub text: Text,
    pub view: View,
    /// How much of the first row is over the top, in rows.
    pub over: f32,
    /// The version that is in the draft, if there is one.
    pub drafted: Option<u64>,
    /// The file uses tabs, whatever the settings say.
    pub tabs: bool,
    /// Nothing for plain text.
    pub colours: Option<Colours>,
}

impl Doc {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            path: None,
            stamp: None,
            format: Format::default(),
            text: Text::new(""),
            view: View::default(),
            over: 0.0,
            drafted: None,
            tabs: false,
            colours: None,
        }
    }

    pub fn open(id: u64, path: &Path) -> Result<Self, Problem> {
        let mut doc = Self::new(id);
        doc.path = Some(path.to_owned());
        // A name that is not there yet is a new file.
        if Stamp::of(path)?.is_some() {
            doc.take(load(path)?);
        }
        doc.find_language();
        Ok(doc)
    }

    pub fn recovered(id: u64, draft: Draft) -> Self {
        let mut doc = Self::new(id);
        doc.tabs = has_tabs(&draft.text);
        doc.text = Text::recovered(&draft.text);
        doc.text.select(draft.cursor, draft.cursor);
        (doc.path, doc.stamp, doc.format) = (draft.path, draft.stamp, draft.format);
        doc.drafted = Some(doc.text.version());
        doc.find_language();
        doc
    }

    fn take(&mut self, file: Loaded) {
        self.tabs = has_tabs(&file.text);
        self.text = Text::new(&file.text);
        self.format = file.format;
        self.stamp = Some(file.stamp);
    }

    /// Read the file again and stay where the cursor was.
    pub fn reload(&mut self) -> Result<(), Problem> {
        if let Some(path) = &self.path {
            let place = self.text.selection().head;
            let file = load(path)?;
            self.take(file);
            self.find_language();
            self.text.select(place, place);
        }
        Ok(())
    }

    pub fn save(&mut self, path: &Path, known: Option<&Stamp>) -> Result<(), Problem> {
        let stamp = save(path, &self.text.rope().to_string(), self.format, known)?;
        self.stamp = Some(stamp);
        if self.path.as_deref() != Some(path) {
            self.path = Some(path.to_owned());
            self.find_language();
        }
        self.text.was_saved();
        Ok(())
    }

    fn find_language(&mut self) {
        let first: String = self.text.rope().line(0).chars().take(200).collect();
        self.colours = self.path.as_ref().and_then(|p| Colours::new(p, &first));
    }

    /// What the parts of some lines are, and whether that is certain.
    pub fn spans(&mut self, lines: Range<usize>, time: Duration) -> (Vec<Vec<Span>>, bool) {
        let touched = self.text.take_touched();
        let Some(colours) = &mut self.colours else {
            return (Vec::new(), true);
        };
        if let Some(place) = touched {
            colours.changed(self.text.rope().char_to_line(place.min(self.text.len())));
        }
        colours.lines(self.text.rope(), lines, time)
    }

    pub fn draft(&self) -> impl FnOnce() -> Draft + Send + 'static {
        // The same text, not a copy of it, so this costs nothing here.
        let rope = self.text.rope().clone();
        let (path, stamp, format) = (self.path.clone(), self.stamp.clone(), self.format);
        let cursor = self.text.selection().head;
        move || Draft {
            path,
            stamp,
            format,
            text: rope.to_string(),
            cursor,
        }
    }

    pub fn title(&self) -> String {
        if let Some(name) = self.path.as_ref().and_then(|p| p.file_name()) {
            return name.to_string_lossy().into_owned();
        }
        let first = self.text.rope().line(0);
        let first: String = first.chars().take(30).collect();
        match first.trim() {
            "" => "New text".into(),
            first => first.into(),
        }
    }

    /// Nothing would be lost if it was gone.
    pub fn is_blank(&self) -> bool {
        self.path.is_none() && self.text.is_empty()
    }

    pub fn tab(&self, settings: &Settings) -> String {
        if self.tabs || !settings.spaces {
            "\t".into()
        } else {
            " ".repeat(settings.tab)
        }
    }

    pub fn about(&self) -> String {
        let encoding = match self.format.encoding {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Marked => "UTF-8 with a mark",
            Encoding::Utf16Le | Encoding::Utf16Be => "UTF-16",
            Encoding::Windows1252 => "Windows-1252",
        };
        let ending = match self.format.ending {
            Ending::Unix => "",
            Ending::Windows => "  ·  Windows line endings",
        };
        let language = self.colours.as_ref().map_or("Plain text", Colours::name);
        format!("{language}  ·  {encoding}{ending}")
    }

    pub fn wheel(&mut self, columns: f32, rows: f32) {
        let to = self.over - rows;
        let before = self.view.top;
        let whole = to.floor();
        let mut view = self.view.clone();
        view.scroll(self.text.rope(), whole as isize);
        self.over = to - whole;
        // At either end it stops at a whole row.
        let mut next = view.clone();
        next.scroll(self.text.rope(), 1);
        if (whole < 0.0 && view.top == before) || next.top == view.top {
            self.over = 0.0;
        }
        self.view = view;
        if !self.view.wrap {
            self.view.left = self.view.left.saturating_add_signed(-columns.round() as isize);
        }
    }

    pub fn reveal(&mut self) {
        let before = self.view.top;
        let head = self.text.selection().head;
        self.view.reveal(self.text.rope(), head);
        if self.view.top != before || self.view.find(self.text.rope(), head).0 == before {
            self.over = 0.0;
        }
    }
}

fn has_tabs(text: &str) -> bool {
    let lines = || text.lines().take(2000);
    lines().filter(|l| l.starts_with('\t')).count() > lines().filter(|l| l.starts_with("  ")).count()
}

/// The parts of a row that can each be drawn at once, and the column each is
/// at. A letter that another font may have to draw is on its own, so that the
/// ones after it stay in their columns.
pub fn pieces(text: &str, row: &Row, columns: Range<usize>, spans: &[Span]) -> Vec<(String, usize, Kind)> {
    let mut pieces: Vec<(String, usize, Kind)> = Vec::new();
    let mut spans = spans.iter().peekable();
    let mut chars = text.chars();
    let mut end = None;
    for cell in &row.cells {
        let letter: String = chars.by_ref().take(cell.len).collect();
        if cell.column + cell.width <= columns.start || cell.column >= columns.end {
            continue;
        }
        while spans.next_if(|(range, _)| range.end <= cell.at).is_some() {}
        let kind = spans.peek().filter(|(range, _)| range.start <= cell.at);
        let kind = kind.map_or(Kind::Plain, |(_, kind)| *kind);
        if letter.chars().all(char::is_whitespace) {
            // One space may be in a piece, but does not start one.
            if letter == " " && end == Some(cell.column) {
                pieces.last_mut().expect("it has an end").0.push(' ');
                end = Some(cell.column + 1);
            } else {
                end = None;
            }
            continue;
        }
        let plain = cell.len == 1 && cell.width == 1 && letter.chars().all(|c| c < '\u{530}');
        match pieces.last_mut() {
            Some((piece, _, last)) if plain && *last == kind && end == Some(cell.column) => {
                piece.push_str(&letter)
            }
            _ => pieces.push((letter, cell.column, kind)),
        }
        end = plain.then_some(cell.column + 1);
    }
    pieces
}

/// The columns that `range`, in characters of the whole text, takes in a row.
pub fn marked(range: &Range<usize>, line: usize, row: &Row, last: bool) -> Option<(usize, usize)> {
    let (start, end) = (line + row.range.start, line + row.range.end);
    if range.start > end || range.end < start || range.is_empty() {
        return None;
    }
    let from = row.column_of(range.start.max(start) - line);
    let mut to = row.column_of(range.end.min(end) - line);
    // The end of the line is selected too.
    if last && range.end > end {
        to += 1;
    }
    (to > from).then_some((from, to - from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use breadedit_engine::lay_out;

    #[test]
    fn letters_of_other_fonts_are_on_their_own() {
        let text = "\tlet é = 🍞ab;";
        let row = &lay_out(text, None, 4)[0];
        let all = pieces(text, row, 0..99, &[(1..4, Kind::Keyword)]);
        let all: Vec<_> = all.iter().map(|(t, c, k)| (t.as_str(), *c, *k)).collect();
        assert_eq!(
            all,
            [
                ("let ", 4, Kind::Keyword),
                ("é = ", 8, Kind::Plain),
                ("🍞", 12, Kind::Plain),
                ("ab;", 14, Kind::Plain)
            ]
        );
        assert_eq!(
            pieces(text, row, 14..15, &[]),
            [("a".to_owned(), 14, Kind::Plain)]
        );
    }

    #[test]
    fn marks_stay_in_their_row() {
        let rows = lay_out("good bread", Some(5), 4);
        assert_eq!(marked(&(3..7), 0, &rows[0], false), Some((3, 2)));
        assert_eq!(marked(&(3..7), 0, &rows[1], true), Some((0, 2)));
        assert_eq!(marked(&(3..11), 0, &rows[1], true), Some((0, 6)));
        assert_eq!(marked(&(3..5), 0, &rows[1], true), None);
    }

    #[test]
    fn scrolling_stops_at_both_ends() {
        let mut doc = Doc::new(1);
        doc.text = Text::new(&"a\n".repeat(20));
        doc.view.rows = 5;
        doc.wheel(0.0, 3.0);
        assert_eq!((doc.view.top.line, doc.over), (0, 0.0));
        doc.wheel(0.0, -1.5);
        assert_eq!((doc.view.top.line, doc.over), (1, 0.5));
        doc.wheel(0.0, 1.0);
        assert_eq!((doc.view.top.line, doc.over), (0, 0.5));
        doc.wheel(0.0, -99.0);
        assert_eq!((doc.view.top.line, doc.over), (16, 0.0));
    }
}
