#!/bin/sh
# Installs the menu entry, "Open with" and the right-click entries.
# Usage: install-menus.sh PREFIX [DESTDIR]
#
# A program in ~/.local comes before those in /usr, so for file types without a chosen
# default it would become the default. This puts back what was there before.
set -eu
prefix=$1
root=${2:-}
data=$(dirname "$0")/../gui/data
share=$root$prefix/share
entry=$share/applications/mediadig.desktop

types=$(sed -n 's/^MimeType=//p' "$data/mediadig.desktop" | tr ';' ' ')
# gio is what file managers use. xdg-mime overlooks programs with a quoted path.
if command -v gio >/dev/null; then
    default() { LC_ALL=C gio mime "$1" 2>/dev/null | sed -n '1s/^Default application.*: //p'; }
    keep() { gio mime "$2" "$1" >/dev/null; }
elif command -v xdg-mime >/dev/null; then
    default() { xdg-mime query default "$1" 2>/dev/null || true; }
    keep() { xdg-mime default "$1" "$2"; }
else
    default() { :; }
    keep() { :; }
fi
before=
if [ -z "$root" ]; then
    for type in $types; do
        before="$before $type=$(default "$type")"
    done
fi

put() { # source, target, mode
    mkdir -p "$(dirname "$2")"
    # The full path, because ~/.local/bin is often missing from the PATH of the desktop.
    sed "s|^Exec=mediadig-gui|Exec=$prefix/bin/mediadig-gui|" "$1" >"$2"
    chmod "$3" "$2"
}
put "$data/mediadig.desktop" "$entry" 644
put "$data/mediadig.nemo_action" "$share/nemo/actions/mediadig.nemo_action" 644
# KDE ignores these in the home folder if they are not executable.
put "$data/mediadig-servicemenu.desktop" "$share/kio/servicemenus/mediadig.desktop" 755

[ -z "$root" ] || exit 0
update-desktop-database -q "$share/applications" 2>/dev/null || true
for pair in $before; do
    type=${pair%%=*} old=${pair#*=}
    if [ -n "$old" ] && [ "$old" != mediadig.desktop ] && [ "$(default "$type")" = mediadig.desktop ]; then
        keep "$old" "$type"
        echo "$type still opens with ${old%.desktop}"
    fi
done
