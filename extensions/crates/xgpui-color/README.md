# xgpui-color

Color science extension for **xgpui**, also usable independently. Convert RGB
spaces, map colors into gamut, sample gradients and reuse the same color math
in WGSL. The runtime uses only Rust's standard library: no GPUI, window system,
GPU or shader compiler is required.

## Dependency

```toml
[dependencies]
xgpui-color = "0.5.1"
```

Rust imports use `xgpui_color`.

## Convert a color

```rust
use xgpui_color::{EncodedRgb, RgbSpace};

let encoded = EncodedRgb::new(RgbSpace::Srgb, [0.2, 0.5, 0.8])?;
let p3 = encoded.decode()?.convert(RgbSpace::DisplayP3)?;
let perceptual = p3.to_oklab()?.to_oklch()?;
# Ok::<(), xgpui_color::ColorError>(())
```

| Type | Represents |
| --- | --- |
| `EncodedRgb`, `LinearRgb` | Encoded or linear RGB with explicit primaries. |
| `RgbSpace` | sRGB, Display P3, Rec.2020, Adobe RGB (1998) or ProPhoto RGB (ROMM RGB). |
| `XyzD65`, `Oklab`, `Oklch` | Intermediate and perceptual color spaces. |
| `LinearRgba` | Linear color with validated straight alpha. |

CPU calculations use `f64`, relative XYZ/D65 and finite extended RGB/XYZ
values. Conversion does not automatically clip or map gamut. Rec.2020 uses its
SDR transfer function. Adobe RGB (1998) uses the exact 563/256 decoding exponent
and 256/563 encoding exponent, including sign-preserving extended channels; it
does not use the sRGB transfer curve. ProPhoto RGB is the only named space with
a native D50 white; see below. PQ and HLG are outside this API.

`RgbSpace` and `GamutMapping` are `#[non_exhaustive]`: match them with a
wildcard arm, because further named spaces and policies may be added.

## Adobe RGB (1998)

```rust
use xgpui_color::{EncodedRgb, GamutMapping, RgbSpace};

let adobe = EncodedRgb::new(RgbSpace::AdobeRgb1998, [0., 1., 1.])?.decode()?;
let extended_p3 = adobe.convert(RgbSpace::DisplayP3)?;
assert!(extended_p3.components()[0] < 0.); // This cyan is outside P3.
let display_p3 = adobe.map_gamut(RgbSpace::DisplayP3, GamutMapping::ReduceChroma)?;
# Ok::<(), xgpui_color::ColorError>(())
```

Conversion and gradients retain extended values until explicit mapping. Adobe
RGB and P3 do not fully contain one another. Native image/shader producers still
use bounded linear P3; this math support does not widen those storage or output
contracts. See the media supplied-pixel API for explicit mapping into P3.

## ProPhoto RGB (ROMM RGB)

`RgbSpace::ProPhotoRgb` is ProPhoto RGB / ROMM RGB (ISO 22028-2), distinct from
Adobe RGB (1998). It follows [CSS Color 4](https://www.w3.org/TR/css-color-4/#predefined-prophoto-rgb):

- Primaries xy (0.734699, 0.265301), (0.159597, 0.840403), (0.036598, 0.000105);
  native white D50 xy (0.3457, 0.3585).
- The native D50 colorant matrix is CSS Color 4's `lin_ProPhoto_to_XYZ`. Like
  every `RgbSpace` matrix, `linear_to_xyz_matrix` returns relative XYZ/D65: the
  D50 colorants are Bradford-adapted to D65 exactly once (the same
  `BradfordAdaptation` used for custom D50 metadata). Conversions between named
  spaces therefore keep neutrals neutral.
- Transfer: decode is `v / 16` up to encoded 16/512 and `v^1.8` above; encode is
  `16 * x` below linear 1/512 and `x^(1/1.8)` above. The two branches meet
  exactly. Negative and above-one channels use the same curve with the sign
  preserved. ROMM's optional flare/black-point correction for profile makers is
  not applied.

ProPhoto is very large, but RGB-cube membership is not physical
realizability: its green and blue primaries are imaginary. Containment is also
not complete in the other direction: after D50/D65 adaptation, Display P3 and
Rec.2020 red (and their cyan complements) fall slightly outside the ProPhoto
cube (blue about -0.0013 and -0.0023 respectively). sRGB and Adobe RGB (1998)
are fully contained.

```rust
use xgpui_color::{EncodedRgb, GamutMapping, RgbSpace};

let prophoto = EncodedRgb::new(RgbSpace::ProPhotoRgb, [0.2, 0.9, 0.1])?.decode()?;
// Extended P3 values are retained until an explicit mapping.
let p3 = prophoto.map_gamut(RgbSpace::DisplayP3, GamutMapping::ReduceChroma)?;
# Ok::<(), xgpui_color::ColorError>(())
```

`ReduceChroma` keeps OkLab lightness and hue. Its search assumes the in-gamut
chroma range at fixed lightness and hue is connected to the neutral axis. Tests
exercise saturated ProPhoto colors into sRGB, P3 and Rec.2020; very dark,
imaginary blues can map all the way to the neutral.

## Gamut mapping and gradients

`LinearRgb::map_gamut` explicitly chooses a policy: `Clip`, `ReduceChroma`, or
`CssLocalMinde`, the CSS Color 4 algorithm browsers use for CSS colors.
`LinearGradient` samples two stops in one of the CSS interpolation spaces:
linear RGB, OkLab or OkLCh, encoded (gamma) RGB, HSL, or CIELAB. Cylindrical
spaces take an explicit hue path. `EncodedRgb` and `Hsl` work on the output
space's encoded RGB, so with sRGB output they are CSS `in srgb` and `in hsl`.
`Lab` takes a white: `Lab(WhitePoint::D50)` is CSS `in lab`, and D65 midpoints
of saturated colors differ from it by up to about deltaE 4. As in CSS, every
space interpolates premultiplied by alpha, except hue. Map the sampled color
before associating alpha for output. `ColorInterpolation` is `#[non_exhaustive]`.

```rust
use xgpui_color::{
    ColorInterpolation, GamutMapping, LinearGradient, LinearRgb, LinearRgba, RgbSpace,
};

let red = LinearRgba::new(LinearRgb::new(RgbSpace::DisplayP3, [1., 0., 0.])?, 1.)?;
let blue = LinearRgba::new(LinearRgb::new(RgbSpace::DisplayP3, [0., 0., 1.])?, 0.5)?;
let gradient = LinearGradient::new(
    [0., 0.], [320., 0.], [red, blue], RgbSpace::DisplayP3,
    ColorInterpolation::Oklab,
)?;
let midpoint = gradient.sample([160., 0.])?;
let output = midpoint
    .map_gamut(RgbSpace::DisplayP3, GamutMapping::ReduceChroma)?
    .premultiplied();
# Ok::<(), xgpui_color::ColorError>(())
```

Neither chroma policy is an ICC rendering intent. Invalid or nonfinite values
return `ColorError`.

`CssLocalMinde` follows CSS Color 4 §14.2.2: it also searches OkLCh chroma at
fixed lightness and hue, but returns the first clipped color within deltaEOK 0.02
(a just-noticeable difference) of the reduced one. Results keep more chroma than
`ReduceChroma`, at the cost of small hue and lightness shifts. Use it where
results should match browsers and CSS tooling, such as UI colors. It is CPU-only;
the WGSL `gamut_map` offers clipping and `ReduceChroma`.

**Cost.** `Clip`, and any value already in gamut, costs one bounds check.
`ReduceChroma` on an out-of-gamut value runs a binary search on chroma down to an
absolute width of 1e-7: about log2(C / 1e-7) steps, so 20–23 for OkLCh chroma
0.1–0.5, and never more than 64. Each step is one OkLCh → linear RGB conversion
(two 3×3 matrices and a cube). The WGSL `gamut_map` uses the same search, so in a
shader the cost scales with the share of out-of-gamut pixels; a frame of mostly
saturated wide-gamut content costs roughly twenty conversions per pixel.
`CssLocalMinde` stops at a chroma width of 1e-4, about 12 steps; each step adds
an RGB → OkLab conversion for the deltaEOK test.

## HSL and HSV

`EncodedRgb::to_hsl` and `to_hsv` give the cylindrical forms of encoded RGB in
any `RgbSpace`, and `Hsl::to_rgb` and `Hsv::to_rgb` invert them. HSL follows the
CSS Color 4 sample code. Neither clips: a color outside the RGB cube has
saturation above 1, or lightness outside 0..1, and converts back exactly.

```rust
use xgpui_color::{EncodedRgb, Hsl, RgbSpace};

let green = Hsl::new(RgbSpace::Srgb, 120., 1., 0.25)?.to_rgb()?;
assert_eq!(green.components(), [0., 0.5, 0.]);
// Display P3 red in sRGB coordinates: saturation above 100%.
let p3_red = EncodedRgb::new(RgbSpace::Srgb, [1.0931, -0.2267, -0.1501])?;
assert!(p3_red.to_hsl()?.components()[1] > 1.);
# Ok::<(), xgpui_color::ColorError>(())
```

Hue is powerless at saturation 0. Converting a gray from RGB gives hue 0, while
`Hsl::new` and `Hsv::new` keep the hue they are given, so an editor can carry its
hue across grays. HSL saturation is never negative: like CSS, a negative result
becomes positive with the hue turned half a turn. HSV is derived from HSL, so it
inverts wherever HSL does; its saturation is negative only for colors brighter
than white (HSL lightness above 1). At HSL lightness exactly 0 or 1, an
out-of-cube color keeps only its lightness, as in CSS.

## CIELAB and LCh

`Lab` and `Lch` are CIE 1976 L\*a\*b\* and its polar form, relative to a chosen
`WhitePoint`, with L from 0 (black) to 100 (the white). CSS `lab()` and `lch()`
use `WhitePoint::D50`; use `WhitePoint::D65` to match D65 Lab tools.
`XyzD65::to_lab` and `LinearRgb::to_lab` adapt from D65 to the white with
Bradford (no adaptation for D65), and `Lab::to_xyz` and `to_linear` invert it.

```rust
use xgpui_color::{LinearRgb, RgbSpace, WhitePoint};

let red = LinearRgb::new(RgbSpace::Srgb, [1., 0., 0.])?;
let [l, a, b] = red.to_lab(WhitePoint::D50)?.components();
assert!((l - 54.29).abs() < 0.01 && (a - 80.80).abs() < 0.01 && (b - 69.89).abs() < 0.01);
let lch = red.to_lab(WhitePoint::D50)?.to_lch()?;
# Ok::<(), xgpui_color::ColorError>(())
```

The formulas follow the CSS Color 4 sample code, with ε = 216/24389 and
κ = 24389/27 as exact rationals. Their linear segment near black also covers
negative XYZ, so out-of-gamut colors round-trip. As for `Oklch`, exact zero
chroma gives `Lch` hue zero. D65 uses the CSS chromaticity (0.3127, 0.3290);
tools that round the white to (0.95047, 1, 1.08883), as `palette` does, differ
by at most ΔE 0.015 over the sRGB cube.

## WGSL helpers

`WGSL_COLOR_MATH` contains resource-free WGSL helpers: gamut conversion and
mapping functions with the `gamut_` prefix, and the log encodings
(`acescct_*`, `log2_shaper_*`).
Prepend it once to your shader source; it declares no entry point or bindings.
The GPU contract uses finite `f32` inputs and validated space/policy IDs.
Space IDs are stable: 0 = sRGB, 1 = Display P3, 2 = Rec.2020, 3 = Adobe RGB (1998),
4 = ProPhoto RGB (ROMM RGB). ID 4 uses the same D65-adapted matrices and
piecewise transfer as the CPU API.
Mapping IDs are 0 = clip and 1 = fixed-lightness/hue chroma reduction.

OkLCh interpolation treats a stop as hueless when its chroma is at most 1e-7
on the CPU (f64) and 1e-5 in WGSL. f32 matrices leave neutral grays with chroma
up to about 2.4e-7, so the GPU threshold is wider to stop neutrals contributing
a spurious hue; both thresholds are far below a visible chroma difference.

These functions do not change a renderer's output color space. Use the explicit
linear-P3 contract when integrating wide output with `xgpui-shader` or
`xgpui-gamut`.

## ACES log encodings

The `log` module has ACEScct and the ACES log2 shaper, following the ACES
reference CTL and the OpenColorIO ACES configs. Use them to grade in ACEScct or
to fit a scene-linear HDR range into the 0–1 input of a 1D or 3D LUT.

```rust
use xgpui_color::log::{Log2Shaper, acescct_decode, acescct_encode};

let code = acescct_encode(0.18); // ≈ 0.4135884
assert!((acescct_decode(code) - 0.18).abs() < 1e-15);
// Negative scene-linear values go through the linear toe and come back.
assert!((acescct_decode(acescct_encode(-0.01)) + 0.01).abs() < 1e-15);

// 0 at 6.5 stops below 0.18, 1 at 6.5 stops above it.
let shaper = Log2Shaper::ACES_48_NITS;
assert_eq!(shaper.encode(0.18), 0.5);
let custom = Log2Shaper::new(0.18, -12., 10.)?;
assert!(custom.encode(100.) < 1.);
# Ok::<(), xgpui_color::ColorError>(())
```

- **ACEScct** (S-2016-001) is `(log2(x) + 9.72) / 17.52` above linear 2⁻⁷ and a
  straight toe below it. The toe continues through zero, so negative values
  survive and decode exactly. Neither direction clamps.
- **Log2 shaper** is `(log2(x / middle_grey) − min) / (max − min)`, the ACES
  `lin_to_log2`. As in the reference, encoding clamps zero, negatives and values
  below `min` stops to 0 but does not clamp above 1. Decoding returns 0 below 0,
  so it inverts encoding for linear values from `middle_grey · 2^min` upwards.

ACEScct's two segments are evaluated relative to the break, so they meet exactly
and stay monotonic in f64 and in f32. The published decimals, used as written,
are a few f32 ulp apart at the break. Results agree with the published formulas
to about 1e-15.

`WGSL_COLOR_MATH` has the same functions for `vec3<f32>` (and `_channel` for one
`f32`): `acescct_encode`, `acescct_decode`, and `log2_shaper_encode` /
`log2_shaper_decode`, which take the middle grey and the min and max exposures
as arguments. `tests/log_shapers.rs` runs them through wgpu on the default
adapter (pick a backend with `WGPU_BACKEND`) and compares them with the f64 CPU
results to 2e-6 relative. It also checks that the f32 ACEScct is continuous and
monotonic at the break. Without an adapter, the test reports that it skipped.
The curve lab's `aces-log` view plots both encodings.

## Documentation and validation

The [color guide](https://xgpui.dev/color-math.html)
covers types, dependency boundaries and the color/gamut lab. Refer to the
[source](https://github.com/gpui-luma-dev/xgpui/blob/main/extensions/crates/xgpui-color/src/lib.rs)
for the public API and numerical contracts.

Conversions follow [CSS Color 4 reference conversions](https://www.w3.org/TR/css-color-4/#color-conversion-code)
and [Björn Ottosson's OkLab definition](https://bottosson.github.io/posts/oklab/).
Tests cover CPU round trips, Naga WGSL validation/translation and native Metal
comparisons. Shader translation alone does not verify native D3D11 execution.
Metal and Naga are development dependencies only.

### Adobe RGB numerical regression criteria

Committed oracles use 120-digit Python Decimal arithmetic on exact binary inputs.
Primary matrices are independently solved from xy chromaticities and D65 using
pivoted Gaussian elimination. Transfer oracles use exact rational exponents;
they are independent of the Rust and WGSL implementation constants.

- CPU tests cover all 65,536 unsigned 16-bit transfer codes, signed zero,
  subnormals, underflow, overflow rejection, adjacent floats at gamut boundaries,
  and 21,296 scaled primary-conversion vectors.
- Scalar error budgets account for binary64 rounding of the reciprocal exponent,
  `powf` evaluation and underflow. Matrix budgets scale with the matrix norm and
  input magnitude, including cancellation.
- Native Metal checks 1,060 independent transfer cases per compiler mode.
  Acceptance is relative: eight binary32 epsilons (0.96 ppm) with fast math off,
  64 epsilons (7.63 ppm) with fast math on, plus an eight-subnormal rounding floor.
  Transfer endpoints must be exact. All nonzero GPU reference results are normal
  binary32 values; GPU subnormal behavior is outside these vectors.
- Media tests check exact binary16 patterns near black and at midtones, including
  intentional storage underflow and fractional alpha. Adobe primary/mip checks
  permit at most one binary16 representable step.

Reproduce both CPU/GPU and media FP16 oracle fixtures from the repository root:

```sh
python3 scripts/generate_adobe_rgb_references.py --check
```

### ProPhoto RGB numerical regression criteria

`scripts/generate_prophoto_references.py` produces independent 120-digit
Decimal oracles: native colorants solved from the six-decimal xy primaries and
D50 white (and checked against CSS Color 4's published matrix to 1e-16),
adapted with an independent Bradford implementation, plus exact piecewise
transfer values with the rational exponent 9/5. Tests cover both breakpoints
and their adjacent floats, all 65,536 unsigned 16-bit codes, overflow
rejection, matrices to every named space, scaled conversion grids and the
single D50/D65 adaptation. The binary64 exponents 1.8 and 1/1.8 are not exact,
so the transfer budget includes `|ln(x)| * EPSILON` in addition to 16 epsilons.
Native Metal checks the WGSL ID 4 transfer against 1,076 exact-f32 oracle cases
(both knees and their f32 neighbours) with the same 8/64-epsilon acceptance as
Adobe RGB, plus CPU/GPU parity for conversion, mapping, OkLab and gradients.

```sh
python3 scripts/generate_prophoto_references.py --check
```

The generator requires Python 3.11+ and rustfmt. Runtime evidence is tracked per
backend; numerical test thresholds are acceptance criteria for the covered
domains rather than a cross-device bit-identity promise.

## Project

[Repository](https://github.com/gpui-luma-dev/xgpui) · [Release preparation](https://xgpui.dev/releasing.html) ·
[Website](https://xgpui.dev/). Licensed under Apache-2.0.

This extension uses its own `0.2.0` version, separate from xgpui framework
`1.0.0` and the upstream GPUI baseline.

## Custom RGB metadata

`RgbDefinition::new_d65(matrix, curves)` validates a row-major linear RGB →
relative XYZ/D65 matrix and three independent `RgbCurve` values (`Linear`,
`Srgb`, or positive `Gamma`). `decode_to_xyz_d65` retains finite extended RGB
and rejects conversion overflow. Matrices must be nonsingular, reasonably
conditioned and normalized to D65 white (Y=1); white admission permits at most
3/65536 absolute error per XYZ channel for quantized colorants. This metadata
admission bound is not the numerical accuracy promised by conversions.

`new_d65` accepts already-adapted colorants. Alternatively,
`RgbDefinition::new_with_white_point(matrix, curves, white)` explicitly
Bradford-adapts colorants in any `WhitePoint` to D65 once. The matrix must sum to
the declared white within the colorant quantization bound. That bound is
propagated through the adaptation matrix; colorants are never silently
renormalized. `RgbDefinition::from_primaries(xy_primaries, white, curves)` derives
that matrix from xy primaries first (SMPTE RP 177).

`WhitePoint` is a validated white normalized to Y=1. `WhitePoint::D50` and
`WhitePoint::D65` use the [CSS Color 4](https://www.w3.org/TR/css-color-4/#color-conversion-code)
chromaticities, D50 xy=(0.3457,0.3585) and D65 xy=(0.3127,0.3290);
`WhitePoint::ACES` is xy=(0.32168,0.33767). `WhitePoint::from_xy(x, y)` and
`WhitePoint::from_xyz(xyz)` (any positive Y, for example an ICC PCS illuminant)
accept any other white with positive XYZ and positive Bradford cone responses,
and reject the rest.

`BradfordAdaptation::new(source, destination)` adapts relative XYZ or colorant
matrices directly between any two whites. Same-white adaptation preserves finite
input exactly, including signed zero. Other routes retain finite extended
coordinates and reject overflow. D50/D65 follow the CSS Color 4 Bradford
convention.

This is not ICC rendering-intent handling. A profile adapter must resolve profile
PCS normalization, encoded illuminant values and existing adaptation tags before
using this API; a profile's media-white label alone is insufficient. Sampled and
parametric curves and optional ICC parsing are described below.
Alpha and file decoding stay outside this color API.

## ACES and matrix export

`RgbDefinition::aces2065_1()` (linear AP0) and `RgbDefinition::acescg()` (linear
AP1) use the ACES primaries (`ACES_AP0`, `ACES_AP1`) and the ACES white. Like
every `RgbDefinition`, they are stored relative to D65, adapted with one Bradford
step. This matches the ACES 1.x CTL (`D60_2_D65_CAT`); ACES 2.0 adapts with CAT02,
so its D65 values differ slightly. Between AP0 and AP1 the adaptation cancels and
`linear_to_linear_matrix` reproduces the CTL's `AP0_2_AP1_MAT`.

These spaces have no WGSL space ID. Upload a matrix instead: compose it on the CPU
with `linear_to_linear_matrix` (or `linear_to_xyz_d65_matrix` /
`xyz_d65_to_linear_matrix`), then pack it with `wgsl::mat3x3_from_row_major`, which
transposes the crate's row-major matrix into the three 16-byte columns of a WGSL
`mat3x3<f32>` (48 bytes). `RgbDefinition::linear_space(RgbSpace::DisplayP3)` gives a
named space's matrix with linear curves for such compositions.

```rust
use xgpui_color::{RgbDefinition, RgbSpace, wgsl};

let to_display = RgbDefinition::acescg()
    .linear_to_linear_matrix(&RgbDefinition::linear_space(RgbSpace::DisplayP3));
let uniform: [[f32; 4]; 3] = wgsl::mat3x3_from_row_major(to_display)?;
// WGSL: struct Params { working_to_display: mat3x3<f32> }; ... params.working_to_display * rgb
# Ok::<(), xgpui_color::ColorError>(())
```

## Color temperature and Duv

The `cct` module converts between CIE 1931 xy and correlated color temperature
(CCT) plus Duv, the signed distance from the Planckian locus in CIE 1960 uv.
Positive Duv is greener and negative Duv is pinker. A photo editor's Tint slider
is usually a scaled −Duv.

```rust
use xgpui_color::{BradfordAdaptation, WhitePoint};
use xgpui_color::cct::{Cct, daylight_xy};

// White balance: adapt from a 3200 K, slightly magenta light to D65.
let light = Cct::new(3200., -0.003)?.white_point()?;
let to_d65 = BradfordAdaptation::new(light, WhitePoint::D65);
// Measure a white: D65 is about 6504 K, Duv +0.0032.
let d65 = WhitePoint::D65.cct()?;
assert!((d65.kelvin() - 6504.).abs() < 1.);
// The CIE daylight locus is separate, and only exists from 4000 K.
assert!(daylight_xy(3200.).is_err());
# let _ = (to_d65, daylight_xy(5003.)?);
# Ok::<(), xgpui_color::ColorError>(())
```

- **Range.** `Cct` covers 1000–25000 K and |Duv| ≤ 0.05, the range Ohno (2013)
  validates. `Cct::new` and `Cct::from_xy` reject anything outside it.
- **Locus.** The Planckian locus integrates Planck's law (c2 = 1.4388e-2 m·K,
  CIE 015) against the CIE 1931 2° observer from 360 to 780 nm at 1 nm.
- **`to_xy`** follows Ohno (2013) and ANSI C78.377: it offsets along the locus
  normal. It uses the analytic derivative where colour-science takes a 0.01 K
  finite difference.
- **`from_xy`** finds the nearest locus point exactly, by bisecting where the
  offset is normal to the locus. It isn't Ohno's table cascade, so it inverts
  `to_xy` to rounding error. That costs about 300 locus evaluations, each
  over 421 wavelengths, so call it per interaction (an eyedropper, a slider),
  not per pixel.
- **Imaginary whites.** At low temperatures, a positive Duv can leave the
  spectral locus. Such a point has a CCT but no `WhitePoint`.

`tests/cct_numeric.rs` compares against colour-science 0.4.7 fixtures in
`tests/reference/cct.rs`:

| Check | Agreement |
| --- | --- |
| Planckian uv | 5e-16 |
| CCT/Duv → xy | 1e-7 in uv, the size of colour-science's finite-difference normal |
| xy → CCT/Duv, against colour-science's Ohno 2013 cascade | 3e-6 relative CCT and 5e-8 Duv |
| CIE daylight locus | 1e-15 |
| `from_xy(to_xy(…))` round trip | 2e-13 relative CCT |

`scripts/generate_cct_references.py` regenerates the fixtures and the
colour-matching table in `src/cie1931.rs`. Run it with `--check` to verify them.
The color lab's `white-balance` view (`just color white-balance`) plots both loci
with the AP0 and AP1 gamuts.

## Sampled and parametric decoding

`SampledCurve::new(Vec<u16>)` accepts 2–65,536 nondecreasing samples. Decoding
interpolates continuously in f64 between normalized entries; it does not round
input to an integer lookup index. Tables are immutable shared allocations.

`ParametricCurve::new([g,a,b,c,d,e,f])` evaluates `(a*x+b)^g+e` for `x>=d`, or
`c*x+f` below it. It validates finite coefficients, positive exponent/slope,
nonnegative lower slope, power domain and finite endpoints. Quantized branch
locations and discontinuities are retained. Output is bounded to 0–1; nonfinite
arithmetic is rejected before clipping. It never substitutes an approximate
named curve. These two curve types require bounded 0–1 inputs; existing named
linear/sRGB/gamma curves retain their signed-extension behavior.

`RgbCurve` and `RgbDefinition` are now `Clone`, with borrowed evaluation/accessors.
Sample tables remain shared when metadata is cloned.

## Optional ICC parsing adapter

Enable `xgpui-color`'s **`icc`** feature to use `icc::IccRgbProfile`. Default builds
still have no runtime dependencies. The optional moxcms dependency only parses;
all curve evaluation, adaptation and conversion use this crate's f64 core.

```rust,ignore
use xgpui_color::icc::IccRgbProfile;

// Profile bytes are extracted by the application; parse on its admitted worker.
let profile = IccRgbProfile::parse(&profile_bytes)?;
let rgb = profile.into_rgb_definition();
// Supply rgb as custom metadata alongside decoded pixels to xgpui-media.
```

The initial subset is deliberately strict: ICC v2/v4 RGB input/display profiles,
XYZ PCS with the standard encoded D50 illuminant, matrix colorants, monotone
u16 curves (including linear/gamma encodings), and parametric function types
0, 3 and 4. Parametric coefficients must have magnitude below 128 so their
s15Fixed16 values remain exact through the parser's f32 representation. The
adapter rejects LUTs, CMYK/gray, device links/output profiles, CICP, unrecognized
tags and unsupported curve semantics. Informational description/copyright/device
text and chromaticity tags are permitted. This is not general ICC support.

Admission caps: 512 KiB profile bytes, 32 tags, 65,536 entries per curve and 4 KiB
per informational tag. Preflight checks header size, tag bounds, duplicates,
partial overlap and curve counts before calling the parser. Exact shared tag
ranges are permitted. The dependency's own parser limits are also configured.
Parsing is synchronous and bounded, with no implicit thread creation; applications
own worker admission and missing-profile policy. This is not a fuzzing/security
certification.

Matrix tags already describe PCS colorants. The adapter uses the encoded header
PCS white, adapts once to D65 and does not reapply `chad` or substitute media
white. It provides no rendering-intent selection, black-point compensation,
profile-name inference or file decoding. `decode_to_pcs` exposes the original
relative XYZ PCS for validation/integration; `rgb_definition` supplies the
adapted custom definition used by media ingestion.

### Writing profiles

`IccRgbProfile::encode_v4` writes any `RgbDefinition` as an ICC v4.4 display
(`mntr`) matrix/TRC profile, with the same feature:

```rust,ignore
use xgpui_color::icc::{IccProfileInfo, IccRgbProfile};

let bytes = IccRgbProfile::encode_v4(
    &definition,
    IccProfileInfo {
        description: "My working space",
        copyright: "No copyright, use freely",
        created: [2026, 12, 2, 9, 30, 0], // UTC; supplied so output is reproducible
    },
)?;
```

It writes only the tags the parser admits, following the v4 display
conventions: XYZ/D50 PCS with the encoded header illuminant; colorants
Bradford-adapted from D65 to that D50, with `chad` recording the adaptation;
`wtpt` set to the D50 PCS white; `mluc` `desc` and `cprt`; and a zero profile ID
(not computed). Curves keep their form: linear is an empty `curv`, a gamma that
is a multiple of 1/256 is a one-entry `curv` (others are `para` function 0),
sRGB is `para` function 3 with the IEC 61966-2-1 coefficients, sampled curves
are `curv` tables, and parametric curves are `para` 0, 3 or 4. Equal curves
share one tag.

Every number is rounded to s15Fixed16 (1/65536). Parsed back, the D65 matrix is
within one step (measured 1.0e-5) and parametric curves decode within one step
(measured 7.2e-6); sampled tables and 1/256 gammas are exact. ICC curves cover
0–1, so the signed extension of sRGB and gamma curves is not represented. The
writer rejects values the parser would reject (`para` coefficients of magnitude
128 or more; a 1/256-multiple gamma is a `curv` entry and goes up to 255), text
over 2034 UTF-16 units and dates that don't exist, and parses its own output
before returning it.

`RgbDefinition` keeps only D65-relative colorants, so `chad` always records the
D65 to D50 adaptation, even for a space defined at another white (ACEScg,
ProPhoto, a custom white). Relative colorimetric and perceptual transforms are
exact; an absolute colorimetric CMM that undoes `chad` sees D65 as the
unadapted white.

`tests/icc_writer.rs` round-trips sRGB, Display P3, BT.2020, Adobe RGB, ProPhoto,
ACEScg, ACES2065-1 and mixed sampled/parametric/gamma curves. It also checks
the header and tag layout. Three cross-checks compare the output with other
sources:

- moxcms reads the same colorants and text.
- moxcms, used as an independent CMM between two written profiles, agrees
  with this crate's own decode and matrices within 4.3e-5.
- The colorants are within 4.6e-5 of the published ICC sRGB v4 and Apple
  Display P3 profiles.
