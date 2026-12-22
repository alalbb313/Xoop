use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    // Explorer and the default window class icon are resolved before WM_SETICON.
    // Keep every PNG in group #1 so Windows can select the closest DPI.
    const SIZES: [u32; 13] = [16, 20, 24, 32, 40, 48, 60, 64, 72, 80, 96, 128, 256];
    let mut ico = vec![0, 0, 1, 0]; // ICONDIR
    ico.extend((SIZES.len() as u16).to_le_bytes());
    let mut payload = Vec::new();
    let header = 6 + 16 * SIZES.len();
    for size in SIZES {
        let path = if size == 256 {
            "assets/icons/Classic.png".to_owned()
        } else {
            format!("assets/icons/{size}/Classic.png")
        };
        println!("cargo:rerun-if-changed={path}");
        let png = fs::read(&path).unwrap();
        assert_eq!(&png[16..24], &size.to_be_bytes().repeat(2), "{path}");
        // ICONDIRENTRY encodes 256 as zero for both dimensions.
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(((header + payload.len()) as u32).to_le_bytes());
        payload.extend(png);
    }
    ico.extend(payload);
    fs::write(out.join("xoop.ico"), ico).unwrap();

    // Keep the application icon in resource 1 for Explorer and the taskbar.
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
