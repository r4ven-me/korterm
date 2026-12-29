//! OpenGL rendering for KorTerm.
//!
//! Split in three layers so the logic stays testable without a GL context:
//! [`palette`] resolves colors, [`atlas`] rasterizes glyphs, [`scene`] builds
//! vertices, and [`gl`] uploads them and draws.

pub mod atlas;
pub mod fallback;
pub mod gl;
pub mod hinting;
pub mod palette;
pub mod scene;
pub mod theme;

pub use atlas::{Atlas, CellMetrics, GlyphInfo};
pub use gl::GlRenderer;
pub use kor_theme::{contrast_ratio, with_contrast};
pub use palette::Palette;
pub use scene::{build_vertices, grid_size, CellPaint, Frame, Vertex};
pub use theme::{theme_name_index, Theme};
