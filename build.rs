use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "src/i18n/catalog.rs"]
mod catalog;

fn pack(path: PathBuf, data: &[u8]) {
    let file = fs::File::create(path).unwrap();
    let mut encoder = flate2::write::ZlibEncoder::new(file, flate2::Compression::best());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap();
}

// Keep the editable dictionaries in the source tree. Ship only the values,
// indexed by the same catalog used for English and Traditional Chinese.
fn pack_languages(out: &Path) {
    println!("cargo:rerun-if-changed=src/i18n");
    for entry in fs::read_dir("src/i18n").unwrap() {
        let path = entry.unwrap().path();
        if !path.extension().is_some_and(|ext| ext == "json") {
            continue;
        }
        let mut messages: BTreeMap<String, String> =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let ordered: Vec<_> = catalog::ROWS
            .iter()
            .map(|&(key, _, _)| {
                messages
                    .remove(key)
                    .unwrap_or_else(|| panic!("{} missing {key}", path.display()))
            })
            .collect();
        assert!(messages.is_empty(), "{} has unknown keys", path.display());
        pack(
            out.join(path.file_name().unwrap()).with_extension("json.z"),
            &serde_json::to_vec(&ordered).unwrap(),
        );
    }
}

fn build_taskbar(out: &Path, msvc: bool) {
    for input in ["Cargo.toml", "Cargo.lock", "src"] {
        println!("cargo:rerun-if-changed=crates/xoop-taskbar/{input}");
    }

    // The parent Cargo holds its target directory lock while this script runs.
    // Keep the DLL build separate and always build for the app's target.
    let target = env::var("TARGET").expect("Cargo build target");
    let dir = out.join("taskbar-build");
    let mut cargo = Command::new(env::var_os("CARGO").expect("Cargo executable"));
    cargo
        .args(["build", "--target", &target, "--release", "--locked"])
        .args(["--manifest-path", "crates/xoop-taskbar/Cargo.toml"])
        .arg("--target-dir")
        .arg(&dir);

    // cargo-xwin supplies a resolved linker and SDK paths. Preserve the
    // encoded argument boundaries, including paths that contain spaces.
    if let Some(linker) = env::var_os("RUSTC_LINKER") {
        let triple = target.to_ascii_uppercase().replace('-', "_");
        cargo.env(format!("CARGO_TARGET_{triple}_LINKER"), linker);
    }
    if msvc {
        let mut flags = env::var_os("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
        if !flags.is_empty() {
            flags.push("\x1f");
        }
        flags.push("-Ctarget-feature=+crt-static\x1f-Clink-arg=/DEBUG:NONE");
        cargo.env("CARGO_ENCODED_RUSTFLAGS", flags);
    }

    let status = cargo.status().expect("start the Xoop taskbar DLL build");
    assert!(status.success(), "Xoop taskbar DLL build failed: {status}");
    let component = fs::read(dir.join(target).join("release/xoop_taskbar.dll"))
        .expect("read the Xoop taskbar DLL");
    pack(out.join("xoop_taskbar.dll.z"), &component);
}

// The common v1.3.0 source set includes the CPU dispatch and portable
// fallbacks, including some files whose names mention AVX2. Only these
// 18 extra units in cmake/RuntimeTargets.cmake are the x64 fast backend.
const X64_OCR_UNITS: &[&str] = &[
    "nhwc_depthwise.c",
    "nhwc_pack.c",
    "ctc_projection_internal.c",
    "layout_convert_x64.c",
    "layout_planner.c",
    "rec_backend_kernels.c",
    "x64_det_backend_compile.c",
    "x64_det_backend_execute.c",
    "x64_rec_backend_arena.c",
    "x64_rec_backend_compile.c",
    "x64_rec_backend_execute.c",
    "x64_rec_fast_executor.c",
    "x64_rec_fast_plan.c",
    "avx2_nhwc_convtranspose.c",
    "avx2_nhwc_dense.c",
    "avx2_nhwc_depthwise.c",
    "avx2_nhwc_pointwise.c",
    "avx2_nhwc_support.c",
];

fn build_ocr(os: &str, arch: &str) {
    let root = Path::new("vendor/lw-ppocr");
    let x64 = arch == "x86_64";
    println!("cargo:rerun-if-changed={}", root.display());
    let mut native = cc::Build::new();
    native
        .include(root.join("include"))
        .warnings(false)
        .opt_level(2);
    for dir in ["kernels", "ppocr", "runtime", "simd"] {
        let path = root.join("src").join(dir);
        native.include(&path);
        let mut files: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|f| f.extension().is_some_and(|ext| ext == "c"))
            .filter(|f| {
                x64 || !f
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| X64_OCR_UNITS.contains(&name))
            })
            .collect();
        files.sort();
        native.files(files);
    }
    if x64 {
        native.define("LW_EXPERIMENTAL_AVX2_FAST_PATH", "1");
        native.define("LW_AVX2_FMA_CONV3X3_DISPATCH", "1");
    }
    for option in [
        "LW_EXPERIMENTAL_DET_FIXED_POINT_RESIZE",
        "LW_EXPERIMENTAL_CLS_FIXED_POINT_RESIZE",
        "LW_EXPERIMENTAL_PERSISTENT_LINE_POOL",
        "LW_EXPERIMENTAL_PARALLEL_CROP_PHASE",
    ] {
        native.define(option, "1");
    }
    if os == "windows" {
        native.flag("/utf-8").flag("/std:c11");
        // Upstream uses per-function target attributes with Clang. A global
        // /arch:AVX2 would add FMA even to intrinsics marked no-fma.
        if native.get_compiler().is_like_clang_cl() {
            native.flag("/clang:-ffp-contract=off");
        } else if x64 {
            native.flag("/arch:AVX2").flag("/fp:strict");
        } else {
            native.flag("/fp:strict");
        }
    } else {
        // Keep the generic code at the target baseline. The C runtime
        // selects ARM64 NEON or the x86 SIMD kernels on the actual device.
        native
            .std("gnu11")
            .flag("-ffp-contract=off")
            .flag("-pthread")
            .define("LW_EXPERIMENTAL_ADAPTIVE_REC_BUDGET", "1");
    }
    native.compile("lw_ppocr");
    println!("cargo:rustc-cfg=xoop_ppocr");
    if os != "windows" {
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=pthread");
    }
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(xoop_ppocr)");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    pack_languages(&out);
    let packs = "src/desktop/studio/translate/packs.json";
    println!("cargo:rerun-if-changed={packs}");
    pack(out.join("packs.json.z"), &fs::read(packs).unwrap());
    // Cargo runs this build script on the host even when building the
    // other macOS slice or a Linux binary from a Mac.
    let os = env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("Cargo target architecture");
    if os != "windows" {
        if matches!(
            (os.as_str(), arch.as_str()),
            ("macos" | "linux", "aarch64" | "x86_64") | ("linux", "x86")
        ) {
            build_ocr(&os, &arch);
        }
        return;
    }

    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    // Keep symbol files for debug builds only. The portable release
    // has no use for a PDB or references to the CRT's private symbols.
    if msvc
        && env::var("PROFILE").as_deref() == Ok("release")
        && env::var("DEBUG").as_deref() == Ok("false")
    {
        println!("cargo:rustc-link-arg=/DEBUG:NONE");
    }

    // The Windows 11 XAML extension is a native 64-bit shell component.
    // Its protocol uses the upper 32 bits of a window property for RGBA.
    if env::var("CARGO_CFG_TARGET_POINTER_WIDTH").as_deref() == Ok("64") {
        build_taskbar(&out, msvc);
    }
    if msvc && matches!(arch.as_str(), "x86_64" | "x86" | "aarch64") {
        build_ocr(&os, &arch);
    }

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
    // Load DPI and layered-window compatibility before the first HWND exists.
    // Both MSVC and llvm-rc consume the same manifest from the resource directory.
    println!("cargo:rerun-if-changed=assets/windows/Xoop.manifest");
    fs::copy("assets/windows/Xoop.manifest", out.join("Xoop.manifest")).unwrap();

    // Carry the original icon font's attribution in the portable executable.
    for name in ["NOTICE", "LICENSE"] {
        let path = format!("assets/windows/capture/{name}");
        println!("cargo:rerun-if-changed={path}");
        fs::copy(path, out.join(name)).unwrap();
    }

    for (from, name) in [
        ("assets/windows/rack/art/LICENSE", "RACK_LICENSE"),
        ("assets/windows/rack/art/NOTICE.txt", "RACK_NOTICE"),
        ("assets/windows/rack/PicRope-LICENSE.txt", "PICROPE_LICENSE"),
        ("vendor/lw-ppocr/LICENSE", "LW_LICENSE"),
        ("vendor/lw-ppocr/THIRD-PARTY-NOTICES.md", "LW_NOTICES"),
        ("assets/windows/ppocr-tiny/LICENSE", "PPOCR_LICENSE"),
        ("assets/windows/ppocr-tiny/manifest.json", "PPOCR_MANIFEST"),
    ] {
        println!("cargo:rerun-if-changed={from}");
        fs::copy(from, out.join(name)).unwrap();
    }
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
1 24 "Xoop.manifest"
CAPTURE_NOTICE RCDATA "NOTICE"
CAPTURE_LICENSE RCDATA "LICENSE"
RACK_LICENSE RCDATA "RACK_LICENSE"
RACK_NOTICE RCDATA "RACK_NOTICE"
PICROPE_LICENSE RCDATA "PICROPE_LICENSE"
LW_LICENSE RCDATA "LW_LICENSE"
LW_NOTICES RCDATA "LW_NOTICES"
PPOCR_LICENSE RCDATA "PPOCR_LICENSE"
PPOCR_MANIFEST RCDATA "PPOCR_MANIFEST"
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
