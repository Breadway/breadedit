//! One text, what is selected in it, and every step back. Places are counted in
//! characters.

use std::ops::Range;

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

/// Longer than anything people see as one letter.
const NEAR: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    /// Where it began.
    pub anchor: usize,
    /// Where the cursor is.
    pub head: usize,
}

impl Selection {
    pub fn at(place: usize) -> Self {
        Self {
            anchor: place,
            head: place,
        }
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Debug, Clone)]
struct Change {
    at: usize,
    removed: String,
    added: String,
}

/// What one undo takes back.
#[derive(Debug, Clone)]
struct Step {
    changes: Vec<Change>,
    before: Selection,
    after: Selection,
    id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    Typing,
    Erasing,
    Other,
}

#[derive(Debug, Clone)]
pub struct Text {
    rope: Rope,
    selection: Selection,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The next letter may belong to the step before it.
    doing: Doing,
    next: u64,
    /// The step that was the last one when it was saved.
    saved: Option<u64>,
    /// The first place that changed since somebody asked.
    touched: Option<usize>,
}

impl Text {
    /// A text that is as it is on the disk.
    pub fn new(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            selection: Selection::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            doing: Doing::Other,
            next: 1,
            saved: Some(0),
            touched: None,
        }
    }

    /// One that came back after a crash, so it is not on the disk.
    pub fn recovered(text: &str) -> Self {
        Self {
            saved: None,
            ..Self::new(text)
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn select(&mut self, anchor: usize, head: usize) {
        let most = self.len();
        self.selection = Selection {
            anchor: anchor.min(most),
            head: head.min(most),
        };
        self.doing = Doing::Other;
    }

    pub fn selected(&self) -> String {
        self.rope.slice(self.selection.range()).to_string()
    }

    fn state(&self) -> u64 {
        self.undo.last().map_or(0, |step| step.id)
    }

    /// Another number whenever the text is another one.
    pub fn version(&self) -> u64 {
        self.state()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn is_changed(&self) -> bool {
        self.saved != Some(self.state())
    }

    pub fn was_saved(&mut self) {
        self.saved = Some(self.state());
        // What follows has to be a step of its own, or it would look saved too.
        self.doing = Doing::Other;
    }

    /// The first place that is another one than when this was last asked.
    pub fn take_touched(&mut self) -> Option<usize> {
        self.touched.take()
    }

    fn touch(&mut self, at: usize) {
        self.touched = Some(self.touched.map_or(at, |t| t.min(at)));
    }

    fn put(rope: &mut Rope, at: usize, removed: usize, added: &str) {
        rope.remove(at..at + removed);
        rope.insert(at, added);
    }

    /// Whether this goes on with what the last step was doing.
    fn goes_on(&self, doing: Doing, change: &Change) -> bool {
        if doing == Doing::Other || doing != self.doing || !self.redo.is_empty() {
            return false;
        }
        let Some([last]) = self.undo.last().map(|step| &step.changes[..]) else {
            return false;
        };
        match doing {
            Doing::Typing => {
                let end = last.at + last.added.chars().count();
                let new_word = last.added.ends_with(char::is_whitespace)
                    && !change.added.starts_with(char::is_whitespace);
                change.at == end && change.removed.is_empty() && !new_word && !last.added.contains('\n')
            }
            _ => {
                last.added.is_empty()
                    && (change.at + change.removed.chars().count() == last.at || change.at == last.at)
            }
        }
    }

    fn apply(&mut self, doing: Doing, changes: Vec<Change>, after: Selection) {
        if changes.iter().all(|c| c.removed == c.added) {
            self.selection = after;
            return;
        }
        for c in &changes {
            self.touch(c.at);
            Self::put(&mut self.rope, c.at, c.removed.chars().count(), &c.added);
        }
        let before = std::mem::replace(&mut self.selection, after);
        let id = self.next;
        self.next += 1;
        let joins = matches!(&changes[..], [change] if self.goes_on(doing, change));
        self.doing = doing;
        self.redo.clear();
        if joins && let Some(step) = self.undo.last_mut() {
            let (last, new) = (&mut step.changes[0], &changes[0]);
            if doing == Doing::Typing {
                last.added.push_str(&new.added);
            } else if new.at == last.at {
                last.removed.push_str(&new.removed);
            } else {
                last.removed.insert_str(0, &new.removed);
                last.at = new.at;
            }
            (step.after, step.id) = (after, id);
            return;
        }
        self.undo.push(Step {
            changes,
            before,
            after,
            id,
        });
    }

    fn change(&self, range: Range<usize>, added: &str) -> Change {
        Change {
            at: range.start,
            removed: self.rope.slice(range).to_string(),
            added: added.to_owned(),
        }
    }

    /// Put `text` in place of what is selected, as typing does.
    pub fn type_in(&mut self, text: &str) {
        let change = self.change(self.selection.range(), text);
        let after = Selection::at(change.at + text.chars().count());
        self.apply(Doing::Typing, vec![change], after);
    }

    /// The same as a step of its own, for what is pasted or dropped.
    pub fn paste(&mut self, text: &str) {
        self.doing = Doing::Other;
        self.type_in(text);
        self.doing = Doing::Other;
    }

    fn erase(&mut self, range: Range<usize>) {
        let doing = if self.selection.is_empty() {
            Doing::Erasing
        } else {
            Doing::Other
        };
        let change = self.change(range, "");
        let after = Selection::at(change.at);
        self.apply(doing, vec![change], after);
    }

    /// Erase what is selected, or else the letter before the cursor.
    pub fn backspace(&mut self) {
        let range = self.selection.range();
        let start = if range.is_empty() {
            self.before(range.start)
        } else {
            range.start
        };
        self.erase(start..range.end);
    }

    /// Erase what is selected, or else the letter after the cursor.
    pub fn delete(&mut self) {
        let range = self.selection.range();
        let end = if range.is_empty() {
            self.after(range.end)
        } else {
            range.end
        };
        self.erase(range.start..end);
    }

    /// Several changes in one step. The places are those of the text as it is
    /// now, in order and apart from each other. Returns false, and changes
    /// nothing, if they are not.
    pub fn replace(&mut self, all: &[(Range<usize>, String)]) -> bool {
        let sound = |r: &Range<usize>| r.start <= r.end && r.end <= self.len();
        let apart = all.windows(2).all(|two| two[0].0.end <= two[1].0.start);
        if all.is_empty() || !apart || !all.iter().all(|(r, _)| sound(r)) {
            return false;
        }
        // From the end, so that the places before stay right.
        let changes = all
            .iter()
            .rev()
            .map(|(r, text)| self.change(r.clone(), text))
            .collect();
        let moved = |place: usize| {
            let mut now = place;
            for (range, text) in all.iter().filter(|(r, _)| r.start < place) {
                let gone = range.end.min(place) - range.start;
                now = now - gone
                    + if range.end <= place {
                        text.chars().count()
                    } else {
                        0
                    };
            }
            now
        };
        let after = Selection {
            anchor: moved(self.selection.anchor),
            head: moved(self.selection.head),
        };
        self.apply(Doing::Other, changes, after);
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        for c in step.changes.iter().rev() {
            self.touch(c.at);
            Self::put(&mut self.rope, c.at, c.added.chars().count(), &c.removed);
        }
        self.selection = step.before;
        self.redo.push(step);
        self.doing = Doing::Other;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        for c in &step.changes {
            self.touch(c.at);
            Self::put(&mut self.rope, c.at, c.removed.chars().count(), &c.added);
        }
        self.selection = step.after;
        self.undo.push(step);
        self.doing = Doing::Other;
        true
    }

    /// The end of the letter that starts here. One letter may be many characters.
    pub fn after(&self, place: usize) -> usize {
        let near = self.rope.slice(place..(place + NEAR).min(self.len())).to_string();
        place + near.graphemes(true).next().map_or(0, |g| g.chars().count())
    }

    /// The start of the letter that ends here.
    pub fn before(&self, place: usize) -> usize {
        let near = self.rope.slice(place.saturating_sub(NEAR)..place).to_string();
        place - near.graphemes(true).next_back().map_or(0, |g| g.chars().count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_one_step_back() {
        let mut text = Text::new("");
        for c in ["g", "o", "o", "d", " ", "b", "r", "e", "a", "d"] {
            text.type_in(c);
        }
        assert!(text.undo());
        assert_eq!(text.rope().to_string(), "good ");
        assert!(text.undo());
        assert!(!text.is_changed() && text.is_empty() && !text.undo());
        assert!(text.redo() && text.redo() && !text.redo());
        assert_eq!(text.rope().to_string(), "good bread");
    }

    #[test]
    fn typing_after_saving_is_not_saved() {
        let mut text = Text::new("");
        text.type_in("a");
        text.was_saved();
        text.type_in("b");
        assert!(text.is_changed());
        text.undo();
        assert!(!text.is_changed());
        // Another way on from here is not what was saved, however alike.
        text.undo();
        text.type_in("a");
        assert!(text.is_changed());
        assert!(Text::recovered("a").is_changed());
    }

    #[test]
    fn a_letter_of_many_characters_goes_at_once() {
        let mut text = Text::new("a👩‍👩‍👧e\u{301}");
        text.select(100, 100);
        text.backspace();
        assert_eq!(text.rope().to_string(), "a👩‍👩‍👧");
        text.backspace();
        assert_eq!(text.rope().to_string(), "a");
        text.undo();
        assert_eq!(text.rope().to_string(), "a👩‍👩‍👧e\u{301}");
    }

    #[test]
    fn many_changes_are_one_step_and_keep_the_cursor() {
        let mut text = Text::new("one two one");
        text.select(6, 6);
        assert!(text.replace(&[(0..3, "three".into()), (8..11, "x".into())]));
        assert_eq!(text.rope().to_string(), "three two x");
        assert_eq!(text.selection(), Selection::at(8));
        assert!(!text.replace(&[(3..5, String::new()), (4..6, String::new())]));
        assert!(!text.replace(&[(0..99, String::new())]));
        assert_eq!((text.take_touched(), text.take_touched()), (Some(0), None));
        text.undo();
        assert_eq!(text.rope().to_string(), "one two one");
    }

    #[test]
    fn any_changes_can_be_taken_back_and_done_again() {
        // The same numbers every time, so a failure can be looked at.
        let mut seed = 7_u64;
        let mut random = |most: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % most.max(1)
        };
        let start = "brood, pão e pain 🍞\nzweite Zeile\n";
        let mut text = Text::new(start);
        for _ in 0..4000 {
            let (a, b) = (random(text.len() + 1), random(text.len() + 1));
            match random(9) {
                0 => text.select(a, b),
                1 | 2 => text.type_in(["x", " ", "\n", "é", "🍞"][random(5)]),
                3 => text.backspace(),
                4 => text.delete(),
                5 => text.paste("two\nlines"),
                6 => drop(text.replace(&[(a.min(b)..a.max(b), "r".into())])),
                7 => drop(text.undo()),
                _ => drop(text.redo()),
            }
            let place = text.selection();
            assert!(place.anchor <= text.len() && place.head <= text.len());
        }
        while text.redo() {}
        let end = text.rope().to_string();
        while text.undo() {}
        assert_eq!(text.rope().to_string(), start);
        assert!(!text.is_changed());
        while text.redo() {}
        assert_eq!(text.rope().to_string(), end);
    }
}
