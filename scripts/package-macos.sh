#!/usr/bin/env bash
# Builds RedmineTime.app and RedmineTime-<version>.dmg in target/dist.
# By default the app is universal (Apple silicon and Intel); TARGETS="aarch64-apple-darwin" builds one architecture.
set -euo pipefail

cd "$(dirname "$0")/.."

version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
targets=(${TARGETS:-aarch64-apple-darwin x86_64-apple-darwin})
dist=target/dist
app="$dist/RedmineTime.app"

for target in "${targets[@]}"; do
    cargo build --release --locked --target "$target"
done

rm -rf "$dist"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
binaries=()
for target in "${targets[@]}"; do
    binaries+=("target/$target/release/redmine-time")
done
if [ ${#binaries[@]} -eq 1 ]; then
    cp "${binaries[0]}" "$app/Contents/MacOS/redmine-time"
else
    lipo -create -output "$app/Contents/MacOS/redmine-time" "${binaries[@]}"
fi
cp assets/app-icon.icns "$app/Contents/Resources/AppIcon.icns"
# CFBundleShortVersionString takes numbers only, so a pre-release keeps its suffix in CFBundleVersion alone.
sed -e "s/@VERSION@/$version/" -e "s/@SHORT_VERSION@/${version%%-*}/" packaging/macos/Info.plist \
    >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null
# Ad hoc: Apple silicon runs only signed code. Without a Developer ID, Gatekeeper still asks to confirm the first launch.
codesign --force --deep --sign - "$app"

staging="$dist/dmg"
mkdir -p "$staging"
cp -R "$app" "$staging/"
ln -s /Applications "$staging/Applications"
hdiutil create -quiet -volname RedmineTime -srcfolder "$staging" -format UDZO -ov "$dist/RedmineTime-$version.dmg"
rm -rf "$staging"

echo "$dist/RedmineTime-$version.dmg"
