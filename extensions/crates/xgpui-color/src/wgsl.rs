//! Pack CPU matrices for WGSL uniforms and storage buffers.
//!
//! The crate's matrices are row-major and multiply column vectors. WGSL
//! matrices are column-major, and a `mat3x3<f32>` in a uniform or storage
//! buffer is three `vec3<f32>` columns at a 16-byte stride: 48 bytes, with
//! one padding float after each column. These helpers transpose into that
//! layout, so `m * v` in the shader computes the same product as the CPU
//! matrix applied to `v`. Upload the result to a WGSL field such as
//! `struct Params { working_to_display: mat3x3<f32>, ... }`.
//!
//! ```
//! use xgpui_color::{RgbDefinition, RgbSpace, wgsl};
//!
//! let working = RgbDefinition::acescg();
//! let display = RgbDefinition::linear_space(RgbSpace::DisplayP3);
//! let uniform: [[f32; 4]; 3] =
//!     wgsl::mat3x3_from_row_major(working.linear_to_linear_matrix(&display))?;
//! assert_eq!(uniform[0][3], 0.); // padding
//! # Ok::<(), xgpui_color::ColorError>(())
//! ```
use crate::{ColorError, Result};

/// A row-major 3×3 matrix as the three padded columns of a WGSL
/// `mat3x3<f32>` (48 bytes). Rejects nonfinite input and entries that
/// overflow `f32`.
pub fn mat3x3_from_row_major(row_major: [[f64; 3]; 3]) -> Result<[[f32; 4]; 3]> {
    let mut columns = [[0f32; 4]; 3];
    for (column, packed) in columns.iter_mut().enumerate() {
        for (row, value) in row_major.iter().enumerate() {
            let narrowed = value[column] as f32;
            if !narrowed.is_finite() {
                return Err(ColorError);
            }
            packed[row] = narrowed;
        }
    }
    Ok(columns)
}

/// [`mat3x3_from_row_major`] flattened to 12 floats, for byte-oriented uploads.
pub fn mat3x3_from_row_major_flat(row_major: [[f64; 3]; 3]) -> Result<[f32; 12]> {
    let columns = mat3x3_from_row_major(row_major)?;
    Ok(std::array::from_fn(|i| columns[i / 4][i % 4]))
}
