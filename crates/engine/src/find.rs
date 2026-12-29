//! Finding, and what to put in place of it.

use std::ops::Range;

use regex::{Captures, Regex, RegexBuilder};

/// More than this are not worth counting.
const MOST: usize = 100_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Find {
    pub what: String,
    pub same_case: bool,
    pub whole_words: bool,
    /// `what` is a pattern, and `$1` stands for a part of it.
    pub pattern: bool,
}

impl Find {
    fn regex(&self) -> Result<Regex, String> {
        let what = if self.pattern {
            self.what.clone()
        } else {
            regex::escape(&self.what)
        };
        let what = if self.whole_words {
            format!(r"\b(?:{what})\b")
        } else {
            what
        };
        let made = RegexBuilder::new(&what)
            .case_insensitive(!self.same_case)
            .multi_line(true)
            .build();
        made.map_err(|error| match error {
            regex::Error::CompiledTooBig(_) => "This pattern is too large".into(),
            _ => "This pattern is not complete".into(),
        })
    }

    fn each<T>(
        &self,
        text: &str,
        mut with: impl FnMut(Range<usize>, &Captures) -> T,
    ) -> Result<Vec<T>, String> {
        if self.what.is_empty() {
            return Ok(Vec::new());
        }
        // Found by byte and told by character, counting on from the last one.
        let (mut byte, mut place) = (0, 0);
        let regex = self.regex()?;
        let all = regex.captures_iter(text).filter_map(|found| {
            let whole = found.get(0).filter(|m| !m.is_empty())?;
            let start = place + text[byte..whole.start()].chars().count();
            let end = start + whole.as_str().chars().count();
            (byte, place) = (whole.end(), end);
            Some(with(start..end, &found))
        });
        Ok(all.take(MOST).collect())
    }
}

/// Every place it is at, in characters, or why it cannot be looked for.
pub fn find_all(text: &str, find: &Find) -> Result<Vec<Range<usize>>, String> {
    find.each(text, |range, _| range)
}

/// What to give to [`crate::Text::replace`] to change all of them.
pub fn replacements(text: &str, find: &Find, with: &str) -> Result<Vec<(Range<usize>, String)>, String> {
    find.each(text, |range, found| {
        let mut new = String::new();
        if find.pattern {
            found.expand(with, &mut new);
        } else {
            new.push_str(with);
        }
        (range, new)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(what: &str) -> Find {
        Find {
            what: what.into(),
            ..Find::default()
        }
    }

    #[test]
    fn places_are_characters() {
        let text = "Pão e pão, 🍞 pão.";
        assert_eq!(find_all(text, &find("PÃO")).unwrap(), [0..3, 6..9, 13..16]);
        let same = Find {
            same_case: true,
            ..find("pão")
        };
        assert_eq!(find_all(text, &same).unwrap().len(), 2);
        assert!(find_all(text, &find("")).unwrap().is_empty());
        // Signs mean only themselves.
        assert_eq!(find_all("a.b axb", &find("a.b")).unwrap(), vec![0..3; 1]);
    }

    #[test]
    fn words_and_patterns() {
        let words = Find {
            whole_words: true,
            ..find("bread")
        };
        assert_eq!(find_all("bread breadth", &words).unwrap(), vec![0..5; 1]);
        let pattern = Find {
            pattern: true,
            ..find(r"^(\w+)=(\w+)$")
        };
        let new = replacements("a=1\nb=2", &pattern, "$2=$1").unwrap();
        assert_eq!(new, [(0..3, "1=a".into()), (4..7, "2=b".into())]);
        assert_eq!(replacements("x", &find("x"), "$1").unwrap()[0].1, "$1");
        let broken = Find {
            pattern: true,
            ..find("(")
        };
        assert!(find_all("(", &broken).is_err());
        // Matches nothing, everywhere.
        let empty = Find {
            pattern: true,
            ..find("x*")
        };
        assert!(find_all("abc", &empty).unwrap().is_empty());
    }
}
