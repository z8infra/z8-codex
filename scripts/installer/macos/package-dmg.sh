#!/usr/bin/env bash
set -euo pipefail

ARCH="${2:-$(uname -m)}"
if [ "$ARCH" = "x86_64" ]; then
  ARCH="x64"
fi
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
VERSION="${1:-$(awk -F'"' '/^version = / {print $2; exit}' "$ROOT/Cargo.toml")}"
DIST="$ROOT/dist/macos"
STAGE="$DIST/stage"
BINARY_DIR="${BINARY_DIR:-$ROOT/target/release}"
DMG="$DIST/Z8Codex-${VERSION}-macos-${ARCH}.dmg"
ICON_SOURCE="$ROOT/apps/codex-plus-manager/src-tauri/icons/icon.png"
ICON_NAME="z8-codex.icns"
ICON_ICNS="$DIST/$ICON_NAME"
BACKGROUND_SOURCE="$ROOT/assets/installer/macos/dmg-background.svg"
BACKGROUND_PATH="$STAGE/.background/background.png"

validate_bundle_version() {
  if ! [[ "$VERSION" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)([-+][0-9A-Za-z][0-9A-Za-z.+-]*)?$ ]]; then
    echo "error: invalid macOS package version: $VERSION" >&2
    return 1
  fi
  BUNDLE_SHORT_VERSION="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.${BASH_REMATCH[3]}"
  BUNDLE_BUILD_VERSION="${MACOS_BUILD_NUMBER:-$BUNDLE_SHORT_VERSION}"
  if ! [[ "$BUNDLE_BUILD_VERSION" =~ ^[0-9]+(\.[0-9]+){0,2}$ ]]; then
    echo "error: invalid macOS bundle build version" >&2
    return 1
  fi
}

verify_input_binaries() {
  local expected_arch
  local executable
  local binary_path
  local actual_arch

  case "$ARCH" in
    x64) expected_arch="x86_64" ;;
    arm64) expected_arch="arm64" ;;
    *)
      echo "error: unsupported macOS architecture: $ARCH" >&2
      return 1
      ;;
  esac

  for executable in codex-plus-plus codex-plus-plus-manager; do
    binary_path="$BINARY_DIR/$executable"
    if [ ! -x "$binary_path" ]; then
      echo "error: binary not found or not executable: $binary_path" >&2
      return 1
    fi
    actual_arch="$(lipo -archs "$binary_path")" || {
      echo "error: failed to inspect macOS architecture: $binary_path" >&2
      return 1
    }
    if [ "$actual_arch" != "$expected_arch" ]; then
      echo "error: expected $expected_arch binary for $ARCH, got $actual_arch: $binary_path" >&2
      return 1
    fi
  done
}

# Fail before replacing a previous build when either binary or its architecture
# is wrong. A universal binary also needs a separately named package.
validate_bundle_version
verify_input_binaries

rm -rf "$DIST"
mkdir -p "$STAGE"
cp "$ROOT/LICENSE" "$STAGE/LICENSE"
chflags hidden "$STAGE/LICENSE"
cp "$ROOT/assets/installer/macos/first-open.txt" "$STAGE/安装必读.txt"

prepare_background() {
  mkdir -p "$(dirname "$BACKGROUND_PATH")"

  if sips -s format png "$BACKGROUND_SOURCE" --out "$BACKGROUND_PATH" >/dev/null 2>&1; then
    return 0
  fi

  # Older macOS versions do not let sips decode SVG, so use Quick Look as a fallback.
  local preview_dir="$DIST/background-preview"
  local preview_path="$preview_dir/$(basename "$BACKGROUND_SOURCE").png"
  mkdir -p "$preview_dir"
  qlmanage -t -s 960 -o "$preview_dir" "$BACKGROUND_SOURCE" >/dev/null 2>&1
  if [ ! -f "$preview_path" ]; then
    echo "error: failed to render DMG background: $BACKGROUND_SOURCE" >&2
    return 1
  fi
  cp "$preview_path" "$BACKGROUND_PATH"
}

prepare_icon() {
  local iconset="$DIST/codex-plus-plus.iconset"
  rm -rf "$iconset"
  mkdir -p "$iconset"

  sips -z 16 16 "$ICON_SOURCE" --out "$iconset/icon_16x16.png" >/dev/null
  sips -z 32 32 "$ICON_SOURCE" --out "$iconset/icon_16x16@2x.png" >/dev/null
  sips -z 32 32 "$ICON_SOURCE" --out "$iconset/icon_32x32.png" >/dev/null
  sips -z 64 64 "$ICON_SOURCE" --out "$iconset/icon_32x32@2x.png" >/dev/null
  sips -z 128 128 "$ICON_SOURCE" --out "$iconset/icon_128x128.png" >/dev/null
  sips -z 256 256 "$ICON_SOURCE" --out "$iconset/icon_128x128@2x.png" >/dev/null
  sips -z 256 256 "$ICON_SOURCE" --out "$iconset/icon_256x256.png" >/dev/null
  sips -z 512 512 "$ICON_SOURCE" --out "$iconset/icon_256x256@2x.png" >/dev/null
  sips -z 512 512 "$ICON_SOURCE" --out "$iconset/icon_512x512.png" >/dev/null
  sips -z 1024 1024 "$ICON_SOURCE" --out "$iconset/icon_512x512@2x.png" >/dev/null

  iconutil -c icns "$iconset" -o "$ICON_ICNS"
}

create_app() {
  local app_name="$1"
  local executable_name="$2"
  local binary_path="$3"
  local bundle_id="$4"
  local lsui_element="${5:-false}"
  local app_dir="$STAGE/$app_name.app"
  local url_types=""

  if [ ! -x "$binary_path" ]; then
    echo "error: binary not found or not executable: $binary_path" >&2
    return 1
  fi

  rm -rf "$app_dir"
  mkdir -p "$app_dir/Contents/MacOS" "$app_dir/Contents/Resources"
  cp "$binary_path" "$app_dir/Contents/MacOS/$executable_name"
  cp "$ICON_ICNS" "$app_dir/Contents/Resources/$ICON_NAME"
  chmod +x "$app_dir/Contents/MacOS/$executable_name"
  printf 'APPL????' > "$app_dir/Contents/PkgInfo"
  if [ "$executable_name" = "CodexPlusPlusManager" ]; then
    url_types='  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key>
      <string>Z8 Codex Session Links</string>
      <key>CFBundleURLSchemes</key>
      <array>
        <string>codexplusplus</string>
      </array>
    </dict>
  </array>'
  fi
  cat > "$app_dir/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>$app_name</string>
  <key>CFBundleDisplayName</key>
  <string>$app_name</string>
  <key>CFBundleIdentifier</key>
  <string>$bundle_id</string>
  <key>CFBundleVersion</key>
  <string>$BUNDLE_BUILD_VERSION</string>
  <key>CFBundleShortVersionString</key>
  <string>$BUNDLE_SHORT_VERSION</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleSignature</key>
  <string>????</string>
  <key>CFBundleExecutable</key>
  <string>$executable_name</string>
  <key>CFBundleIconFile</key>
  <string>$ICON_NAME</string>
$url_types
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>LSUIElement</key>
  <$lsui_element/>
</dict>
</plist>
PLIST
}

sign_app() {
  local app_dir="$1"
  local executable
  executable="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app_dir/Contents/Info.plist")"
  codesign --force --sign - "$app_dir/Contents/MacOS/$executable"
  codesign --force --sign - "$app_dir"
}

verify_app() {
  local app_dir="$1"
  local plist="$app_dir/Contents/Info.plist"
  local plutil_bin
  plutil_bin="$(command -v plutil || true)"
  if [ -n "$plutil_bin" ]; then
    "$plutil_bin" -lint "$plist" >/dev/null
  else
    /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$plist" >/dev/null
  fi
  if [ ! -f "$app_dir/Contents/PkgInfo" ]; then
    echo "error: missing PkgInfo in $app_dir" >&2
    return 1
  fi
  codesign --verify --deep --strict "$app_dir" >/dev/null 2>&1 || {
    echo "error: codesign verification failed for $app_dir" >&2
    return 1
  }
}

prepare_icon
prepare_background
create_app "Z8 Codex" "CodexPlusPlus" "$BINARY_DIR/codex-plus-plus" "com.z8.codex" "true"
create_app "Z8 Codex 管理工具" "CodexPlusPlusManager" "$BINARY_DIR/codex-plus-plus-manager" "com.z8.codex.manager" "false"

sign_app "$STAGE/Z8 Codex.app"
sign_app "$STAGE/Z8 Codex 管理工具.app"

verify_app "$STAGE/Z8 Codex.app"
verify_app "$STAGE/Z8 Codex 管理工具.app"

ln -s /Applications "$STAGE/Applications"

DMG_WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/codex-plus-plus-dmg.XXXXXX")"
DMG_WORK_PATH="$DMG_WORK_DIR/$(basename "$DMG")"
DMG_CREATED=false
MOUNT_POINT=""
MOUNT_DEVICE=""

release_dmg_holders() {
  local target="$1"
  local pids=""

  if command -v lsof >/dev/null 2>&1; then
    pids="$(lsof -t -- "$target" 2>/dev/null || true)"
  fi
  if [ -z "$pids" ] && [ "${GITHUB_ACTIONS:-}" = "true" ] && command -v pgrep >/dev/null 2>&1; then
    pids="$(pgrep -x diskimages-helper || true)"
  fi
  if [ -n "$pids" ]; then
    # The helper can remain attached after hdiutil -force on macOS CI.
    # Killing only processes holding this image keeps the next conversion viable.
    # shellcheck disable=SC2086
    kill -KILL $pids >/dev/null 2>&1 || true
  fi
}

detach_dmg() {
  local target="$1"
  local attempt
  local device_info

  # target: /dev/disk4 or a mount point. A detached device can disappear
  # between hdiutil's response and the next retry, so only inspect hdiutil
  # device registrations when the target is a device path.
  target_is_gone() {
    [[ "$target" == /dev/* ]] || return 1
    device_info="$(hdiutil info 2>/dev/null)" || return 1
    ! printf '%s\n' "$device_info" | awk -v t="$target" '$1 == t { found = 1 } END { exit !found }'
  }

  [ -z "$target" ] && return 0
  # macOS Intel runners can keep the temporary device busy while Finder
  # finishes releasing the volume. Keep retrying long enough for that delayed
  # eject instead of failing an otherwise complete package.
  for attempt in 1 2 3 4 5 6 7 8 9 10 11 12; do
    if hdiutil detach "$target" >/dev/null 2>&1; then
      return 0
    fi

    # hdiutil can report a transient failure even though the device detached
    # while the command was returning. Treat an already-gone device as done.
    if target_is_gone; then
      return 0
    fi

    # A normal detach can fail while the volume is disappearing. Force detach
    # inside the retry loop handles that intermediate state immediately; a
    # force attempt only after all normal retries made macOS CI packaging fail
    # reliably when the device remained registered.
    if hdiutil detach "$target" -force >/dev/null 2>&1; then
      return 0
    fi
    if target_is_gone; then
      return 0
    fi

    release_dmg_holders "$target"
    sleep "$((attempt * 2))"
  done

  echo "error: failed to detach DMG device: $target" >&2
  return 1
}

cleanup_dmg_work_dir() {
  if [ -n "$MOUNT_DEVICE" ]; then
    detach_dmg "$MOUNT_DEVICE" || true
  elif [ -n "$MOUNT_POINT" ]; then
    detach_dmg "$MOUNT_POINT" || true
  fi
  rm -f "$DMG_WORK_PATH"
  rmdir "$DMG_WORK_DIR" 2>/dev/null || true
}

trap cleanup_dmg_work_dir EXIT

DMG_CREATED=false
for attempt in 1 2 3 4 5; do
  if hdiutil create -volname "Z8 Codex" -srcfolder "$STAGE" -ov -format UDRW "$DMG_WORK_PATH"; then
    DMG_CREATED=true
    break
  fi

  rm -f "$DMG_WORK_PATH"
  if [ "$attempt" -lt 5 ]; then
    sleep "$((attempt * 2))"
  fi
done

if [ "$DMG_CREATED" != true ]; then
  echo "error: failed to create writable DMG after 5 attempts" >&2
  exit 1
fi

MOUNT_OUTPUT="$(hdiutil attach "$DMG_WORK_PATH" -readwrite -noverify -noautoopen -nobrowse)"
MOUNT_DEVICE="$(printf '%s\n' "$MOUNT_OUTPUT" | awk '/^\/dev\/disk/ {print $1; exit}')"
MOUNT_POINT="$(printf '%s\n' "$MOUNT_OUTPUT" | awk 'match($0, /\/Volumes\//) {print substr($0, RSTART)}' | tail -1)"
if [ -z "$MOUNT_POINT" ] || [ -z "$MOUNT_DEVICE" ]; then
  echo "error: failed to find mounted DMG device and volume" >&2
  exit 1
fi
VOLUME_NAME="$(basename "$MOUNT_POINT")"

if ! MOUNT_POINT="$MOUNT_POINT" VOLUME_NAME="$VOLUME_NAME" osascript <<'APPLESCRIPT'
with timeout of 30 seconds
  tell application "Finder"
    set dmgDisk to disk (system attribute "VOLUME_NAME")
    open dmgDisk
    delay 1
    set dmgWindow to container window of dmgDisk
    set current view of dmgWindow to icon view
    set toolbar visible of dmgWindow to false
    set statusbar visible of dmgWindow to false
    set bounds of dmgWindow to {60, 55, 1020, 695}

    set viewOptions to icon view options of dmgWindow
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 80
    set text size of viewOptions to 13
    set color of viewOptions to {65535, 65535, 65535}
    set backgroundFile to (POSIX file ((system attribute "MOUNT_POINT") & "/.background/background.png")) as alias
    set background picture of viewOptions to backgroundFile

    tell dmgDisk
      set position of item "Applications" to {636, 169}
      set position of item "Z8 Codex.app" to {125, 169}
      set position of item "Z8 Codex 管理工具.app" to {313, 169}
      set position of item "安装必读.txt" to {846, 169}
    end tell

    close dmgWindow
    delay 1
  end tell
end timeout
APPLESCRIPT
then
  echo "warning: unable to persist Finder DMG window layout; the background is still included" >&2
fi

# A disappeared mount directory does not prove the backing device was ejected.
if ! detach_dmg "$MOUNT_DEVICE"; then
  echo "error: failed to detach DMG device $MOUNT_DEVICE" >&2
  exit 1
fi
MOUNT_POINT=""
MOUNT_DEVICE=""

# 上一步 detach 可能触发延迟弹出：卷目录已消失但磁盘镜像仍在弹出中，
# convert 会暂时报 Resource temporarily unavailable——退避重试等它完成。
# macOS x64 runner 上镜像可能忙碌超过一分钟，所以重试窗口给得比较宽。
DMG_CREATED=false
for attempt in 1 2 3 4 5 6 7 8 9 10 11 12; do
  if hdiutil convert "$DMG_WORK_PATH" -format UDZO -ov -o "$DMG"; then
    DMG_CREATED=true
    break
  fi

  if [ "$attempt" -lt 12 ]; then
    sleep 5
  fi
done

if [ "$DMG_CREATED" != true ]; then
  echo "error: failed to create DMG after 12 attempts" >&2
  exit 1
fi

# Wait briefly for a nonempty output before reporting successful packaging.
for attempt in 1 2 3 4 5; do
  [ -s "$DMG" ] && break
  sleep "$attempt"
done
if [ ! -s "$DMG" ]; then
  echo "error: DMG output is missing or empty after conversion: $DMG" >&2
  find "$DIST" -maxdepth 2 -type f -print >&2 || true
  exit 1
fi

echo "$DMG"
