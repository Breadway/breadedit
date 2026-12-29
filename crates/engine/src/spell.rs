//! Which words are not in the dictionary, and what they may have meant.

use std::{
    env, fs,
    io::{self, Write},
    ops::Range,
    path::{Path, PathBuf},
};

use spellbook::Dictionary;

use crate::colour::{Kind, Span};

/// A longer line was not written by a person.
const LONG: usize = 4000;

pub struct Spelling {
    words: Dictionary,
    /// The words the user added, one on each line.
    own: PathBuf,
    /// Whether the letters are others than those of western Europe.
    other_letters: bool,
}

fn is_other(c: char) -> bool {
    c.is_alphabetic() && c > '\u{24f}'
}

/// The dictionary for the user's language, without its ending.
pub fn dictionary() -> Option<PathBuf> {
    let set = |name| env::var(name).ok().filter(|v| !v.is_empty());
    let language = set("LC_ALL")
        .or_else(|| set("LC_MESSAGES"))
        .or_else(|| set("LANG"))?;
    let language = language.split(['.', '@']).next()?.to_owned();
    let folders = env::var_os("DICPATH").map(|all| env::split_paths(&all).collect::<Vec<_>>());
    let folders =
        folders.unwrap_or_else(|| vec!["/usr/share/hunspell".into(), "/usr/share/myspell/dicts".into()]);
    let whole = |path: &PathBuf| path.with_extension("aff").exists() && path.with_extension("dic").exists();
    let exact = folders.iter().map(|f| f.join(&language)).find(whole);
    // Another country's is better than none.
    let near = || {
        let start = format!("{}_", language.split('_').next()?);
        let names = folders
            .iter()
            .filter_map(|f| fs::read_dir(f).ok())
            .flatten()
            .flatten();
        let mut near: Vec<_> = names
            .filter(|e| e.file_name().to_string_lossy().starts_with(&start))
            .map(|e| e.path().with_extension(""))
            .filter(whole)
            .collect();
        near.sort();
        near.into_iter().next()
    };
    exact.or_else(near)
}

/// Old dictionaries say in which encoding they are.
fn decode(bytes: &[u8], named: &[u8]) -> String {
    let start = String::from_utf8_lossy(&named[..named.len().min(4000)]);
    let name = start
        .lines()
        .find_map(|l| l.trim_start_matches('\u{feff}').strip_prefix("SET "));
    let encoding = name.and_then(|n| encoding_rs::Encoding::for_label(n.trim().as_bytes()));
    encoding
        .unwrap_or(encoding_rs::UTF_8)
        .decode(bytes)
        .0
        .into_owned()
}

impl Spelling {
    /// Slow, so not for the thread that draws.
    pub fn open(dictionary: &Path, own: PathBuf) -> Result<Self, String> {
        let read = |end| fs::read(dictionary.with_extension(end)).map_err(|why| why.to_string());
        let (rules, words) = (read("aff")?, read("dic")?);
        let (rules, words) = (decode(&rules, &rules), decode(&words, &rules));
        let other = words
            .lines()
            .skip(1)
            .take(2000)
            .filter(|w| w.chars().any(is_other))
            .count();
        let latin = words.lines().skip(1).take(2000).count() - other;
        let mut words = Dictionary::new(&rules, &words).map_err(|why| why.to_string())?;
        for word in fs::read_to_string(&own).unwrap_or_default().lines() {
            let _ = words.add(word);
        }
        Ok(Self {
            words,
            own,
            other_letters: other > latin,
        })
    }

    pub fn suggest(&self, word: &str) -> Vec<String> {
        let mut all = Vec::new();
        self.words.suggest(&word.replace('’', "'"), &mut all);
        all.truncate(5);
        all
    }

    /// Never complain about this word again.
    pub fn learn(&mut self, word: &str) -> io::Result<()> {
        let word = word.replace('’', "'");
        let _ = self.words.add(&word);
        let mut file = fs::OpenOptions::new().create(true).append(true).open(&self.own)?;
        writeln!(file, "{word}")
    }

    /// The wrong words of a line, in characters. `spans` are the parts of it
    /// if it is code, where only what people wrote to each other is looked at.
    pub fn wrong(&self, line: &str, spans: Option<&[Span]>, prose: bool) -> Vec<Range<usize>> {
        if line.len() > LONG {
            return Vec::new();
        }
        let is_words = |at: &Range<usize>| {
            let kind = spans.and_then(|all| {
                all.iter()
                    .find(|(range, _)| range.start <= at.start && at.end <= range.end)
            });
            match kind.map_or(Kind::Plain, |(_, kind)| *kind) {
                Kind::Comment => true,
                Kind::Text | Kind::Function => false,
                _ => prose,
            }
        };
        let good = |word: &str| self.words.check(&word.replace('’', "'"));
        let found = words(line).into_iter().filter(|(at, word)| {
            word.chars().any(is_other) == self.other_letters && is_words(at) && !good(word)
        });
        found.map(|(at, _)| at).collect()
    }
}

/// The words that can be looked up. Names, addresses and code are left out.
fn words(line: &str) -> Vec<(Range<usize>, String)> {
    let chars: Vec<char> = line.chars().collect();
    let in_word = |n: usize| {
        let near = |n: Option<usize>| n.and_then(|n| chars.get(n)).is_some_and(|c| c.is_alphabetic());
        chars[n].is_alphabetic()
            || matches!(chars[n], '\u{300}'..='\u{36f}')
            || matches!(chars[n], '\'' | '’') && near(n.checked_sub(1)) && near(Some(n + 1))
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at].is_whitespace() {
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && !chars[at].is_whitespace() {
            at += 1;
        }
        let part = &chars[start..at];
        let inside = |n: usize| n > 0 && part.get(n + 1).is_some_and(|c| c.is_alphanumeric());
        let is_code = part.iter().enumerate().any(|(n, c)| match c {
            '_' | '/' | '\\' | '@' | '=' | '<' | '>' | '$' | '#' | '~' => inside(n) || *c == '@',
            '.' | ':' => inside(n) && part[n - 1].is_alphanumeric(),
            c => c.is_numeric(),
        });
        if is_code {
            continue;
        }
        let mut n = start;
        while n < at {
            let from = n;
            while n < at && in_word(n) {
                n += 1;
            }
            if n == from {
                n += 1;
                continue;
            }
            let word = &chars[from..n];
            let named = word.iter().skip(1).any(|c| c.is_uppercase());
            if word.len() > 1 && !named {
                found.push((from..n, word.iter().collect()));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_are_looked_at() {
        let line =
            "Good bread, isn't it? See https://a.example/x, a_name, someName, NASA, file.txt or x2 (now).";
        let all: Vec<_> = words(line).into_iter().map(|(_, w)| w).collect();
        assert_eq!(all, ["Good", "bread", "isn't", "it", "See", "or", "now"]);
        assert_eq!(words("é pão")[0], (2..5, "pão".into()));
    }

    #[test]
    fn wrong_words_are_found_and_learned() {
        let folder = env::temp_dir().join(format!("breadedit-spell-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // In an old encoding.
        fs::write(folder.join("xx.aff"), "SET ISO8859-1\nTRY abcdeghiorst\n").unwrap();
        fs::write(folder.join("xx.dic"), b"4\ngood\nbread\ncaf\xE9\nthe\n").unwrap();
        let open = || Spelling::open(&folder.join("xx"), folder.join("own")).unwrap();
        let mut spelling = open();
        assert_eq!(spelling.wrong("Good braed the café", None, true), vec![5..10; 1]);
        assert!(spelling.suggest("braed").contains(&"bread".into()));
        // Another script is not a mistake.
        assert!(spelling.wrong("パン хлеб", None, true).is_empty());
        let spans = [(6..14, Kind::Comment)];
        assert_eq!(
            spelling.wrong("braed // braed", Some(&spans), false),
            vec![9..14; 1]
        );
        spelling.learn("braed").unwrap();
        assert!(spelling.wrong("braed", None, true).is_empty());
        assert!(open().wrong("braed", None, true).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }
}
