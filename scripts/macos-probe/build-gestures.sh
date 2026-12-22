# Sourced by run.sh in a fresh .local/macos-probe/run-* directory.
# Keep the fixture entirely separate from the shipping crate, even at link time.
[[ $PWD == "$root"/.local/macos-probe/run-* && ! -e fixture ]] || exit 1
mkdir -p fixture/src/platform/macos
cp "$root/Cargo.lock" fixture/
sed -e 's/xoop-cpui/xoop-contact-probe/g' -e 's/"xoop"/"contact-probe"/g' \
    -e '/^cpui =/d' -e '/^cpui-render =/d' -e '/^embed-resource =/d' \
    -e '/^\[patch.crates-io\]/,$d' \
    "$root/Cargo.toml" > fixture/Cargo.toml
echo 'objc2-quartz-core = { version = "0.3.2", default-features = false, features = ["objc2-core-foundation"] }' >> fixture/Cargo.toml
{
    echo '#![allow(dead_code, unused_imports)]'
    for name in automation config custom engine gesture i18n layout material platform snap spaces touch wallpaper workspace; do
        if [[ $name != platform ]]; then cp "$root/src/$name.rs" fixture/src/; fi
        echo "mod $name;"
    done
    echo 'fn main() -> anyhow::Result<()> { platform::exercise() }'
} > fixture/src/main.rs
cp -R "$root/src/i18n" fixture/src/
cp "$root/src/platform/"{mod,status}.rs fixture/src/platform/
mkdir -p fixture/assets
cp "$root/assets/"status*.png fixture/assets/
cp "$root/src/platform/macos/"{input,settings_window,windows}.rs fixture/src/platform/macos/
# Replace just the physical input providers. Still use AX for hit testing and sizing.
sed 's/under_pointer.then(cursor)/under_pointer.then(touch::test_position)/' \
    "$root/src/platform/macos.rs" > fixture/src/platform/macos.rs
grep -Fq 'under_pointer.then(touch::test_position)' fixture/src/platform/macos.rs
echo 'pub use touch::{exercise, verify_owned};' >> fixture/src/platform/macos.rs
sed -e 's/Sample::Raw(frame) if self.devices.is_some()/Sample::Raw(frame)/' -e '/^                _ => {}$/d' \
    "$root/src/platform/macos/touch.rs" > fixture/src/platform/macos/touch.rs
grep -Fq 'Sample::Raw(frame) => ' fixture/src/platform/macos/touch.rs
cat "$root/scripts/macos-probe/contacts.rs" >> fixture/src/platform/macos/touch.rs
# The engine must check the actual AX window again before every write.
cat >> fixture/src/platform/mod.rs <<'RUST'
pub fn place(target: &Target, frame: Rect) -> Result<()> {
    macos::verify_owned(target)?;
    macos::place(target, frame)
}
RUST
CARGO_TARGET_DIR="$root/.local/macos-probe/target" cargo build --manifest-path fixture/Cargo.toml \
    --offline --quiet --bin contact-probe
cp "$root/.local/macos-probe/target/debug/contact-probe" .
