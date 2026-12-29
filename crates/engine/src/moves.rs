//! Words and lines: moving by them, and changing whole ones.

use std::ops::Range;

use crate::text::Text;

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Space,
    Line,
    Word,
    Sign,
}

fn kind(c: char) -> Kind {
    match c {
        '\n' => Kind::Line,
        c if c.is_whitespace() => Kind::Space,
        c if c.is_alphanumeric() || c == '_' => Kind::Word,
        // What is put on the letter before it, or joins two of them.
        '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{fe0f}' => Kind::Word,
        _ => Kind::Sign,
    }
}

impl Text {
    fn kind_at(&self, place: usize) -> Option<Kind> {
        self.rope().get_char(place).map(kind)
    }

    fn skip(&self, mut place: usize, what: Kind) -> usize {
        while self.kind_at(place) == Some(what) {
            place += 1;
        }
        place
    }

    fn skip_back(&self, mut place: usize, what: Kind) -> usize {
        while place > 0 && self.kind_at(place - 1) == Some(what) {
            place -= 1;
        }
        place
    }

    /// The end of the word that is here or comes next.
    pub fn word_after(&self, place: usize) -> usize {
        let place = self.skip(place, Kind::Space);
        match self.kind_at(place) {
            Some(Kind::Line) => place + 1,
            Some(what) => self.skip(place, what),
            None => place,
        }
    }

    /// The start of the word that is here or came before.
    pub fn word_before(&self, place: usize) -> usize {
        let place = self.skip_back(place, Kind::Space);
        match place.checked_sub(1).and_then(|p| self.kind_at(p)) {
            Some(Kind::Line) => place - 1,
            Some(what) => self.skip_back(place, what),
            None => place,
        }
    }

    /// The word, or the space between two, that this place is in.
    pub fn word_at(&self, place: usize) -> Range<usize> {
        let here = self.kind_at(place).filter(|k| *k != Kind::Line);
        let before = place.checked_sub(1).and_then(|p| self.kind_at(p));
        // Right behind a word still means that word.
        let what = match (before, here) {
            (Some(Kind::Word), Some(Kind::Space | Kind::Sign) | None) => Kind::Word,
            (_, Some(what)) => what,
            (Some(Kind::Line) | None, None) => return place..place,
            (Some(what), None) => what,
        };
        self.skip_back(place, what)..self.skip(place, what)
    }

    /// A whole line, with what ends it.
    pub fn line_at(&self, place: usize) -> Range<usize> {
        let line = self.rope().char_to_line(place);
        let end = self.rope().len_lines().min(line + 1);
        self.rope().line_to_char(line)..self.rope().line_to_char(end)
    }

    /// The first place of a line, counted from 0.
    pub fn line_start(&self, line: usize) -> usize {
        let last = self.rope().len_lines() - 1;
        self.rope().line_to_char(line.min(last))
    }

    /// Where the first letter of the line is.
    pub fn first_letter(&self, place: usize) -> usize {
        self.skip(self.line_at(place).start, Kind::Space)
    }

    /// The bracket at the cursor and the one that belongs to it.
    pub fn brackets(&self) -> Option<(usize, usize)> {
        /// Farther away than this nobody sees both.
        const FAR: usize = 20_000;
        let head = self.selection().head;
        let pair = |place: usize| {
            let own = self.rope().get_char(place)?;
            let at = "([{)]}".find(own)?;
            let other = "([{)]}".chars().nth((at + 3) % 6)?;
            let mut deep = 0;
            let mut ends = |c: char| {
                deep += i32::from(c == own) - i32::from(c == other);
                deep == 0
            };
            let far = if at < 3 {
                let mut on = self.rope().chars_at(place).take(FAR);
                place + on.position(&mut ends)?
            } else {
                let mut back = self.rope().chars_at(place + 1);
                place - std::iter::from_fn(|| back.prev()).take(FAR).position(&mut ends)?
            };
            Some((place, far))
        };
        pair(head).or_else(|| pair(head.checked_sub(1)?))
    }

    /// Erase back to the start of a word, or on to the end of one.
    pub fn erase_word(&mut self, back: bool) {
        let selection = self.selection();
        if selection.is_empty() {
            let place = selection.head;
            let to = if back {
                self.word_before(place)
            } else {
                self.word_after(place)
            };
            self.select(place, to);
        }
        self.paste("");
    }

    /// A new line that starts where this one does.
    pub fn new_line(&mut self) {
        let start = self.selection().range().start;
        let line = self.line_at(start).start;
        let end = self.first_letter(start).min(start);
        let indent = self.rope().slice(line..end).to_string();
        self.type_in(&format!("\n{indent}"));
    }

    /// The lines that anything is selected in.
    fn lines(&self) -> Range<usize> {
        let range = self.selection().range();
        let first = self.rope().char_to_line(range.start);
        let mut last = self.rope().char_to_line(range.end);
        // Nothing of the last one is selected.
        if last > first && self.rope().line_to_char(last) == range.end {
            last -= 1;
        }
        first..last + 1
    }

    /// Whether the selection goes over the end of a line.
    pub fn is_many_lines(&self) -> bool {
        self.lines().len() > 1
    }

    pub fn indent(&mut self, with: &str) {
        let lines = self.lines();
        let one = lines.len() == 1;
        let starts = lines.map(|line| self.rope().line_to_char(line));
        let full = |at: usize| one || self.kind_at(at).is_some_and(|k| k != Kind::Line);
        let all: Vec<_> = starts
            .filter(|at| full(*at))
            .map(|at| (at..at, with.to_owned()))
            .collect();
        self.replace(&all);
    }

    /// Take away one tab, or as many as `tab` spaces, from each line.
    pub fn outdent(&mut self, tab: usize) {
        let all: Vec<_> = self
            .lines()
            .filter_map(|line| {
                let at = self.rope().line_to_char(line);
                let spaces = (at..at + tab)
                    .take_while(|p| self.rope().get_char(*p) == Some(' '))
                    .count();
                let tabbed = self.rope().get_char(at) == Some('\t');
                let gone = if tabbed { 1 } else { spaces };
                (gone > 0).then(|| (at..at + gone, String::new()))
            })
            .collect();
        self.replace(&all);
    }

    /// Swap the lines with the one above or below.
    pub fn move_lines(&mut self, down: bool) {
        let lines = self.lines();
        let last = self.rope().len_lines();
        if if down { lines.end >= last } else { lines.start == 0 } {
            return;
        }
        let rope = self.rope();
        let (first, middle, end) = if down {
            (lines.start, lines.end, lines.end + 1)
        } else {
            (lines.start - 1, lines.start, lines.end)
        };
        let part = |from: usize, to: usize| {
            rope.slice(rope.line_to_char(from)..rope.line_to_char(to))
                .to_string()
        };
        let (above, mut below) = (part(first, middle), part(middle, end));
        let mut above = above;
        // The last line of the text may not have an end to it.
        if !below.ends_with('\n') {
            below.push('\n');
            above.pop();
        }
        let whole = rope.line_to_char(first)..rope.line_to_char(end);
        let by = if down {
            below.chars().count() as isize
        } else {
            -(part(first, middle).chars().count() as isize)
        };
        let old = self.selection();
        self.replace(&[(whole, below + &above)]);
        self.select(
            old.anchor.saturating_add_signed(by),
            old.head.saturating_add_signed(by),
        );
    }

    pub fn double_lines(&mut self) {
        let lines = self.lines();
        let rope = self.rope();
        let range = rope.line_to_char(lines.start)..rope.line_to_char(lines.end);
        let mut text = rope.slice(range.clone()).to_string();
        if !text.ends_with('\n') {
            text.insert(0, '\n');
        }
        let (old, by) = (self.selection(), text.chars().count());
        self.replace(&[(range.end..range.end, text)]);
        self.select(old.anchor + by, old.head + by);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str, from: usize, to: usize) -> Text {
        let mut text = Text::new(text);
        text.select(from, to);
        text
    }

    #[test]
    fn going_by_words() {
        let all = text("let pão = a_b(2);\n  x", 0, 0);
        let mut ends = vec![0];
        while ends.last() != Some(&all.len()) {
            ends.push(all.word_after(ends[ends.len() - 1]));
        }
        assert_eq!(ends, [0, 3, 7, 9, 13, 14, 15, 17, 18, 21]);
        let mut starts = vec![all.len()];
        while starts.last() != Some(&0) {
            starts.push(all.word_before(starts[starts.len() - 1]));
        }
        assert_eq!(starts, [21, 20, 17, 15, 14, 13, 10, 8, 4, 0]);
        assert_eq!(
            [all.word_at(5), all.word_at(7), all.word_at(17)],
            [4..7, 4..7, 15..17]
        );
        assert_eq!(text("\n\n", 0, 0).word_at(1), 1..1);
    }

    #[test]
    fn new_lines_start_where_the_last_did() {
        let mut all = text("\t  a", 4, 4);
        all.new_line();
        assert_eq!(all.rope().to_string(), "\t  a\n\t  ");
        // Not more than there is before the cursor.
        let mut all = text("    a", 2, 2);
        all.new_line();
        assert_eq!(all.rope().to_string(), "  \n    a");
    }

    #[test]
    fn lines_move_in_and_out() {
        let mut all = text("a\n\nb\nc", 0, 5);
        all.indent("  ");
        assert_eq!(all.rope().to_string(), "  a\n\n  b\nc");
        all.outdent(4);
        assert_eq!(all.rope().to_string(), "a\n\nb\nc");
        all.undo();
        all.undo();
        assert!(!all.is_changed());
    }

    #[test]
    fn lines_change_places_and_come_back() {
        let mut all = text("one\ntwo\nthree", 5, 5);
        all.move_lines(true);
        assert_eq!(all.rope().to_string(), "one\nthree\ntwo");
        assert_eq!(all.selection().head, 11);
        all.move_lines(true);
        all.move_lines(false);
        all.move_lines(false);
        assert_eq!(all.rope().to_string(), "two\none\nthree");
        assert_eq!(all.selection().head, 1);
        all.move_lines(false);
        assert_eq!(all.rope().to_string(), "two\none\nthree");
    }

    #[test]
    fn lines_are_doubled() {
        let mut all = text("one\ntwo", 1, 1);
        all.double_lines();
        assert_eq!(
            (all.rope().to_string().as_str(), all.selection().head),
            ("one\none\ntwo", 5)
        );
        all.select(9, 9);
        all.double_lines();
        assert_eq!(
            (all.rope().to_string().as_str(), all.selection().head),
            ("one\none\ntwo\ntwo", 13)
        );
    }

    #[test]
    fn brackets_find_each_other() {
        let at = |place| text("a(b[c]{(}) d)", place, place).brackets();
        assert_eq!(
            [at(1), at(3), at(5), at(12)],
            [Some((1, 12)), Some((3, 5)), Some((5, 3)), Some((12, 1))]
        );
        // Right behind one counts too, and one alone has no other.
        assert_eq!([at(13), at(0)], [Some((12, 1)), None]);
        assert_eq!(text("((", 0, 0).brackets(), None);
    }

    #[test]
    fn words_are_erased() {
        let mut all = text("good bread", 10, 10);
        all.erase_word(true);
        assert_eq!(all.rope().to_string(), "good ");
        all.select(0, 0);
        all.erase_word(false);
        assert_eq!(all.rope().to_string(), " ");
    }
}
