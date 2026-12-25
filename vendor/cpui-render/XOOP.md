# CPUI renderer in Xoop

This copy is based on [cpui-render 0.4.2](https://github.com/DEEIX-AI/cpui/tree/a5c8c8ceba3e649a7944ff084bc38e975fcc5b63/crates/cpui-render). It retains the upstream [license](LICENSE) and [notices](NOTICE). Single-file Xoop builds print both with `xoop --licenses`.

Cargo pins this package through the root patch. Only the Windows build enables the `acrylic` feature. The changes are isolated to the manifest and these files.

- `src/present/dxgi.rs` and `src/present/dxgi/composition.rs` attach a premultiplied BGRA swap chain to the existing HWND. The native caption remains in charge of the window controls.
- `src/present/soft.rs` creates the Windows GDI surface only when presentation falls back to software. After two seconds hidden, a window releases its GDI or layered bitmap, or its DXGI CPU frame and upload texture. Showing it sooner cancels the release. The device, swap chain and Acrylic visual stay attached so the next full repaint can use the existing window.
- `src/renderer.rs` clears the client to transparent only when the presenter can composite it. Its `FontSystem::ink_bounds` measures shaped glyph outlines relative to the baseline before rasterization, using the same fallback fonts as the OCR overlay.
- `src/draw/canvas.rs` preserves subpixel coverage on solid destinations and uses grayscale when blending text over a translucent destination. Native-size images use a clipped row copy for opaque spans and retain blending for translucent pixels.
- `src/present/layered.rs` submits the damaged part of a retained layered surface to Windows. First frames, resized windows and unsuccessful partial presents use a full update.
- `src/region.rs` keeps narrow, intersecting damage strips disjoint so moving a capture edge or toolbar does not repaint the entire selection. The bounded region falls back to larger unions when all slots are occupied.

## Verification

Run the application tests from the project root with `cargo test --locked`. The upstream renderer tests additionally require the original `assets/fonts/Inter-Regular.ttf`, `Inter-SemiBold.ttf` and `GeistMono-Regular.ttf` from the linked revision. They are test fixtures only. To keep the application tree clean, copy this renderer into a scratch directory under `.local` as `vendor/cpui-render` and put those files under `assets/fonts` in the scratch directory. From that directory run the following command.

```sh
cargo test --manifest-path vendor/cpui-render/Cargo.toml --features acrylic --lib
```

On Windows 10 build 17763 or newer with DWM and hardware D3D11, also run the opt-in device test.

```sh
cargo test --manifest-path vendor/cpui-render/Cargo.toml --features acrylic --lib acrylic_keeps_the_native_frame_through_resize_and_detach -- --ignored
```

This checks creation, frame release and restoration, resize, presentation, caption styles and return to opaque presentation. Visually check the running app with a patterned background, both themes, and different display scales. Hide and restore the settings window and a pinned image both within and after two seconds. Check that the first visible frame is complete and the transparency is unchanged. The device test alone cannot verify the output of the desktop compositor.
