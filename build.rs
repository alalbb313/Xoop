use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=assets/icons/Classic.png");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    // Windows accepts PNG-compressed ICO entries. Keep the original artwork intact.
    let png = fs::read("assets/icons/Classic.png").unwrap();
    assert_eq!(
        &png[16..24],
        &[0, 0, 1, 0, 0, 0, 1, 0],
        "expected 256px icon"
    );
    let mut ico = vec![
        0, 0, 1, 0, 1, 0, // ICONDIR, one icon
        0, 0, 0, 0, 1, 0, 32, 0, // 256 x 256, one plane, 32 bits per pixel
    ];
    ico.extend((png.len() as u32).to_le_bytes());
    ico.extend(22u32.to_le_bytes()); // size of ICONDIR + ICONDIRENTRY
    ico.extend(png);
    fs::write(out.join("xoop.ico"), ico).unwrap();

    // GPUI loads the application class icon from resource 1 at startup.
    let rc = out.join("xoop.rc");
    let version = env!("CARGO_PKG_VERSION");
    let numeric = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ",",
        env!("CARGO_PKG_VERSION_MINOR"),
        ",",
        env!("CARGO_PKG_VERSION_PATCH"),
        ",0"
    );
    fs::write(
        &rc,
        format!(
            r#"
1 ICON "xoop.ico"
1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS 0x40004L
FILETYPE 1
FILESUBTYPE 0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "Xoop\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "InternalName", "xoop\0"
            VALUE "OriginalFilename", "xoop.exe\0"
            VALUE "ProductName", "Xoop\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
        ),
    )
    .unwrap();
    embed_resource::compile_for(rc, ["xoop"], embed_resource::ParamsIncludeDirs([out]))
        .manifest_required()
        .expect("compile Xoop icon and version resources");
}
