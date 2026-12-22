//! Glyph atlas: rasterizes glyphs on demand and packs them into one
//! single-channel texture.

use std::collections::HashMap;
use std::path::PathBuf;

use freetype::bitmap::PixelMode;
use freetype::face::LoadFlag;

use crate::fallback;
use crate::hinting::Rendering;
use freetype::{Face, Library};

/// Side length of the square atlas texture, in pixels.
pub const ATLAS_SIZE: u32 = 1024;
/// Gap between packed glyphs, so bilinear sampling never bleeds neighbours.
const PADDING: u32 = 1;

/// Characters normally needed by the UI: printable ASCII followed by the
/// contiguous Unicode code-point range `U+0400..=U+052F`.
pub fn common_characters() -> impl Iterator<Item = char> + Clone {
    (' '..='~').chain('\u{0400}'..='\u{052f}')
}

/// Cell geometry derived from the font, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    /// Distance from the top of the cell to the text baseline.
    pub baseline: f32,
}

/// Where one glyph lives in the atlas and where it sits relative to its cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphInfo {
    /// Texture coordinates `[u0, v0, u1, v1]` in 0..1.
    pub uv: [f32; 4],
    /// Offset of the glyph's top-left corner from the cell's top-left corner.
    pub offset: [f32; 2],
    /// Glyph bitmap size in pixels.
    pub size: [f32; 2],
    /// True for a colour glyph, whose coordinates index the colour atlas.
    pub colored: bool,
}

#[derive(Debug)]
pub enum AtlasError {
    NoFont,
    FontParse(String),
}

impl std::fmt::Display for AtlasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFont => write!(f, "no monospace font found on the system"),
            Self::FontParse(msg) => write!(f, "cannot parse font: {msg}"),
        }
    }
}

impl std::error::Error for AtlasError {}

pub struct Atlas {
    // Field order matters: the faces must be dropped before the library they came from.
    face: Face<Vec<u8>>,
    /// Fallback faces, loaded on demand, each with the file and face index it came from.
    fallbacks: Vec<(PathBuf, i32, Face<Vec<u8>>)>,
    /// The fallback for each character the primary face lacks: an index into `fallbacks`, or
    /// `None` when no installed font has the character.
    fallback_for: HashMap<char, Option<usize>>,
    family: String,
    px: f32,
    library: Library,
    /// Hinting and antialiasing from fontconfig for this family.
    load_flags: LoadFlag,
    metrics: CellMetrics,
    glyphs: HashMap<char, Option<GlyphInfo>>,
    allocator: AtlasAllocator,
    pixels: Vec<u8>,
    dirty: bool,
    /// RGBA pixels of the colour glyphs. Allocated on the first colour glyph.
    color_pixels: Vec<u8>,
    color_allocator: AtlasAllocator,
    color_dirty: bool,
}

impl Atlas {
    /// Loads the system's default monospace font at `px` pixels.
    pub fn system_monospace(px: f32) -> Result<Self, AtlasError> {
        Self::from_family("monospace", px)
    }

    /// Loads font family `family` at `px` pixels, falling back to the system
    /// monospace font when the family is not installed.
    pub fn from_family(family: &str, px: f32) -> Result<Self, AtlasError> {
        let db = system_fonts();
        let families = [fontdb::Family::Name(family), fontdb::Family::Monospace];
        let from_db = db
            .query(&fontdb::Query {
                families: &families,
                ..fontdb::Query::default()
            })
            .and_then(|id| db.with_face_data(id, |data, index| (data.to_vec(), index)));
        // fontdb knows `monospace` only as "Courier New" unless it reads a fontconfig alias, so a
        // minimal system has no match for it. fontconfig itself still resolves the name.
        let (data, index) = match from_db {
            Some(found) => found,
            None => {
                let (path, index) = fallback::find(family, 'M', false).ok_or(AtlasError::NoFont)?;
                let data = std::fs::read(path).map_err(|_| AtlasError::NoFont)?;
                (data, index as u32)
            }
        };
        let library = Library::init().map_err(|e| AtlasError::FontParse(e.to_string()))?;
        let face = library
            .new_memory_face2(data, index as isize)
            .map_err(|e| AtlasError::FontParse(e.to_string()))?;
        Self::new(
            family,
            library,
            face,
            px,
            Rendering::for_family(family).load_flags(),
        )
    }

    fn new(
        family: &str,
        library: Library,
        face: Face<Vec<u8>>,
        px: f32,
        load_flags: LoadFlag,
    ) -> Result<Self, AtlasError> {
        // A char size in 26.6 fixed point; resolution 0 keeps FreeType's 72 dpi, so the
        // value is in pixels.
        face.set_char_size(0, (px * 64.0).round() as isize, 0, 0)
            .map_err(|e| AtlasError::FontParse(e.to_string()))?;
        let size = face
            .size_metrics()
            .ok_or_else(|| AtlasError::FontParse("no size metrics".into()))?;
        face.load_char('M' as usize, load_flags)
            .map_err(|e| AtlasError::FontParse(e.to_string()))?;
        let advance = face.glyph().advance().x as f32 / 64.0;
        let ascender = size.ascender as f32 / 64.0;
        let descender = size.descender as f32 / 64.0;
        let metrics = CellMetrics {
            width: advance.ceil(),
            height: (ascender - descender).ceil(),
            baseline: ascender.ceil(),
        };
        Ok(Self {
            face,
            fallbacks: Vec::new(),
            fallback_for: HashMap::new(),
            family: family.to_string(),
            px,
            library,
            load_flags,
            metrics,
            glyphs: HashMap::new(),
            allocator: AtlasAllocator::new(ATLAS_SIZE),
            pixels: vec![0; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            dirty: true,
            color_pixels: Vec::new(),
            color_allocator: AtlasAllocator::new(ATLAS_SIZE),
            color_dirty: false,
        })
    }

    pub fn metrics(&self) -> CellMetrics {
        self.metrics
    }

    /// Adds spacing to the cell geometry, in device pixels: `line` is added to the height and
    /// split evenly above and below the text, `letter` to the width. The glyphs stay as they are.
    pub fn with_spacing(mut self, line: f32, letter: f32) -> Self {
        self.metrics.width = (self.metrics.width + letter).max(1.0);
        self.metrics.height = (self.metrics.height + line).max(1.0);
        self.metrics.baseline += (line / 2.0).round();
        self
    }

    /// Returns the glyph for `c`, rasterizing it on first use.
    /// `None` means the glyph has no ink (space) or the atlas is full.
    pub fn glyph(&mut self, c: char) -> Option<GlyphInfo> {
        // Control characters have no glyph; asking a font would draw its `.notdef` box.
        if c.is_control() {
            return None;
        }
        if let Some(cached) = self.glyphs.get(&c) {
            return *cached;
        }
        let info = self.rasterize(c);
        self.glyphs.insert(c, info);
        info
    }

    /// Rasterizes `characters` up front so their first use does not stall rendering.
    ///
    /// Already cached characters, including glyphs cached as unavailable, are skipped.
    /// If the atlas fills up, remaining characters are cached as unavailable without
    /// moving or invalidating any glyphs that were already allocated.
    pub fn pre_rasterize<I>(&mut self, characters: I)
    where
        I: IntoIterator<Item = char>,
    {
        for c in characters {
            let _ = self.glyph(c);
        }
    }

    /// Pre-rasterizes printable ASCII and Unicode `U+0400..=U+052F`.
    pub fn pre_rasterize_common(&mut self) {
        self.pre_rasterize(common_characters());
    }

    /// The fallback for `c` (`None`: the primary face) and the glyph index in that face. Without
    /// a font that has `c`, the primary face's missing-glyph index is used.
    fn resolve(&mut self, c: char) -> (Option<usize>, u32) {
        let primary = self.face.get_char_index(c as usize).filter(|&i| i != 0);
        // Emoji prefer a colour font even when the primary font has a single-colour glyph.
        let emoji = fallback::is_emoji_presentation(c);
        if let (Some(index), false) = (primary, emoji) {
            return (None, index);
        }
        let slot = match self.fallback_for.get(&c) {
            Some(slot) => *slot,
            None => {
                let slot = self.load_fallback(c);
                self.fallback_for.insert(c, slot);
                slot
            }
        };
        match slot {
            // A single-colour fallback does not replace a primary glyph for an emoji.
            Some(i) if !(emoji && primary.is_some() && !self.fallbacks[i].2.has_color()) => {
                let index = self.fallbacks[i].2.get_char_index(c as usize).unwrap_or(0);
                (Some(i), index)
            }
            _ => (None, primary.unwrap_or(0)),
        }
    }

    /// Loads the installed font that contains `c`, unless its file is loaded already.
    fn load_fallback(&mut self, c: char) -> Option<usize> {
        // Emoji look for a colour font first, then accept a single-colour one.
        let colour = fallback::is_emoji_presentation(c);
        let (path, index) = colour
            .then(|| fallback::find_colour(c))
            .flatten()
            .or_else(|| fallback::find(&self.family, c, false))?;
        // The same file and face may be loaded already. It is used only if it has `c`.
        if let Some(pos) = self
            .fallbacks
            .iter()
            .position(|(loaded, loaded_index, _)| *loaded == path && *loaded_index == index)
        {
            return self.fallbacks[pos]
                .2
                .get_char_index(c as usize)
                .filter(|&i| i != 0)
                .map(|_| pos);
        }
        let data = std::fs::read(&path).ok()?;
        let face = self.library.new_memory_face2(data, index as isize).ok()?;
        if face.has_color() {
            // Colour bitmap fonts have fixed strikes; the largest one gives the best scaling.
            let strikes = face.raw().num_fixed_sizes;
            face.select_size(strikes.checked_sub(1)?).ok()?;
        } else {
            face.set_char_size(0, (self.px * 64.0).round() as isize, 0, 0)
                .ok()?;
        }
        // fontconfig's best match may still lack the character; then it is not used.
        face.get_char_index(c as usize).filter(|&i| i != 0)?;
        self.fallbacks.push((path, index, face));
        Some(self.fallbacks.len() - 1)
    }

    fn rasterize(&mut self, c: char) -> Option<GlyphInfo> {
        // Native hinting (the font's own instructions, as Tilix and Pango use), not light.
        let (fallback, index) = self.resolve(c);
        let face = match fallback {
            None => &self.face,
            Some(i) => &self.fallbacks[i].2,
        };
        if face.has_color() {
            return self.rasterize_colour(fallback, index);
        }
        if face
            .load_glyph(index, self.load_flags | LoadFlag::RENDER)
            .is_err()
        {
            // A failed glyph stays empty for this atlas; nothing else can change it.
            return None;
        }
        // Copy the bitmap out: the glyph slot is reused by the next load.
        let (w, h, left, top, rows) = {
            let slot = face.glyph();
            let bitmap = slot.bitmap();
            let (w, h) = (
                usize::try_from(bitmap.width()).ok()?,
                usize::try_from(bitmap.rows()).ok()?,
            );
            if w == 0 || h == 0 || w > ATLAS_SIZE as usize || h > ATLAS_SIZE as usize {
                return None;
            }
            let mode = bitmap.pixel_mode().ok()?;
            let rows = decode_bitmap(mode, w, h, bitmap.pitch(), bitmap.buffer()).ok()?;
            (w, h, slot.bitmap_left(), slot.bitmap_top(), rows)
        };
        let (w32, h32) = (w as u32, h as u32);
        // Never recycle a page while scene vertices may still reference it. Once the page is
        // full, missing glyphs are cached as `None`; existing UVs remain valid and a working set
        // larger than one page degrades deterministically instead of resetting every frame.
        let (x, y) = self.allocator.allocate(w32, h32)?;
        for (row, line) in rows.chunks_exact(w).enumerate() {
            let dst = (y as usize + row) * ATLAS_SIZE as usize + x as usize;
            self.pixels[dst..dst + w].copy_from_slice(line);
        }
        self.dirty = true;
        let size = ATLAS_SIZE as f32;
        let (x, y) = (x as f32, y as f32);
        let (w, h) = (w as f32, h as f32);
        Some(GlyphInfo {
            uv: [x / size, y / size, (x + w) / size, (y + h) / size],
            offset: [left as f32, self.metrics.baseline - top as f32],
            size: [w, h],
            colored: false,
        })
    }

    /// Rasterizes a colour glyph (a bitmap strike with BGRA pixels) into the colour atlas, scaled
    /// to the cell height and centred in the one or two cells it spans.
    fn rasterize_colour(&mut self, fallback: Option<usize>, index: u32) -> Option<GlyphInfo> {
        let face = match fallback {
            None => &self.face,
            Some(i) => &self.fallbacks[i].2,
        };
        face.load_glyph(index, LoadFlag::COLOR | LoadFlag::RENDER)
            .ok()?;
        let (w, h, rgba) = {
            let slot = face.glyph();
            let bitmap = slot.bitmap();
            let (w, h) = (
                usize::try_from(bitmap.width()).ok()?,
                usize::try_from(bitmap.rows()).ok()?,
            );
            if w == 0 || h == 0 || !matches!(bitmap.pixel_mode().ok()?, PixelMode::Bgra) {
                return None;
            }
            (w, h, decode_colour(w, h, bitmap.pitch(), bitmap.buffer())?)
        };
        let (cell_w, cell_h) = (self.metrics.width, self.metrics.height);
        // Emoji fill most of the cell height, and never more than the two cells they span.
        let scale = ((cell_h * 0.92) / h as f32).min((2.0 * cell_w) / w as f32);
        let new_w = ((w as f32 * scale).round() as usize).max(1);
        let new_h = ((h as f32 * scale).round() as usize).max(1);
        if new_w > ATLAS_SIZE as usize || new_h > ATLAS_SIZE as usize {
            return None;
        }
        let pixels = resample_rgba(&rgba, w, h, new_w, new_h);
        let (x, y) = self.color_allocator.allocate(new_w as u32, new_h as u32)?;
        if self.color_pixels.is_empty() {
            self.color_pixels = vec![0; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
        }
        let stride = ATLAS_SIZE as usize * 4;
        for (row, line) in pixels.chunks_exact(new_w * 4).enumerate() {
            let dst = (y as usize + row) * stride + x as usize * 4;
            self.color_pixels[dst..dst + new_w * 4].copy_from_slice(line);
        }
        self.color_dirty = true;
        let size = ATLAS_SIZE as f32;
        let (x, y) = (x as f32, y as f32);
        let (gw, gh) = (new_w as f32, new_h as f32);
        let span = if gw > cell_w { 2.0 * cell_w } else { cell_w };
        Some(GlyphInfo {
            uv: [x / size, y / size, (x + gw) / size, (y + gh) / size],
            offset: [(span - gw) / 2.0, (cell_h - gh) / 2.0],
            size: [gw, gh],
            colored: true,
        })
    }

    /// Single-channel pixel data, `ATLAS_SIZE` x `ATLAS_SIZE`, row-major.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// True if pixels changed since the last call; clears the flag.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// RGBA pixels of the colour atlas, `ATLAS_SIZE` x `ATLAS_SIZE`, row-major. Empty until the
    /// first colour glyph is drawn.
    pub fn color_pixels(&self) -> &[u8] {
        &self.color_pixels
    }

    /// True if colour pixels changed since the last call; clears the flag.
    pub fn take_color_dirty(&mut self) -> bool {
        std::mem::take(&mut self.color_dirty)
    }
}

/// The installed fonts, scanned once. Scanning takes long enough to stall the UI,
/// and zooming asks for new atlases often.
fn system_fonts() -> &'static fontdb::Database {
    static DB: std::sync::OnceLock<fontdb::Database> = std::sync::OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BitmapDecodeError {
    UnsupportedMode(PixelMode),
    InvalidPitch,
    BufferTooShort,
    SizeOverflow,
}

/// Converts the FreeType bitmap formats supported by the single-channel atlas to 8-bit alpha.
/// Negative pitch is rejected: `freetype-rs` exposes the allocation but not a row-zero slice
/// suitable for safely walking a bottom-up bitmap.
/// Converts a BGRA bitmap, which FreeType stores with premultiplied alpha, to straight RGBA.
/// `None` for a pitch or buffer that cannot hold the bitmap.
fn decode_colour(width: usize, height: usize, pitch: i32, buffer: &[u8]) -> Option<Vec<u8>> {
    let pitch = usize::try_from(pitch).ok()?;
    let row_bytes = width.checked_mul(4)?;
    if pitch < row_bytes || buffer.len() < (height - 1) * pitch + row_bytes {
        return None;
    }
    let mut out = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        let source = &buffer[row * pitch..row * pitch + row_bytes];
        let (pixels, _) = source.as_chunks::<4>();
        for px in pixels {
            let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
            if a == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let straight = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
            out.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
        }
    }
    Some(out)
}

/// Bilinear resampling of an RGBA image from `sw` x `sh` to `dw` x `dh`.
fn resample_rgba(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy - fy.floor());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx - fx.floor());
            let x1 = (x0 + 1).min(sw - 1);
            for channel in 0..4 {
                let at = |xx: usize, yy: usize| src[(yy * sw + xx) * 4 + channel] as f32;
                let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
                let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
                out[(y * dw + x) * 4 + channel] = (top + (bottom - top) * ty).round() as u8;
            }
        }
    }
    out
}

fn decode_bitmap(
    mode: PixelMode,
    width: usize,
    height: usize,
    pitch: i32,
    buffer: &[u8],
) -> Result<Vec<u8>, BitmapDecodeError> {
    let source_width = match mode {
        PixelMode::Gray => width,
        PixelMode::Mono => {
            width
                .checked_add(7)
                .ok_or(BitmapDecodeError::SizeOverflow)?
                / 8
        }
        unsupported => return Err(BitmapDecodeError::UnsupportedMode(unsupported)),
    };
    let pitch = usize::try_from(pitch).map_err(|_| BitmapDecodeError::InvalidPitch)?;
    if pitch < source_width {
        return Err(BitmapDecodeError::InvalidPitch);
    }
    let needed = height
        .checked_sub(1)
        .and_then(|rows| rows.checked_mul(pitch))
        .and_then(|offset| offset.checked_add(source_width))
        .ok_or(BitmapDecodeError::SizeOverflow)?;
    if buffer.len() < needed {
        return Err(BitmapDecodeError::BufferTooShort);
    }

    let capacity = width
        .checked_mul(height)
        .ok_or(BitmapDecodeError::SizeOverflow)?;
    let mut alpha = Vec::with_capacity(capacity);
    for row in 0..height {
        let source = &buffer[row * pitch..row * pitch + source_width];
        match mode {
            PixelMode::Gray => alpha.extend_from_slice(source),
            PixelMode::Mono => {
                alpha.extend((0..width).map(|column| {
                    let byte = source[column / 8];
                    if byte & (0x80 >> (column % 8)) == 0 {
                        0
                    } else {
                        255
                    }
                }));
            }
            _ => unreachable!("unsupported pixel modes return before decoding"),
        }
    }
    Ok(alpha)
}

/// Never recycles atlas coordinates, so failed allocations cannot invalidate existing UVs.
struct AtlasAllocator {
    packer: ShelfPacker,
}

impl AtlasAllocator {
    fn new(size: u32) -> Self {
        Self {
            packer: ShelfPacker::new(size),
        }
    }

    fn allocate(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        self.packer.allocate(width, height)
    }
}

/// Simple shelf packer: fills rows left to right, starts a new row when full.
struct ShelfPacker {
    size: u32,
    x: u32,
    y: u32,
    row_height: u32,
}

impl ShelfPacker {
    fn new(size: u32) -> Self {
        Self {
            size,
            x: 0,
            y: 0,
            row_height: 0,
        }
    }

    fn allocate(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w > self.size || h > self.size {
            return None;
        }
        if self.x + w > self.size {
            self.x = 0;
            self.y += self.row_height + PADDING;
            self.row_height = 0;
        }
        if self.y + h > self.size {
            return None;
        }
        let at = (self.x, self.y);
        self.x += w + PADDING;
        self.row_height = self.row_height.max(h);
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn common_characters_cover_printable_ascii_and_cyrillic() {
        let characters: Vec<_> = common_characters().collect();

        assert_eq!(characters.len(), 95 + 0x130);
        assert_eq!(&characters[..95], &(' '..='~').collect::<Vec<_>>());
        assert_eq!(characters[95], '\u{0400}');
        assert_eq!(characters.last(), Some(&'\u{052f}'));
    }

    #[test]
    fn common_characters_are_unique_and_repeatable() {
        let first: Vec<_> = common_characters().collect();
        let second: Vec<_> = common_characters().collect();
        let unique: HashSet<_> = first.iter().copied().collect();

        assert_eq!(first, second);
        assert_eq!(unique.len(), first.len());
    }

    #[test]
    fn packer_wraps_to_next_row_when_full() {
        let mut p = ShelfPacker::new(10);
        assert_eq!(p.allocate(6, 4), Some((0, 0)));
        assert_eq!(p.allocate(6, 3), Some((0, 5)));
    }

    #[test]
    fn packer_reports_full_atlas() {
        let mut p = ShelfPacker::new(4);
        assert_eq!(p.allocate(4, 4), Some((0, 0)));
        assert_eq!(p.allocate(1, 1), None);
    }

    #[test]
    fn packer_rejects_glyph_larger_than_atlas() {
        let mut p = ShelfPacker::new(4);
        assert_eq!(p.allocate(5, 1), None);
    }

    #[test]
    fn atlas_allocator_never_recycles_uvs_and_allows_smaller_glyphs_after_a_failure() {
        let mut allocator = AtlasAllocator::new(10);
        assert_eq!(allocator.allocate(6, 4), Some((0, 0)));
        assert_eq!(allocator.allocate(6, 7), None);
        assert_eq!(allocator.allocate(2, 2), Some((0, 5)));
        assert_eq!(allocator.allocate(6, 4), Some((3, 5)));
        assert_eq!(allocator.allocate(1, 1), None);
    }

    #[test]
    fn gray_bitmap_discards_pitch_padding() {
        let bitmap = [1, 2, 3, 99, 4, 5, 6, 99];
        assert_eq!(
            decode_bitmap(PixelMode::Gray, 3, 2, 4, &bitmap),
            Ok(vec![1, 2, 3, 4, 5, 6])
        );
    }

    #[test]
    fn mono_bitmap_expands_msb_first_and_ignores_padding() {
        let bitmap = [0b1010_0101, 0b1100_0000, 99, 99, 0b0101_1010, 0b0000_0000];
        assert_eq!(
            decode_bitmap(PixelMode::Mono, 10, 2, 4, &bitmap),
            Ok(vec![
                255, 0, 255, 0, 0, 255, 0, 255, 255, 255, 0, 255, 0, 255, 255, 0, 255, 0, 0, 0,
            ])
        );
    }

    #[test]
    fn bitmap_decoder_rejects_unsafe_or_unsupported_layouts() {
        assert_eq!(
            decode_bitmap(PixelMode::Gray, 1, 1, -1, &[255]),
            Err(BitmapDecodeError::InvalidPitch)
        );
        assert_eq!(
            decode_bitmap(PixelMode::Mono, 9, 1, 1, &[255]),
            Err(BitmapDecodeError::InvalidPitch)
        );
        assert_eq!(
            decode_bitmap(PixelMode::Gray, 2, 2, 2, &[0; 3]),
            Err(BitmapDecodeError::BufferTooShort)
        );
        assert_eq!(
            decode_bitmap(PixelMode::Lcd, 3, 1, 3, &[0; 3]),
            Err(BitmapDecodeError::UnsupportedMode(PixelMode::Lcd))
        );
    }
}
