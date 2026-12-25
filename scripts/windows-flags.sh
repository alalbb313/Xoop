# Source after setting CARGO_HOME. Use target flags so cargo-xwin can
# append its linker and SDK options without changing host build tools.
case "${CARGO_BUILD_TARGET:-x86_64-pc-windows-msvc}" in
    aarch64-pc-windows-msvc) _xoop_flags="${CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_RUSTFLAGS:--C target-feature=+crt-static}" ;;
    i686-pc-windows-msvc) _xoop_flags="${CARGO_TARGET_I686_PC_WINDOWS_MSVC_RUSTFLAGS:--C target-feature=+crt-static}" ;;
    *) _xoop_flags="${CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS:--C target-feature=+crt-static}" ;;
esac
_xoop_registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"
_xoop_sparse="$_xoop_registry/index.crates.io-1949cf8c6b5b557f"
if command -v cygpath >/dev/null 2>&1; then
    _xoop_registry=$(cygpath -aw "$_xoop_registry")
    _xoop_sparse=$(cygpath -aw "$_xoop_sparse")
fi

# Cargo splits target flags on whitespace. Leave such paths untouched.
# The last matching prefix wins, so keep package/version/file for crates.io
# and the registry identifier as well for alternative registries.
for _xoop_path in "$_xoop_registry" "$_xoop_sparse"; do
    case "$_xoop_path" in *[[:space:]]*) continue ;; esac
    case " $_xoop_flags " in
        *" --remap-path-prefix=$_xoop_path=deps "*) ;;
        *) _xoop_flags="$_xoop_flags --remap-path-prefix=$_xoop_path=deps" ;;
    esac
done
case "${CARGO_BUILD_TARGET:-x86_64-pc-windows-msvc}" in
    aarch64-pc-windows-msvc) export CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_RUSTFLAGS="$_xoop_flags" ;;
    i686-pc-windows-msvc) export CARGO_TARGET_I686_PC_WINDOWS_MSVC_RUSTFLAGS="$_xoop_flags" ;;
    *) export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="$_xoop_flags" ;;
esac
unset _xoop_flags _xoop_registry _xoop_sparse _xoop_path
