#!/bin/sh
# Package a release build as Eshvi-n.app, or as Eshvi.app if the binary is eshvi (unsigned).
#   scripts/bundle-macos.sh [path/to/eshvi-n or path/to/eshvi] [out dir]
# svtrace and slang (scripts/build-slang.sh) go beside the program when both are found:
# SVTRACE and SLANG in the environment, else svtrace beside the binary and slang
# in ~/.cache/slang-v12.1/bin. Without them the bundle is as it was, with a note.
set -eu
bin=${1:-target/release/eshvi-n}
out=${2:-target/release}
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
case $(basename "$bin") in
  eshvi) name=Eshvi exe=eshvi ;;
  *) name=Eshvi-n exe=eshvi-n ;;
esac
app="$out/$name.app"

bindir=$(dirname "$bin")
svtrace=${SVTRACE:-$bindir/svtrace}
slang=${SLANG:-${XDG_CACHE_HOME:-$HOME/.cache}/slang-v12.1/bin/slang}
with_trace=0
if [ -x "$svtrace" ] && [ -x "$slang" ]; then
  [ -f "$(dirname "$slang")/slang-LICENSES.txt" ] ||
    { echo "bundle: $(dirname "$slang")/slang-LICENSES.txt is missing; run scripts/build-slang.sh" >&2; exit 1; }
  with_trace=1
else
  echo "bundle: svtrace ($svtrace) or slang ($slang) not found; the signal trace is left out" >&2
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/$exe"
if [ "$with_trace" = 1 ]; then
  cp "$svtrace" "$app/Contents/MacOS/svtrace"
  cp "$slang" "$app/Contents/MacOS/slang"
fi
cp "$root/assets/icon/$exe.icns" "$app/Contents/Resources/$exe.icns"
# The icons', the grammar's and the Rust crates' licenses ask for their credit and text
# to go with every copy.
{
  cat "$root/assets/THIRD-PARTY-NOTICES.txt"
  printf '\n\n===== Rust crates =====\n\n'
  cat "$root/assets/rust-crates.LICENSES.txt"
  printf '\n\n===== Material Icon Theme =====\n\n'
  cat "$root/assets/material-icons.LICENSE"
  printf '\n\n===== Codicons =====\n\n'
  cat "$root/assets/codicons/LICENSE"
  printf '\n\n===== SystemVerilog grammar =====\n\n'
  cat "$root/assets/syntaxes/SystemVerilog.LICENSE"
  if [ "$with_trace" = 1 ]; then
    printf '\n\n===== slang, and what it links statically =====\n\n'
    cat "$(dirname "$slang")/slang-LICENSES.txt"
  fi
} > "$app/Contents/Resources/THIRD-PARTY-NOTICES.txt"
# The document types: Open With offers it for folders and text, never as the default; any other
# file can be dropped on its icon.
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundleDisplayName</key><string>$name</string>
  <key>CFBundleIdentifier</key><string>io.github.aviyn.$exe</string>
  <key>CFBundleExecutable</key><string>$exe</string>
  <key>CFBundleIconFile</key><string>$exe</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Folder</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.folder</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Text</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.text</string><string>public.source-code</string><string>public.script</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Verilog</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>CFBundleTypeExtensions</key><array><string>sv</string><string>svh</string><string>v</string><string>vh</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>File</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>None</string>
      <key>LSItemContentTypes</key><array><string>public.data</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST
# Seal the bundle with an ad-hoc signature. Unsealed, macOS calls a
# downloaded copy "damaged"; sealed, it asks once to allow an unknown
# developer (or clear quarantine: xattr -dr com.apple.quarantine <the app>).
codesign --force --deep --sign - "$app"
echo "$app"
