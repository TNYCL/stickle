#!/bin/sh
# Builds target/stickle_VERSION_ARCH.deb.
set -eu
cd "$(dirname "$0")/.."

cargo build --release --locked
version=$(target/release/stickle --version | cut -d' ' -f2)
arch=$(dpkg --print-architecture)
id=io.github.tnycl.Stickle
root=target/deb
share=$root/usr/share
extension=$share/gnome-shell/extensions/stickle@tnycl.github.io

rm -rf "$root"
install -Dm755 target/release/stickle "$root/usr/bin/stickle"
install -Dm644 data/$id.desktop -t "$share/applications"
install -Dm644 data/$id.metainfo.xml -t "$share/metainfo"
install -Dm644 data/$id.svg -t "$share/icons/hicolor/scalable/apps"
install -Dm644 data/$id-symbolic.svg -t "$share/icons/hicolor/symbolic/apps"
install -Dm644 extension/extension.js extension/metadata.json -t "$extension"
install -Dm644 packaging/copyright -t "$share/doc/stickle"

install -d "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: stickle
Version: $version
Architecture: $arch
Maintainer: TNYCL <TNYCL@users.noreply.github.com>
Installed-Size: $(du -sk --apparent-size "$root/usr" | cut -f1)
Depends: libc6 (>= 2.34), libgcc-s1, libglib2.0-0t64, libgtk-4-1 (>= 4.16), libadwaita-1-0 (>= 1.6), adwaita-icon-theme, librsvg2-common
Section: utils
Priority: optional
Homepage: https://github.com/TNYCL/stickle
Description: sticky notes for the Linux desktop
 Stickle puts colorful notes on your desktop, with formatting, checklists,
 search, a trash and daily backups. Each note is a plain Markdown file.
 .
 On GNOME 50 the included shell extension can keep notes on top of other
 windows. It is off until you enable it.
EOF

dpkg-deb --root-owner-group --build "$root" "target/stickle_${version}_$arch.deb"
