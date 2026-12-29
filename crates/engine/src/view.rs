//! Which part of a text is on the screen, and where each letter is. Everything
//! is counted in columns of a font whose letters are all as wide. Only the
//! lines that are asked for are laid out.

use std::ops::Range;

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::text::Text;

/// One letter, which may be many characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// In characters from the start of the line.
    pub at: usize,
    pub len: usize,
    pub column: usize,
    pub width: usize,
}

/// One row of a line. A line that is wrapped has several.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// In characters from the start of the line.
    pub range: Range<usize>,
    pub cells: Vec<Cell>,
}

impl Row {
    pub fn width(&self) -> usize {
        self.cells.last().map_or(0, |c| c.column + c.width)
    }

    pub fn column_of(&self, at: usize) -> usize {
        let cell = self.cells.iter().find(|c| at < c.at + c.len);
        cell.map_or(self.width(), |c| c.column)
    }
}

/// A row of the whole text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Spot {
    pub line: usize,
    pub row: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub spot: Spot,
    pub text: String,
    pub row: Row,
}

/// The rows of one line. With no `columns` it is not wrapped.
pub fn lay_out(line: &str, columns: Option<usize>, tab: usize) -> Vec<Row> {
    let most = columns.map_or(usize::MAX, |c| c.max(1));
    let tab = tab.max(1);
    let mut rows = Vec::new();
    let mut row: Vec<Cell> = Vec::new();
    // How much of the row stays if the word after it has to move on.
    let mut keep = 0;
    let (mut at, mut column) = (0, 0);
    let mut end = |cells: Vec<Cell>, from: usize| {
        let to = cells.last().map_or(from, |c| c.at + c.len);
        rows.push(Row {
            range: from..to,
            cells,
        });
        to
    };
    let mut from = 0;
    for letter in line.graphemes(true) {
        let space = letter.chars().all(char::is_whitespace);
        let len = letter.chars().count();
        let own = if letter == "\t" { 0 } else { letter.width().max(1) };
        // A space may go over the edge, where nobody sees it.
        while !space && !row.is_empty() && column + own > most {
            let rest = row.split_off(if keep > 0 { keep } else { row.len() });
            from = end(std::mem::replace(&mut row, rest), from);
            keep = 0;
            column = 0;
            for cell in &mut row {
                cell.column = column;
                column += cell.width;
            }
        }
        let width = if letter == "\t" { tab - column % tab } else { own };
        row.push(Cell {
            at,
            len,
            column,
            width,
        });
        (at, column) = (at + len, column + width);
        if space {
            keep = row.len();
        }
    }
    end(row, from);
    rows
}

#[derive(Debug, Clone)]
pub struct View {
    /// The first row on the screen.
    pub top: Spot,
    /// The first column on the screen, if lines are not wrapped.
    pub left: usize,
    pub rows: usize,
    pub columns: usize,
    pub wrap: bool,
    pub tab: usize,
    /// The column that going up and down holds on to, for as long as the
    /// cursor is still where that left it.
    goal: Option<(usize, usize)>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            top: Spot::default(),
            left: 0,
            rows: 1,
            columns: 80,
            wrap: true,
            tab: 4,
            goal: None,
        }
    }
}

impl View {
    fn line(rope: &Rope, line: usize) -> String {
        let mut text = rope.line(line).to_string();
        if text.ends_with('\n') {
            text.pop();
        }
        text
    }

    fn rows_of(&self, rope: &Rope, line: usize) -> Vec<Row> {
        lay_out(
            &Self::line(rope, line),
            self.wrap.then_some(self.columns),
            self.tab,
        )
    }

    /// A row that exists, however the text or the width has changed.
    fn sound(&self, rope: &Rope, spot: Spot) -> Spot {
        let line = spot.line.min(rope.len_lines() - 1);
        let row = match (line == spot.line, spot.row) {
            (false, _) => usize::MAX,
            (true, row) => row,
        };
        // Nearly always so, and then nothing has to be laid out.
        if row == 0 {
            return Spot { line, row };
        }
        let last = self.rows_of(rope, line).len() - 1;
        Spot {
            line,
            row: row.min(last),
        }
    }

    /// Go `by` rows down, or up if it is less than nothing.
    fn go(&self, rope: &Rope, from: Spot, by: isize) -> Spot {
        let mut spot = self.sound(rope, from);
        let mut left = by.unsigned_abs();
        if !self.wrap {
            let line = spot.line.saturating_add_signed(by).min(rope.len_lines() - 1);
            return Spot { line, row: 0 };
        }
        while left > 0 {
            if by > 0 {
                let more = self.rows_of(rope, spot.line).len() - 1 - spot.row;
                if left <= more {
                    spot.row += left;
                    break;
                }
                if spot.line + 1 >= rope.len_lines() {
                    spot.row += more;
                    break;
                }
                left -= more + 1;
                spot = Spot {
                    line: spot.line + 1,
                    row: 0,
                };
            } else {
                if left <= spot.row {
                    spot.row -= left;
                    break;
                }
                if spot.line == 0 {
                    spot.row = 0;
                    break;
                }
                left -= spot.row + 1;
                spot.line -= 1;
                spot.row = self.rows_of(rope, spot.line).len() - 1;
            }
        }
        spot
    }

    /// The row and the column that a place in the text is at.
    pub fn find(&self, rope: &Rope, place: usize) -> (Spot, usize) {
        let place = place.min(rope.len_chars());
        let line = rope.char_to_line(place);
        let at = place - rope.line_to_char(line);
        let rows = self.rows_of(rope, line);
        let row = rows.iter().rposition(|r| r.range.start <= at).unwrap_or(0);
        let column = rows[row].column_of(at);
        // Spaces that went over the edge.
        let column = if self.wrap {
            column.min(self.columns)
        } else {
            column
        };
        (Spot { line, row }, column)
    }

    /// The place in the text nearest to a column of a row.
    pub fn place(&self, rope: &Rope, spot: Spot, column: f32) -> usize {
        let spot = self.sound(rope, spot);
        let rows = self.rows_of(rope, spot.line);
        let row = &rows[spot.row];
        let cell = row
            .cells
            .iter()
            .find(|c| column < c.column as f32 + c.width as f32 / 2.0);
        let at = match (cell, row.cells.last()) {
            (Some(cell), _) => cell.at,
            // The end of this row is the start of the next.
            (None, Some(last)) if spot.row + 1 < rows.len() => last.at,
            (None, _) => row.range.end,
        };
        rope.line_to_char(spot.line) + at
    }

    /// The place under a point, in rows and columns from the top left.
    pub fn under(&self, rope: &Rope, row: isize, column: f32) -> usize {
        self.place(rope, self.go(rope, self.top, row), column + self.left as f32)
    }

    /// What is on the screen.
    pub fn shown(&self, rope: &Rope) -> Vec<Shown> {
        let top = self.sound(rope, self.top);
        let mut shown = Vec::with_capacity(self.rows);
        for line in top.line..rope.len_lines() {
            let text = Self::line(rope, line);
            let rows = lay_out(&text, self.wrap.then_some(self.columns), self.tab);
            for (n, row) in rows.into_iter().enumerate() {
                if line == top.line && n < top.row {
                    continue;
                }
                if shown.len() >= self.rows {
                    return shown;
                }
                let text = text.chars().skip(row.range.start).take(row.range.len()).collect();
                shown.push(Shown {
                    spot: Spot { line, row: n },
                    text,
                    row,
                });
            }
        }
        shown
    }

    /// Scroll, but keep the last row on the screen.
    pub fn scroll(&mut self, rope: &Rope, by: isize) {
        let end = Spot {
            line: rope.len_lines() - 1,
            row: usize::MAX,
        };
        let last = self.go(rope, end, 1 - self.rows.max(1) as isize);
        self.top = self.go(rope, self.top, by).min(last);
    }

    /// Scroll no further than needed to have a place on the screen.
    pub fn reveal(&mut self, rope: &Rope, place: usize) {
        let (spot, column) = self.find(rope, place);
        self.top = self.sound(rope, self.top).min(spot);
        let highest = self.go(rope, spot, 1 - self.rows.max(1) as isize);
        self.top = self.top.max(highest);
        if self.wrap {
            self.left = 0;
        } else {
            let least = (column + 1).saturating_sub(self.columns.max(1));
            self.left = self.left.clamp(least, column.max(least));
        }
    }

    /// Move the cursor by rows, and past the first or last one to the end.
    pub fn up_down(&mut self, text: &mut Text, by: isize, extend: bool) {
        let selection = text.selection();
        let (spot, column) = self.find(text.rope(), selection.head);
        let column = match self.goal {
            Some((head, goal)) if head == selection.head => goal,
            _ => column,
        };
        let to = self.go(text.rope(), spot, by);
        let head = match (to == spot, by < 0) {
            (true, true) => 0,
            (true, false) => text.len(),
            _ => self.place(text.rope(), to, column as f32),
        };
        text.select(if extend { selection.anchor } else { head }, head);
        self.goal = Some((head, column));
        self.reveal(text.rope(), head);
    }

    /// The first and the last place of the row that `place` is in.
    pub fn row_ends(&self, rope: &Rope, place: usize) -> (usize, usize) {
        let (spot, _) = self.find(rope, place);
        (self.place(rope, spot, -1.0), self.place(rope, spot, f32::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(line: &str, columns: usize) -> Vec<String> {
        let part = |r: Row| line.chars().skip(r.range.start).take(r.range.len()).collect();
        lay_out(line, Some(columns), 4).into_iter().map(part).collect()
    }

    fn view(rows: usize, columns: usize) -> View {
        View {
            rows,
            columns,
            ..View::default()
        }
    }

    #[test]
    fn lines_wrap_between_words() {
        assert_eq!(rows("good bread now", 9), ["good ", "bread now"]);
        // A word that just fits stays, and the space after it is not seen.
        assert_eq!(rows("good bread now", 10), ["good bread ", "now"]);
        assert_eq!(rows("good bread", 4), ["good ", "brea", "d"]);
        assert_eq!(rows("", 4), [""]);
        // Wide letters do not go over the edge, and one always fits.
        assert_eq!(rows("パンパン", 5), ["パン", "パン"]);
        assert_eq!(rows("パン", 1), ["パ", "ン"]);
    }

    #[test]
    fn tabs_go_to_the_next_stop() {
        let row = &lay_out("a\tb\t\tc", None, 4)[0];
        let columns: Vec<_> = row.cells.iter().map(|c| c.column).collect();
        assert_eq!(columns, [0, 1, 4, 5, 8, 12]);
    }

    #[test]
    fn every_place_is_found_again() {
        let rope = Rope::from_str("one two  three\n\n\tパン e\u{301} 👩‍👩‍👧 fourteen\nlast");
        for columns in 1..20 {
            let view = view(5, columns);
            let text = Text::new(&rope.to_string());
            let mut place = 0;
            while place < rope.len_chars() {
                let (spot, column) = view.find(&rope, place);
                let found = view.place(&rope, spot, column as f32);
                // Only spaces over the edge share a column.
                let between = rope.slice(place.min(found)..place.max(found)).to_string();
                assert!(between.trim().is_empty(), "{columns}: {place} became {found}");
                place = text.after(place);
            }
        }
    }

    #[test]
    fn up_and_down_hold_on_to_the_column() {
        let mut text = Text::new("a long line\nx\nanother one");
        let mut view = view(2, 40);
        text.select(8, 8);
        view.up_down(&mut text, 1, false);
        assert_eq!(text.selection().head, 13);
        view.up_down(&mut text, 1, true);
        assert_eq!((text.selection().anchor, text.selection().head), (13, 22));
        assert_eq!(view.top.line, 1);
        view.up_down(&mut text, 1, false);
        assert_eq!(text.selection().head, text.len());
        view.up_down(&mut text, -9, false);
        view.up_down(&mut text, -1, false);
        assert_eq!((text.selection().head, view.top.line), (0, 0));
    }

    #[test]
    fn only_what_fits_is_shown() {
        let rope = Rope::from_str("one two three\nfour\nfive");
        let mut view = view(3, 6);
        view.scroll(&rope, 1);
        let shown: Vec<_> = view.shown(&rope).into_iter().map(|s| s.text).collect();
        assert_eq!(shown, ["two ", "three", "four"]);
        view.scroll(&rope, 99);
        assert_eq!(view.top, Spot { line: 0, row: 2 });
        view.scroll(&rope, -99);
        assert_eq!(view.top, Spot::default());
        assert_eq!(view.under(&rope, 1, 1.0), 5);
        // The text got shorter meanwhile.
        view.top = Spot { line: 80, row: 3 };
        assert_eq!(view.shown(&rope).len(), 1);
    }

    #[test]
    fn long_lines_scroll_sideways_when_not_wrapped() {
        let rope = Rope::from_str(&"x".repeat(100));
        let mut view = View {
            wrap: false,
            ..view(3, 10)
        };
        view.reveal(&rope, 50);
        assert_eq!(view.left, 41);
        view.reveal(&rope, 45);
        assert_eq!(view.left, 41);
        view.reveal(&rope, 3);
        assert_eq!(view.left, 3);
    }

    #[test]
    fn a_long_text_costs_no_more_than_a_short_one() {
        let rope = Rope::from_str(&"a line of text\n".repeat(1_000_000));
        let mut view = view(40, 80);
        let start = std::time::Instant::now();
        for n in 0..100 {
            view.reveal(&rope, n * 140_000);
            assert_eq!(view.shown(&rope).len(), 40);
        }
        assert!(start.elapsed().as_secs() < 5);
    }
}
