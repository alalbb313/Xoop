# Native PP-OCRv6 dependency

Xoop statically links the C inference code from [lw.PPOCR.C v1.3.0](https://github.com/lxw112190/lw.PPOCR.C/tree/v1.3.0) on macOS, Linux and Windows. The Rust wrapper in `src/desktop/capture/tiny/ffi.rs` uses the public C ABI in `include/lw_infer.h`. The upstream MIT license and third-party notices accompany these sources.

The source subset follows [RuntimeTargets.cmake](https://github.com/lxw112190/lw.PPOCR.C/blob/v1.3.0/cmake/RuntimeTargets.cmake). The v1.3.0 source archive used for the import had SHA-256 `9a4a9ed9160da79bb1fa51d321f6eec0a95cb93c58aab25f081a9fdf2d5ec7f8`.

| Cargo target | C translation units | CPU dispatch |
| --- | ---: | --- |
| macOS and Linux arm64 | 80 | Common implementation and NEON |
| macOS Intel and Linux x86_64 | 98 | Common implementation plus the 18 x64 fast backend units |
| Windows x64 MSVC | 98 | Existing AVX2 and FMA path, guarded by Rust |

`build.rs` selects sources using the Cargo target architecture for each slice. The common list includes SIMD files with portable fallbacks. Unix builds use GNU C11 for the POSIX APIs, disable floating-point contraction, enable the upstream adaptive worker budget and link the system math and pthread libraries. Keep ISA flags local to the upstream functions so the runtime can select kernels for the current processor.

The four model files in `assets/windows/ppocr-tiny` are from the same [Tiny model release](https://github.com/lxw112190/lw.PPOCR.C/releases/download/v1.3.0/lw.PPOCR.C-1.3.0-ppocrv6-tiny-runtime.zip) with SHA-256 `e2dcc235e6f593ae1e4597730fc81e1ff0d227edcc30c32ff5a93a7b961b1c9c`. The unmodified manifest records per-file checksums. The Apache 2.0 model license accompanies the model files. The Windows executable retains the manifest, licenses and notices. Only offline tests use the repository copies of the weights and dictionary. The application fetches Tiny or Small on demand and validates the archive and each of the four files before use. The two packages have separate caches under `.loop-data/ocr-models`.

For upgrades, verify source and model checksums, compare the two CMake source lists against `X64_OCR_UNITS`, check C ABI sizes and initialization defaults, and run the local OCR tests on each architecture. Preserve the Windows CPU feature check before entering native code.

Xoop patches the declaration of `lw_nhwc_avx2_gelu_vector_exact_f32` in `src/kernels/nhwc_internal.h` to match the function target in `src/simd/avx2_erf.c`. This preserves the x86 vector calling convention in Clang without requiring AVX2 on the generic code path.
