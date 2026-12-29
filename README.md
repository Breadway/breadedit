# breadedit

The text editor for Bread OS. It is being built: spelling is not
checked yet.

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
- `find`: finding and replacing, with patterns if wanted.
- `view`: which part of the text is on the screen, and where. Only the lines
  that are needed are laid out, so the length of a file does not matter.
