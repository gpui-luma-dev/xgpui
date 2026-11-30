# Font fixture

`InterVariable.ttf` and `Inter-LICENSE` are copied unchanged from the fonts
directory of cosmic-text 0.19.0. Inter is copyright The Inter Project Authors
and distributed under the SIL Open Font License 1.1; see `Inter-LICENSE`.

The fixture verifies real variable-font advances/bounds and fallback against
the repository's IBM Plex Sans fixture. Tests do not discover host fonts.

`NotoSansArabic.ttf`, `NotoSansHebrew.ttf` and the accompanying
`NotoSans-LICENSE` are copied unchanged from cosmic-text 0.19.0's fonts directory.
They are SIL Open Font License 1.1 fixtures for deterministic mixed-script
paragraph tests, without host font discovery.

`RobotoFlex.ttf` is copied unchanged from Google Fonts `ofl/robotoflex` at
revision `8b0a1d0f5983c89bc2b93f1b5fb55f9e252744b5`; accompanying license: `RobotoFlex-OFL.txt` (SIL OFL 1.1).
SHA-256: `9b523f7d82593df0107173849ebb8c817471a1df4b4fb2c3cbf40cfd810c8281`.
It supplies real negative `slnt`, `wdth`, `wght`, and `opsz` fixtures.

`test_glyphs-glyf_colr_1.ttf` is the unmodified COLRv1 Static Test Glyphs font
from [googlefonts/color-fonts](https://github.com/googlefonts/color-fonts/blob/e830e042b0e93fd5b0197a7fe9f0398f6d87f467/fonts/test_glyphs-glyf_colr_1.ttf).
The accompanying Apache 2.0 license is in `color-fonts-LICENSE`.
SHA-256: `8aa611b1ca97044ac6f13dc982fde29256612f0a5acc6ef47ca541a7a5b99b28`.
The raster tests use U+F0503 (`radial_contained_gradient_extend_mode_pad`)
and U+F0201 (`sweep_60_300_pad_narrow`). Their expected colors and positions
come from the [upstream glyph definitions](https://github.com/googlefonts/color-fonts/blob/e830e042b0e93fd5b0197a7fe9f0398f6d87f467/config/test_glyphs-glyf_colr_1.py).

`cozette.otb` is the unmodified OpenType bitmap font from
[Cozette v.1.30.0](https://github.com/slavfox/Cozette/releases/tag/v.1.30.0).
It is distributed under the MIT license in `Cozette-LICENSE`.
SHA-256: `cbcb83dc626b55eae5d79808a2db2fc87bdc0886b63d0226a5789968f8392d49`.
The bitmap tests compare the 13-ppem embedded strike with the independent
`A` and `g` glyph descriptions in the release's `cozette.bdf`.
