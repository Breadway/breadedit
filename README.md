# breadedit

The text editor for Bread OS. It is being built and has no window yet.

`crates/engine` holds the text and everything that keeps it safe:

- `text`: changes, the selection, undo and redo.
- `file`: reading and saving. A file keeps its encoding, line endings,
  permissions and links, and one that another program changed is not overwritten.
- `drafts`: unsaved changes, kept apart from the files in case of a crash.
- `find`: finding and replacing, with patterns if wanted.
- `view`: which part of the text is on the screen, and where. Only the lines
  that are needed are laid out, so the length of a file does not matter.
