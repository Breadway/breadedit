//! What each key does in the text, and the selection that the middle button
//! pastes.

use std::{
    io::Write,
    process::{Command, Stdio},
};

use slint::{SharedString, platform::Key};

use crate::{Editor, Shared, changed, command, draw, say};

/// Keep what is selected for the middle button.
pub fn set_selected(text: String) {
    std::thread::spawn(move || {
        let child = Command::new("wl-copy")
            .arg("--primary")
            .stdin(Stdio::piped())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut to) = child.stdin.take() {
                let _ = to.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    });
}

pub fn selected() -> String {
    let said = Command::new("wl-paste")
        .args(["--primary", "--no-newline"])
        .output();
    let text = said.ok().filter(|o| o.status.success()).map(|o| o.stdout);
    text.and_then(|t| String::from_utf8(t).ok())
        .unwrap_or_default()
        .replace("\r\n", "\n")
}

pub fn copy(window: &Editor, app: &Shared, cut: bool) {
    let text = {
        let mut app = app.borrow_mut();
        let text = &mut app.doc().text;
        // With nothing selected it is the whole line.
        if text.selection().is_empty() {
            let line = text.line_at(text.selection().head);
            let all = text.rope().slice(line.clone()).to_string();
            if cut {
                text.select(line.start, line.end);
            }
            all
        } else {
            text.selected()
        }
    };
    if text.is_empty() {
        return;
    }
    window.invoke_copy(text.into());
    if cut {
        app.borrow_mut().doc().text.paste("");
    }
}

/// Returns whether the key was for the text. A plain letter is not, since it
/// may still become another one.
pub fn press(window: &Editor, app: &Shared, key: &str, control: bool, shift: bool, alt: bool) -> bool {
    let is = |other: Key| key == SharedString::from(other).as_str();
    say(window, "");
    if control && !alt {
        let what = match key.to_lowercase().as_str() {
            "n" | "t" if !shift => "new",
            "t" => "reopen",
            "o" => "open",
            "s" if shift => "save-as",
            "s" => "save",
            "w" => "close",
            "f" => "find",
            "h" => "replace",
            "+" | "=" => "larger",
            "-" => "smaller",
            "0" => "size",
            _ => "",
        };
        if !what.is_empty() {
            command(window, app, what);
            return true;
        }
        match key.to_lowercase().as_str() {
            "g" | "l" => {
                window.invoke_open_bar(3);
                return true;
            }
            "," => {
                window.invoke_open_settings();
                return true;
            }
            "c" => {
                copy(window, app, false);
                return true;
            }
            "x" => copy(window, app, true),
            "v" => {
                let text = window.invoke_pasted().replace("\r\n", "\n");
                app.borrow_mut().doc().text.paste(&text);
            }
            _ => {}
        }
    }
    let shared = app;
    if is(Key::Menu) || shift && is(Key::F10) {
        window.invoke_open_menu();
        return true;
    }
    let known = {
        let mut app = shared.borrow_mut();
        let many = app.docs.len();
        if control && (is(Key::Tab) || is(Key::Backtab) || is(Key::PageUp) || is(Key::PageDown)) {
            let back = is(Key::Backtab) || is(Key::PageUp) || shift;
            app.current = (app.current + if back { many - 1 } else { 1 }) % many;
            drop(app);
            draw(
                window,
                &crate::APP.with_borrow(Clone::clone).expect("it is running"),
            );
            return true;
        }
        let tab = app.docs[app.current].tab(&app.settings);
        let width = app.settings.tab;
        let page = app.doc().view.rows.saturating_sub(1).max(1) as isize;
        let doc = app.doc();
        let (text, view) = (&mut doc.text, &mut doc.view);
        let selection = text.selection();
        let (head, range) = (selection.head, selection.range());
        let go = |to: usize| Some(to);
        let to = if is(Key::LeftArrow) {
            go(match () {
                () if control => text.word_before(head),
                () if !shift && !range.is_empty() => range.start,
                () => text.before(head),
            })
        } else if is(Key::RightArrow) {
            go(match () {
                () if control => text.word_after(head),
                () if !shift && !range.is_empty() => range.end,
                () => text.after(head),
            })
        } else if is(Key::Home) {
            let first = text.first_letter(head);
            let start = view.row_ends(text.rope(), head).0;
            // First to the first letter, then to the start of the line.
            go(match () {
                () if control => 0,
                () if start == text.line_at(head).start && head != first => first,
                () => start,
            })
        } else if is(Key::End) {
            go(if control {
                text.len()
            } else {
                view.row_ends(text.rope(), head).1
            })
        } else {
            None
        };
        if let Some(to) = to {
            text.select(if shift { selection.anchor } else { to }, to);
        }
        let rows = [
            (Key::UpArrow, -1),
            (Key::DownArrow, 1),
            (Key::PageUp, -page),
            (Key::PageDown, page),
        ];
        let rows = rows.into_iter().find(|(k, _)| is(*k)).map(|(_, by)| by);
        let mut known = to.is_some() || rows.is_some();
        match rows {
            Some(by) if alt => text.move_lines(by > 0),
            Some(by) if control => {
                doc.wheel(0.0, -by as f32);
                drop(app);
                draw(
                    window,
                    &crate::APP.with_borrow(Clone::clone).expect("it is running"),
                );
                return true;
            }
            Some(by) => view.up_down(text, by, shift),
            None if known => {}
            None => {
                known = true;
                match () {
                    () if is(Key::Return) => text.new_line(),
                    () if is(Key::Backspace) && control => text.erase_word(true),
                    () if is(Key::Delete) && control => text.erase_word(false),
                    () if is(Key::Backspace) => text.backspace(),
                    () if is(Key::Delete) => text.delete(),
                    () if is(Key::Backtab) || is(Key::Tab) && shift => text.outdent(width),
                    () if is(Key::Tab) && text.is_many_lines() => text.indent(&tab),
                    () if is(Key::Tab) => text.type_in(&tab),
                    () if is(Key::Escape) => text.select(head, head),
                    () if control && !alt => match key.to_lowercase().as_str() {
                        "z" if shift => drop(text.redo()),
                        "y" => drop(text.redo()),
                        "z" => drop(text.undo()),
                        "a" => text.select(0, text.len()),
                        "d" if shift => text.double_lines(),
                        "d" => {
                            let line = text.line_at(head);
                            text.select(line.start, line.end);
                            text.paste("");
                        }
                        // Nothing else may be typed with Control held.
                        _ => {}
                    },
                    () => known = false,
                }
            }
        }
        if known {
            doc.reveal();
        }
        known
    };
    if known {
        changed(window, shared);
    }
    known
}
