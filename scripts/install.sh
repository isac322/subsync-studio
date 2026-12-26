#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
root=${DESTDIR:-}${PREFIX:-/usr}
id=com.bhyoo.SubsyncStudio
install -Dm755 "${BINARY:-target/release/subsync-studio}" "$root/bin/subsync-studio"
install -Dm644 "packaging/linux/$id.desktop" "$root/share/applications/$id.desktop"
install -Dm644 "packaging/linux/$id.svg" "$root/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 "packaging/linux/$id.metainfo.xml" "$root/share/metainfo/$id.metainfo.xml"
install -Dm644 LICENSE "$root/share/licenses/subsync-studio/LICENSE"
install -Dm644 THIRD-PARTY-NOTICES "$root/share/licenses/subsync-studio/THIRD-PARTY-NOTICES"
