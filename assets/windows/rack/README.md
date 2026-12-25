# Xoop rack artwork

The 17 PNGs in [art](art) come from [the rack project, version 0.1.16](https://api.github.com/repositories/1434826053/commits/a7fee54f0e554d5a15560f68058e2bc5420b291a) by Liuyiran and contributors. The source archive had SHA-256 `f093ff20769dc5ff44edb5c5fa26a7867137c125e2a30ea0b26466c2c531f976`. All 17 files match the original embedded PNGs byte for byte.

[Xoop’s Rust and CPUI implementation](../../../src/desktop/rack/art.rs) follows the theme order and layer placement in [`src/RackView.cpp`](https://api.github.com/repositories/1434826053/commits/a7fee54f0e554d5a15560f68058e2bc5420b291a). The first two themes share identical front and back envelope layers. Xoop embeds 15 unique images directly and decodes each on demand. The `shared_art_preserves_each_theme_and_layer` test checks all four theme previews, baskets, envelope layers and the letter against the original files.

The executable includes the [Apache 2.0 license](art/LICENSE), the [artwork notice](art/NOTICE.txt) and the [PicRope license](PicRope-LICENSE.txt).
