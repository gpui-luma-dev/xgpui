//! Field-less policy and space enums work as hash keys, so callers can key
//! conversion caches on them directly (#558).
use std::collections::HashSet;
use xgpui_color::{GamutMapping, HueInterpolation, RgbSpace};

#[test]
fn gamut_mapping_is_a_hash_key() {
    let keys: HashSet<_> = [
        GamutMapping::Clip,
        GamutMapping::ReduceChroma,
        GamutMapping::CssLocalMinde,
        GamutMapping::Clip,
    ]
    .into_iter()
    .collect();
    assert_eq!(keys.len(), 3);
    assert!(keys.contains(&GamutMapping::CssLocalMinde));
}

#[test]
fn rgb_space_is_a_hash_key() {
    let keys: HashSet<_> = [
        RgbSpace::Srgb,
        RgbSpace::DisplayP3,
        RgbSpace::Rec2020,
        RgbSpace::AdobeRgb1998,
        RgbSpace::ProPhotoRgb,
        RgbSpace::Srgb,
    ]
    .into_iter()
    .collect();
    assert_eq!(keys.len(), 5);
    assert!(keys.contains(&RgbSpace::ProPhotoRgb));
}

#[test]
fn hue_interpolation_is_a_hash_key() {
    let keys: HashSet<_> = [
        HueInterpolation::Shorter,
        HueInterpolation::Longer,
        HueInterpolation::Increasing,
        HueInterpolation::Decreasing,
        HueInterpolation::Shorter,
    ]
    .into_iter()
    .collect();
    assert_eq!(keys.len(), 4);
    assert!(keys.contains(&HueInterpolation::Decreasing));
}

#[test]
fn cache_key_of_space_and_policy() {
    let mut cache = HashSet::new();
    assert!(cache.insert((RgbSpace::DisplayP3, GamutMapping::CssLocalMinde)));
    assert!(cache.insert((RgbSpace::Srgb, GamutMapping::CssLocalMinde)));
    assert!(!cache.insert((RgbSpace::DisplayP3, GamutMapping::CssLocalMinde)));
}
