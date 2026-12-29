#!/usr/bin/env bash
# Uses the window the way a person would, with made-up files. Run it inside a
# private session, such as Knead's scripts/hidden.sh. Pictures go to $SHOTS.
set -u
bin=${BREADEDIT:-$(dirname "$0")/../target/release/breadedit}
dir=$(mktemp -d); export HOME=$dir XDG_CONFIG_HOME=$dir/c XDG_STATE_HOME=$dir/s XDG_CACHE_HOME=$dir/k
bad=0; pid=
trap 'kill -9 $pid 2>/dev/null; rm -rf "$dir"' EXIT
ok() { if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "NOT ok: $1"; printf '  got:    %q\n  wanted: %q\n' "$2" "$3"; bad=1; fi; }
key() { wtype "$@"; sleep 0.25; }
# The key itself has to be pressed too, or Slint does not know of it.
ctrl() { key -M ctrl -P Control_L -k "$1" -p Control_L -m ctrl; }
shot() { [ -z "${SHOTS:-}" ] || env XDG_RUNTIME_DIR=${OUTER_RUNTIME:-$XDG_RUNTIME_DIR} WAYLAND_DISPLAY=${OUTER_DISPLAY:-$WAYLAND_DISPLAY} grim "$SHOTS/$1.png"; }
start() { "$bin" "$@" 2>>"$dir/err" & pid=$!; sleep 2; }

printf 'fn main() {\n    let bread = "pão 🍞";\n    println!("{bread}");\n}\n' > "$dir/a.rs"
start "$dir/a.rs"
shot 1-open
key -k End; key -k Return; key 'let more = 2;'
ctrl s
ok "typing, indent and saving" "$(sed -n 1,3p "$dir/a.rs")" $'fn main() {\nlet more = 2;\n    let bread = "pão 🍞";'
for _ in 1 2 3 4 5 6; do ctrl z; done; ctrl s
ok "undo goes back" "$(sed -n 2p "$dir/a.rs")" '    let bread = "pão 🍞";'
key -k Up; key -k End; shot 9-colours
if command -v wlrctl >/dev/null; then
    # To a corner first, since it only knows how far to go.
    mouse() { wlrctl pointer move -9999 -9999; wlrctl pointer move "$1" "$2"; sleep 0.1; }
    mouse 140 91; wlrctl pointer click; wlrctl pointer click; sleep 0.2; key 'cake'; ctrl s
    ok "a double click selects a word" "$(sed -n 2p "$dir/a.rs")" '    let cake = "pão 🍞";'
    ctrl z; ctrl z; ctrl z; ctrl z; ctrl s
    mouse 300 91; wlrctl pointer click right; sleep 0.3; shot 11-menu; key -k Escape
fi
ctrl f; key 'bread'; shot 2-find; key -k Escape
ctrl h; key 'bread'; key -k Escape
timeout 5 "$bin" "$dir/new.txt"; ok "a second one hands its file over and is done" $? 0
key 'Not saved yet'; sleep 1.6; shot 3-tabs
kill -9 $pid; wait $pid 2>/dev/null
ok "the file is not touched by a crash" "$(test -e "$dir/new.txt" && echo there)" ""
start; shot 4-back
ctrl s
ok "unsaved text is back after a crash" "$(cat "$dir/new.txt" 2>/dev/null)" "Not saved yet"
echo "theirs" > "$dir/new.txt"
key ' mine'; ctrl s; shot 5-changed
ok "what another program wrote stays" "$(cat "$dir/new.txt")" "theirs"
key -k Escape
if [ -n "${DICPATH:-}" ]; then
    ctrl n; key 'Some braed is good, but this tset is not.'; sleep 0.5
    key -k Home; ctrl Right; ctrl Right; shot 12-spelling
    key -k Menu; shot 13-suggestions; key -k Down; key -k Return; sleep 1.5
    ok "a wrong word is put right" "$(cat "$dir"/s/breadedit/drafts/*.json | grep -c 'Some bread is')" 1
    ctrl Page_Up
fi
ctrl a; ctrl c; ctrl n; ctrl v; ctrl v; sleep 1.5
ok "copy and paste" "$(cat "$dir"/s/breadedit/drafts/*.json | grep -c 'Not saved yet mineNot saved yet mine')" 1
ctrl comma; shot 6-settings; ctrl comma
if command -v kitty >/dev/null; then
    for _ in 1 2 3; do kitty --config NONE sh -c 'sleep 60' 2>/dev/null & sleep 1; done
    shot 8-narrow; pkill -P $$ kitty; sleep 1
fi
python3 -c "print('\n'.join(f'line {n} of a long file' for n in range(1000000)))" > "$dir/big.txt"
"$bin" "$dir/big.txt"; sleep 1.5; ctrl End; shot 7-big
awk '/^Pss:/{print "memory with a million lines: " int($2/1024) " MB"}' /proc/$pid/smaps_rollup
python3 -c "print('\n'.join(f'let value_{n} = \"some words\".len() + {n}; // a remark' for n in range(200000)))" > "$dir/big.rs"
"$bin" "$dir/big.rs"; sleep 1; ctrl End; sleep 0.5; shot 10-big-code
awk '/^Pss:/{print "memory with code too: " int($2/1024) " MB"}' /proc/$pid/smaps_rollup
sleep 1
a=$(awk '{print $14+$15}' /proc/$pid/stat); sleep 5; b=$(awk '{print $14+$15}' /proc/$pid/stat); echo "at rest for 5 s: $((b - a)) hundredths of a second of processor"
ok "nothing complained" "$(grep -v "xdg desktop settings" "$dir/err")" ""
exit $bad
