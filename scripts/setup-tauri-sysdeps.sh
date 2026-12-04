#!/usr/bin/env bash
set -euo pipefail

# Generates local pkg-config metadata and unversioned .so symlinks against
# installed Ubuntu GTK3/WebKit2GTK runtime shared libraries when *-dev packages
# are unavailable (e.g. distro apt version skew). Skips if system pkg-config
# already provides webkit2gtk-4.1.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SYS_LIBDIR="/usr/lib/x86_64-linux-gnu"
SHIM_DIR="${ROOT_DIR}/target/tauri-sysdeps"
LIB_DIR="${SHIM_DIR}/lib"
PC_DIR="${SHIM_DIR}/pkgconfig"

if pkg-config --exists webkit2gtk-4.1 gtk+-3.0 2>/dev/null; then
    exit 0
fi

mkdir -p "${LIB_DIR}" "${PC_DIR}"

link_so() {
    local base="$1"
    local runtime="$2"
    if [ -e "${SYS_LIBDIR}/${runtime}" ]; then
        ln -sf "${SYS_LIBDIR}/${runtime}" "${LIB_DIR}/${base}"
    fi
}

link_so "libwebkit2gtk-4.1.so" "libwebkit2gtk-4.1.so.0"
link_so "libjavascriptcoregtk-4.1.so" "libjavascriptcoregtk-4.1.so.0"
link_so "libsoup-3.0.so" "libsoup-3.0.so.0"
link_so "libgtk-3.so" "libgtk-3.so.0"
link_so "libgdk-3.so" "libgdk-3.so.0"
link_so "libcairo.so" "libcairo.so.2"
link_so "libcairo-gobject.so" "libcairo-gobject.so.2"
link_so "libpango-1.0.so" "libpango-1.0.so.0"
link_so "libpangocairo-1.0.so" "libpangocairo-1.0.so.0"
link_so "libharfbuzz.so" "libharfbuzz.so.0"
link_so "libgdk_pixbuf-2.0.so" "libgdk_pixbuf-2.0.so.0"
link_so "libglib-2.0.so" "libglib-2.0.so.0"
link_so "libgobject-2.0.so" "libgobject-2.0.so.0"
link_so "libgio-2.0.so" "libgio-2.0.so.0"
link_so "libgmodule-2.0.so" "libgmodule-2.0.so.0"
link_so "libatk-1.0.so" "libatk-1.0.so.0"
link_so "librsvg-2.so" "librsvg-2.so.2"
link_so "libdbus-1.so" "libdbus-1.so.3"

write_pc() {
    local name="$1"
    local version="$2"
    local libs="$3"
    local reqs="${4:-}"
    cat > "${PC_DIR}/${name}.pc" <<EOF
prefix=/usr
libdir=${LIB_DIR}

Name: ${name}
Description: Runtime shim for ${name}
Version: ${version}
Requires: ${reqs}
Libs: -L\${libdir} ${libs}
EOF
}

write_pc "glib-2.0" "2.84.0" "-lglib-2.0"
write_pc "gobject-2.0" "2.84.0" "-lgobject-2.0" "glib-2.0"
write_pc "gmodule-2.0" "2.84.0" "-lgmodule-2.0" "glib-2.0"
write_pc "gio-2.0" "2.84.0" "-lgio-2.0" "glib-2.0 gobject-2.0"
write_pc "gio-unix-2.0" "2.84.0" "-lgio-2.0" "gio-2.0"
write_pc "atk" "2.56.0" "-latk-1.0" "gobject-2.0"
write_pc "cairo" "1.18.0" "-lcairo"
write_pc "cairo-gobject" "1.18.0" "-lcairo-gobject" "cairo gobject-2.0"
write_pc "harfbuzz" "10.0.0" "-lharfbuzz"
write_pc "pango" "1.56.0" "-lpango-1.0" "gobject-2.0 harfbuzz"
write_pc "pangocairo" "1.56.0" "-lpangocairo-1.0" "pango cairo"
write_pc "gdk-pixbuf-2.0" "2.42.12" "-lgdk_pixbuf-2.0" "gobject-2.0 gio-2.0"
write_pc "gdk-3.0" "3.24.52" "-lgdk-3" "pango pangocairo gdk-pixbuf-2.0 cairo cairo-gobject"
write_pc "gdk-x11-3.0" "3.24.52" "-lgdk-3" "gdk-3.0"
write_pc "gdk-wayland-3.0" "3.24.52" "-lgdk-3" "gdk-3.0"
write_pc "gtk+-3.0" "3.24.52" "-lgtk-3" "gdk-3.0 atk cairo cairo-gobject gdk-pixbuf-2.0 gio-2.0"
write_pc "gtk+-unix-print-3.0" "3.24.52" "-lgtk-3" "gtk+-3.0"
write_pc "libsoup-3.0" "3.6.0" "-lsoup-3.0" "glib-2.0 gobject-2.0 gio-2.0"
write_pc "javascriptcoregtk-4.1" "2.52.6" "-ljavascriptcoregtk-4.1" "glib-2.0 gobject-2.0"
write_pc "webkit2gtk-4.1" "2.52.6" "-lwebkit2gtk-4.1" "gtk+-3.0 libsoup-3.0 javascriptcoregtk-4.1"
write_pc "librsvg-2.0" "2.62.1" "-lrsvg-2" "cairo gdk-pixbuf-2.0 gio-2.0"
write_pc "dbus-1" "1.14.10" "-ldbus-1"
