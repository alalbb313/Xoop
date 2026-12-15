#!/bin/bash
# Build by default. Synthetic desktop input requires an explicit opt-in.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ "$(uname -s)" == Darwin ]] || { echo "需要 macOS" >&2; exit 1; }
case "${1:---build-only}" in
    --build-only|--run-owned-windows|--run-release-windows|--run-settings-window|--run-fn-windows|--run-release-fn-windows|--build-gestures|--run-owned-gestures) action="${1:---build-only}";;
    *) echo "用法 $0 [--build-only|--run-owned-windows|--run-release-windows|--run-settings-window|--run-fn-windows|--run-release-fn-windows|--build-gestures|--run-owned-gestures]" >&2; exit 2;;
esac
[[ $# -le 1 ]] || { echo "不接受外部应用路径、窗口编号或 PID" >&2; exit 2; }
source .local-env
root="$(pwd -P)"
mkdir -p .local/macos-probe
work="$(mktemp -d "$root/.local/macos-probe/run-XXXXXXXXXX")"
echo "测试目录 $work"
cd "$work"
verify_release() {
    # Verify the installed app, then run strict validation on every signed
    # file in a fresh bundle without the user-selected Finder resource fork.
    local release="$root/dist/Xoop.app"
    codesign --verify "$release"
    mkdir -p Verified.app
    ditto "$release/Contents" Verified.app/Contents
    codesign --verify --strict Verified.app
}
if [[ $action == --run-settings-window ]]; then
    # Keep both the application identity and its config/IPC path separate.
    swiftc -module-cache-path "$SWIFT_MODULECACHE_PATH" -o SettingsWindow "$root/scripts/macos-probe/SettingsWindow.swift"
    verify_release
    plist="$root/dist/Xoop.app/Contents/Info.plist"
    version=$(awk -F '"' '/^version = /{print $2;exit}' "$root/Cargo.toml")
    for key in CFBundleName CFBundleDisplayName CFBundleExecutable; do
        [[ $(plutil -extract "$key" raw "$plist") == Xoop ]] || { echo "$key 未设置为 Xoop" >&2; exit 1; }
    done
    [[ -n "$version" && $(plutil -extract CFBundleShortVersionString raw "$plist") == "$version" ]] || {
        echo "发行包版本与 Cargo.toml 不一致" >&2
        exit 1
    }
    mv Verified.app TestXoop.app
    plutil -replace CFBundleIdentifier -string app.loop.gpui.windowtest TestXoop.app/Contents/Info.plist
    plutil -remove CFBundleURLTypes TestXoop.app/Contents/Info.plist
    codesign --force --sign - --timestamp=none TestXoop.app
    mkdir -p .loop-data src
    touch Cargo.toml src/main.rs
    for dock in true false; do
        printf '{"enabled":false,"show_dock":%s}\n' "$dock" > .loop-data/settings.json
        ./SettingsWindow "$version"
    done
    exit 0
fi
swiftc -module-cache-path "$SWIFT_MODULECACHE_PATH" -o Target "$root/scripts/macos-probe/Target.swift"
swiftc -module-cache-path "$SWIFT_MODULECACHE_PATH" -o Send "$root/scripts/macos-probe/Send.swift"
for bundle in local.loop.probe local.loop.probe.excluded; do
    mkdir -p "$bundle.app/Contents/MacOS"
    cp Target "$bundle.app/Contents/MacOS/"
    cat > "$bundle.app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Target</string>
<key>CFBundleIdentifier</key><string>$bundle</string>
<key>CFBundleName</key><string>Xoop Probe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
    codesign -s - --force --timestamp=none "$bundle.app"
done
if [[ $action == *-gestures ]]; then
    source "$root/scripts/macos-probe/build-gestures.sh"
fi
if [[ $action == --build-* ]]; then
    echo "助手编译通过，未操作桌面"
    exit 0
fi

if pgrep -ix '(loop|xoop)' >/dev/null; then
    echo "检测到 Xoop 或原版 Loop 正在运行，请先自行退出该副本，防止同时拦截快捷键" >&2
    exit 1
fi
child=
xoop_pid=
stop_child() {
    if [[ -n $child ]]; then
        kill "$child" 2>/dev/null || true
        wait "$child" 2>/dev/null || true
        child=
    fi
}
cleanup() {
    stop_child
    if [[ -n $xoop_pid ]]; then
        kill "$xoop_pid" 2>/dev/null || true
        wait "$xoop_pid" 2>/dev/null || true
    fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

run_case() {
    local mode=$1 bundle=local.loop.probe token tag owner window code
    local expected=(124 48 124 53 123)
    case "$mode" in
        baseline) ;;
        active) expected=(124 48);;
        excluded) bundle=local.loop.probe.excluded;;
        drag|gestures|fn-key|fn-pointer) expected=();;
        *) return 2;;
    esac
    echo "$mode"
    mkdir "$mode"
    token="touch-${work##*/}-$mode"
    "$bundle.app/Contents/MacOS/Target" "$token" > "$mode/events.log" 2> "$mode/target.log" &
    child=$!
    for _ in {1..100}; do
        if grep -q '^ready ' "$mode/events.log"; then break; fi
        sleep .05
    done
    read -r tag owner window < "$mode/events.log"
    [[ $tag == ready && $owner == "$child" && $window =~ ^[1-9][0-9]*$ ]] || return 1
    if [[ -n $xoop_pid ]]; then kill -0 "$xoop_pid"; fi
    if [[ $mode == fn-* ]]; then
        [[ -n "$xoop_pid" && "$(pgrep -ix '(loop|xoop)')" == "$xoop_pid" ]] || {
            echo "Xoop 或 Loop 实例发生变化，停止模拟 Fn" >&2
            return 1
        }
        ./Send "$child" "$window" "$token" "$bundle" "$mode" "$xoop_pid" 2>&1 | tee "$mode/send.log"
    else
        ./Send "$child" "$window" "$token" "$bundle" "$mode" 2>&1 | tee "$mode/send.log"
    fi
    if [[ -n $xoop_pid ]]; then kill -0 "$xoop_pid"; fi
    if [[ $mode == gestures ]]; then
        ./contact-probe "$child" "$window" "$token" 2>&1 | tee "$mode/contacts.log"
    fi
    stop_child
    # macOS still ships bash 3.2, where nounset rejects empty arrays.
    : > "$mode/expected.log"
    if [[ "$mode" != drag && "$mode" != gestures && "$mode" != fn-* ]]; then
        for code in "${expected[@]}"; do
            printf 'down %s\nup %s\n' "$code" "$code" >> "$mode/expected.log"
        done
    fi
    tail -n +2 "$mode/events.log" | diff -u "$mode/expected.log" -
    echo "$mode PASS"
}

if [[ $action == --run-owned-gestures ]]; then
    run_case gestures
    exit 0
fi
binary="$root/target/debug/xoop"
if [[ $action == --run-release-windows || $action == --run-release-fn-windows ]]; then
    binary="$root/dist/Xoop.app/Contents/MacOS/Xoop"
    verify_release
fi
[[ -x "$binary" ]] || { echo "需要先构建 $binary" >&2; exit 1; }
mkdir -p runtime/src runtime/.loop-data
cp "$binary" runtime/xoop
cmp "$binary" runtime/xoop
# Config::path resolves the nearest Rust project. Never share user settings.
touch runtime/Cargo.toml runtime/src/main.rs
trigger=right-shift
if [[ $action == *-fn-windows ]]; then trigger=fn; fi
cat > runtime/.loop-data/settings.json <<JSON
{
  "trigger": "$trigger",
  "side_dependent": true,
  "double_click": false,
  "delay": 0,
  "pointer_screen": false,
  "under_pointer": false,
  "gap": 0,
  "enable_padding": false,
  "excluded_apps": ["local.loop.probe.excluded"],
  "enable_gestures": true,
  "window_snapping": true,
  "snap_threshold": 30
}
JSON
runtime/xoop doctor | tee doctor.log
grep -Fq "$work/runtime/.loop-data/settings.json" doctor.log || {
    echo "无法确认测试配置独立，已停止" >&2
    exit 1
}
if [[ $trigger != fn ]]; then run_case baseline; fi
(cd runtime && exec ./xoop) > runtime.log 2>&1 &
xoop_pid=$!
sleep 1
if [[ $trigger == fn ]]; then
    run_case fn-key
    run_case fn-pointer
    exit 0
fi
run_case active
run_case excluded
run_case drag
