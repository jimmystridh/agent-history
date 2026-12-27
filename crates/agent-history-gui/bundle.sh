#!/usr/bin/env bash
# Builds "Agent History.app" (ad-hoc signed) into target/release/bundle.
# Usage: crates/agent-history-gui/bundle.sh [--target <triple>]
set -euo pipefail

crate_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
workspace_dir="$(cd "$crate_dir/../.." && pwd)"
target_args=()
release_dir="$workspace_dir/target/release"
if [[ "${1:-}" == "--target" ]]; then
  target_args=(--target "$2")
  release_dir="$workspace_dir/target/$2/release"
fi

cargo build --release -p agent-history-gui --manifest-path "$workspace_dir/Cargo.toml" ${target_args[@]+"${target_args[@]}"}

version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$crate_dir/Cargo.toml" | head -1)"
app="$release_dir/bundle/Agent History.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$release_dir/agent-history-desktop" "$app/Contents/MacOS/"
cp "$crate_dir/assets/AppIcon.icns" "$app/Contents/Resources/"
pricing_dir="$workspace_dir/crates/agent-history-lib/src"
cp "$pricing_dir/pricing.json" "$app/Contents/Resources/"
for pricing_file in "$pricing_dir"/pricing.*.json; do
  [[ -f "$pricing_file" ]] || continue
  cp "$pricing_file" "$app/Contents/Resources/"
done
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Agent History</string>
  <key>CFBundleDisplayName</key><string>Agent History</string>
  <key>CFBundleIdentifier</key><string>dev.agent-history.desktop</string>
  <key>CFBundleExecutable</key><string>agent-history-desktop</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$app"
echo "$app"
