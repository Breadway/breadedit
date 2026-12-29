//! What each part of a line of code is, for colouring it. What was read is
//! remembered every few lines, so that a change only costs what comes after it
//! on the screen.

use std::{
    collections::BTreeMap,
    ops::Range,
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant},
};

use ropey::Rope;
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// Lines between two places that can be gone on from.
const STEP: usize = 64;
/// A line this long was not written by a person, and is slow to read.
const LONG: usize = 4000;
/// Lines before the screen that are read when all of them would take too long.
const NEAR: usize = 100;
/// Farther than this from what is known, a guess has to do. It is only wrong
/// inside of something that began long before, and reading so much is slow.
const FAR: usize = 10_000;
/// More lines than this are not kept.
const MOST: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Plain,
    Comment,
    Text,
    Value,
    Keyword,
    Function,
    Type,
    Heading,
}

/// In characters from the start of the line. What is plain is left out.
pub type Span = (Range<usize>, Kind);

fn languages() -> &'static SyntaxSet {
    static ALL: OnceLock<SyntaxSet> = OnceLock::new();
    ALL.get_or_init(two_face::syntax::extra_newlines)
}

fn kind(stack: &ScopeStack) -> Kind {
    // The first that fits, from the innermost out.
    const KINDS: &[(&str, Kind)] = &[
        ("comment", Kind::Comment),
        ("constant.character.escape", Kind::Value),
        ("string", Kind::Text),
        ("constant", Kind::Value),
        ("keyword.operator", Kind::Plain),
        ("keyword", Kind::Keyword),
        ("storage.type.function", Kind::Keyword),
        ("storage", Kind::Keyword),
        ("entity.name.function", Kind::Function),
        ("support.function", Kind::Function),
        ("variable.function", Kind::Function),
        ("entity.name.tag", Kind::Keyword),
        ("entity.name.section", Kind::Heading),
        ("markup.heading", Kind::Heading),
        ("markup.raw", Kind::Text),
        ("markup.underline.link", Kind::Function),
        ("markup.bold", Kind::Type),
        ("markup.italic", Kind::Type),
        ("entity.name", Kind::Type),
        ("entity.other.attribute-name", Kind::Function),
        ("support.type", Kind::Type),
        ("support.class", Kind::Type),
    ];
    for scope in stack.as_slice().iter().rev() {
        let name = scope.build_string();
        let is = |what: &str| {
            name.strip_prefix(what)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        if let Some((_, kind)) = KINDS.iter().find(|(what, _)| is(what)) {
            return *kind;
        }
    }
    Kind::Plain
}

#[derive(Clone)]
struct Place {
    state: ParseState,
    stack: ScopeStack,
}

impl Place {
    fn new(language: &SyntaxReference) -> Self {
        Self {
            state: ParseState::new(language),
            stack: ScopeStack::new(),
        }
    }

    /// Read one line and go on to the next. The spans are only worked out if
    /// they are wanted.
    fn read(&mut self, line: &str, wanted: bool) -> Vec<Span> {
        let mut spans: Vec<Span> = Vec::new();
        if line.len() > LONG {
            return spans;
        }
        let Ok(changes) = self.state.parse_line(line, languages()) else {
            return spans;
        };
        let last = line.trim_end_matches('\n').len();
        let (mut byte, mut at) = (0, 0);
        let mut add = |to: usize, stack: &ScopeStack| {
            // What ends the line is not a part of it.
            let to = to.min(last);
            let end = at + line[byte..to].chars().count();
            let kind = if to > byte { kind(stack) } else { Kind::Plain };
            if kind != Kind::Plain {
                match spans.last_mut() {
                    Some((range, last)) if *last == kind && range.end == at => range.end = end,
                    _ => spans.push((at..end, kind)),
                }
            }
            (byte, at) = (to, end);
        };
        for (to, change) in changes {
            if wanted {
                add(to, &self.stack);
            }
            if self.stack.apply(&change).is_err() {
                self.stack = ScopeStack::new();
            }
        }
        if wanted {
            add(last, &self.stack);
        }
        spans
    }
}

pub struct Colours {
    language: &'static SyntaxReference,
    /// The state before every `STEP`th line, as far as it is known.
    places: Vec<Place>,
    /// Lines that were worked out already.
    lines: BTreeMap<usize, Vec<Span>>,
    /// The lines were read from near the screen, so they may be wrong.
    guessed: bool,
}

impl Colours {
    /// Returns nothing for plain text.
    pub fn new(path: &Path, first_line: &str) -> Option<Self> {
        let all = languages();
        let name = path.file_name()?.to_str()?;
        let end = path.extension().and_then(|e| e.to_str()).unwrap_or(name);
        let language = all
            .find_syntax_by_extension(name)
            .or_else(|| all.find_syntax_by_extension(end))
            .or_else(|| all.find_syntax_by_first_line(first_line))
            .filter(|l| l.name != "Plain Text")?;
        Some(Self {
            language,
            places: vec![Place::new(language)],
            lines: BTreeMap::new(),
            guessed: false,
        })
    }

    /// Whether it is written for people and only marked up.
    pub fn is_prose(&self) -> bool {
        matches!(
            self.name(),
            "Markdown" | "reStructuredText" | "AsciiDoc (Asciidoctor)" | "Org" | "LaTeX"
        )
    }

    pub fn name(&self) -> &str {
        &self.language.name
    }

    /// Everything from this line on may be another now.
    pub fn changed(&mut self, line: usize) {
        self.places.truncate(line / STEP + 1);
        self.lines.split_off(&line);
    }

    /// Read on from what is known until `line`, or until the time is up.
    /// Returns whether it is known now.
    pub fn go_on(&mut self, rope: &Rope, line: usize, time: Duration) -> bool {
        let start = Instant::now();
        while self.places.len() <= line / STEP {
            if start.elapsed() > time {
                return false;
            }
            let from = (self.places.len() - 1) * STEP;
            let mut place = self.places[self.places.len() - 1].clone();
            for line in rope.lines_at(from).take(STEP) {
                place.read(&line.to_string(), false);
            }
            self.places.push(place);
        }
        true
    }

    /// The spans of some lines. Returns false with them if they are a guess
    /// that is worth calling [`Self::go_on`] for.
    pub fn lines(&mut self, rope: &Rope, range: Range<usize>, time: Duration) -> (Vec<Vec<Span>>, bool) {
        let range = range.start..range.end.min(rope.len_lines());
        let far = range.start > (self.places.len() - 1) * STEP + FAR;
        let known = !far && self.go_on(rope, range.start, time);
        if known && self.guessed || self.lines.len() > MOST {
            self.lines.clear();
        }
        self.guessed = !known;
        if range.clone().any(|line| !self.lines.contains_key(&line)) {
            let (from, mut place) = if known {
                let step = range.start / STEP;
                (step * STEP, self.places[step].clone())
            } else {
                (range.start.saturating_sub(NEAR), Place::new(self.language))
            };
            for (line, text) in (from..range.end).zip(rope.lines_at(from)) {
                let spans = place.read(&text.to_string(), line >= range.start);
                if line >= range.start {
                    self.lines.insert(line, spans);
                }
            }
        }
        let all = range.map(|line| self.lines.get(&line).cloned().unwrap_or_default());
        (all.collect(), known || far)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG_TIME: Duration = Duration::from_secs(60);

    fn colours(name: &str) -> Colours {
        Colours::new(Path::new(name), "").unwrap()
    }

    #[test]
    fn code_is_told_apart() {
        let text = "// pão\nfn main() { let a = \"é\"; }\n";
        let (lines, known) = colours("a.rs").lines(&Rope::from_str(text), 0..2, LONG_TIME);
        assert!(known);
        assert_eq!(lines[0], [(0..6, Kind::Comment)]);
        assert!(lines[1].contains(&(3..7, Kind::Function)));
        assert!(lines[1].contains(&(20..23, Kind::Text)));
    }

    #[test]
    fn languages_are_known_by_name_or_first_line() {
        for name in [
            "a.py", "a.toml", "Makefile", "a.md", "a.json", "a.lua", "a.sh", "a.css",
        ] {
            assert!(Colours::new(Path::new(name), "").is_some(), "{name}");
        }
        assert!(Colours::new(Path::new("run"), "#!/bin/bash\n").is_some());
        assert!(Colours::new(Path::new("notes.txt"), "some words").is_none());
    }

    #[test]
    fn a_change_reaches_the_lines_after_it() {
        let mut rope = Rope::from_str(&"let a = 1;\n".repeat(500));
        let mut colours = colours("a.rs");
        assert_ne!(
            colours.lines(&rope, 400..401, LONG_TIME).0[0],
            [(0..10, Kind::Comment)]
        );
        rope.insert(rope.line_to_char(100), "/*");
        colours.changed(100);
        assert_eq!(
            colours.lines(&rope, 400..401, LONG_TIME).0[0],
            [(0..10, Kind::Comment)]
        );
    }

    #[test]
    fn far_lines_are_guessed_until_they_are_known() {
        let rope = Rope::from_str(&format!("/*{}", "let a = 1;\n".repeat(20_000)));
        let comment = [(0..10, Kind::Comment)];
        let mut colours = colours("a.rs");
        let (lines, known) = colours.lines(&rope, 9_000..9_001, Duration::ZERO);
        assert!(!known && lines[0] != comment);
        assert!(colours.go_on(&rope, 9_000, LONG_TIME));
        assert_eq!(
            colours.lines(&rope, 9_000..9_001, LONG_TIME),
            (vec![comment.to_vec()], true)
        );
        // Too far to be worth it, so nothing more is asked for.
        colours.changed(0);
        let (lines, settled) = colours.lines(&rope, 19_000..19_001, LONG_TIME);
        assert!(settled && lines[0] != comment);
    }
}
