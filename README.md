# breadedit

The text editor for Bread OS. In menus it is simply called Text Editor. Rust and
Slint, following the Bread UI Standard and the colours of Knead or the wallpaper.

## What it does

- **Keeps your text.** Changes that are not saved are kept within about a second
  and are there again after a crash or when the window is closed. A file that
  another program changed is never written over without asking.
- **Leaves files as they were:** encoding, line endings, permissions and links.
- **Large files.** Only the lines on the screen are laid out.
- **Coloured code**, matching brackets, and new lines that start where the last did.
- **Find and replace**, with patterns if wanted.
- **Spelling**, with the Hunspell dictionary of your language. Install one, such
  as `hunspell-en_us`. In code only comments are checked.

A right click, or the Menu key, shows what can be done. Besides the usual keys:

| Keys | |
|---|---|
| Ctrl+G | Go to a line |
| Ctrl+H | Replace |
| Alt+Up, Alt+Down | Move lines |
| Ctrl+D, Ctrl+Shift+D | Remove or double lines |
| Ctrl+Shift+T | Open what was closed last |
| Ctrl+comma | Settings |

## How it is built

`crates/breadedit` is the window. There is one for each desktop, and opening
another file hands it to that one. Changes that are not saved are kept as drafts
in `~/.local/state/breadedit`, and are there again after a crash.

`scripts/window.sh` uses the real window with made-up files. Run it inside a
private session, such as Knead's `scripts/hidden.sh`.

`crates/engine` holds the text and everything that keeps it safe:

- `text`: changes, the selection, undo and redo.
- `file`: reading and saving. A file keeps its encoding, line endings,
  permissions and links, and one that another program changed is not overwritten.
- `drafts`: unsaved changes, kept apart from the files in case of a crash.
- `moves`: words and whole lines.
- `colour`: what the parts of code are.
- `spell`: which words are wrong, with the dictionaries of Hunspell.
- `find`: finding and replacing, with patterns if wanted.
- `view`: which part of the text is on the screen, and where. Only the lines
  that are needed are laid out, so the length of a file does not matter.

## License

The source code in this repository is licensed under the MIT License; see
[LICENSE](LICENSE).

Third-party components and their licences are listed in
[THIRD_PARTY.md](THIRD_PARTY.md).
