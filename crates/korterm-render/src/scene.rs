//! Turns a grid of resolved cells into triangles for a single draw call.

use crate::atlas::{Atlas, CellMetrics};

/// One vertex as the shader sees it. `#[repr(C)]` keeps the layout stable for GL.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    /// Position in pixels, origin at the top-left of the viewport.
    pub pos: [f32; 2],
    /// Atlas coordinates; negative `u` marks a background-only vertex.
    pub uv: [f32; 2],
    pub fg: [f32; 4],
    pub bg: [f32; 4],
    /// 1.0 for a colour glyph, whose texels are the colours; 0.0 otherwise.
    pub kind: f32,
}

/// A cell with its colors already resolved to RGB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellPaint {
    pub c: char,
    pub fg: [f32; 4],
    pub bg: [f32; 4],
}

/// Everything needed to draw one frame.
pub struct Frame<'a> {
    pub columns: usize,
    pub lines: usize,
    /// Row-major, `columns * lines` entries.
    pub cells: &'a [CellPaint],
    /// Cursor cell, if visible.
    pub cursor: Option<(usize, usize)>,
    pub cursor_kind: CursorKind,
    pub cursor_color: [f32; 4],
    pub cursor_text: [f32; 4],
    /// Blank space in device pixels between the viewport edge and the first cell.
    pub padding: [f32; 2],
}

/// How the cursor is drawn over its cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    /// The whole cell is inverted.
    Block,
    /// A thin bar on the left edge of the cell.
    Bar,
    /// A thin line along the bottom of the cell.
    Underline,
}

/// Thickness in pixels of bar and underline cursors.
const CURSOR_THICKNESS: f32 = 2.0;

/// Sentinel UV for background-only quads; the shader skips the atlas lookup.
const NO_GLYPH: [f32; 4] = [-1.0, -1.0, -1.0, -1.0];

/// Appends vertices for the whole frame: all backgrounds first, then all glyphs,
/// so a glyph's overhang is never covered by a neighbour's background.
pub fn build_vertices(frame: &Frame<'_>, atlas: &mut Atlas, out: &mut Vec<Vertex>) {
    out.clear();
    let metrics = atlas.metrics();
    let cell = |col: usize, line: usize| -> [f32; 2] {
        [
            frame.padding[0] + col as f32 * metrics.width,
            frame.padding[1] + line as f32 * metrics.height,
        ]
    };

    for line in 0..frame.lines {
        for col in 0..frame.columns {
            let paint = cell_paint(frame, col, line);
            let size = [metrics.width, metrics.height];
            // Shade characters become a flat tint: the font draws them as a dot pattern that
            // reads as noise on screen.
            let background = match shade_ratio(paint.c) {
                Some(ratio) => mix(paint.bg, paint.fg, ratio),
                None => paint.bg,
            };
            push_rect(out, cell(col, line), size, NO_GLYPH, paint.fg, background);
        }
    }

    for line in 0..frame.lines {
        for col in 0..frame.columns {
            let paint = cell_paint(frame, col, line);
            if paint.c == ' ' || paint.c.is_control() || shade_ratio(paint.c).is_some() {
                continue;
            }
            // Block elements fill exact fractions of the cell: font glyphs leave seams between
            // neighbours and fall short of the cell edges, which breaks progress bars.
            if let Some((rects, count)) = block_rects(paint.c) {
                let origin = cell(col, line);
                for [fx0, fy0, fx1, fy1] in &rects[..count] {
                    let pos = [
                        origin[0] + fx0 * metrics.width,
                        origin[1] + fy0 * metrics.height,
                    ];
                    let size = [(fx1 - fx0) * metrics.width, (fy1 - fy0) * metrics.height];
                    push_rect(out, pos, size, NO_GLYPH, paint.fg, paint.fg);
                }
                continue;
            }
            // Powerline arrows are drawn exactly to the cell edges, so segments meet with no seam.
            if let Some(arrow) = powerline_arrow(paint.c) {
                let origin = cell(col, line);
                let (x0, y0) = (origin[0], origin[1]);
                let (x1, y1) = (x0 + metrics.width, y0 + metrics.height);
                let ym = (y0 + y1) / 2.0;
                let points = match arrow {
                    Arrow::Right => [[x0, y0], [x1, ym], [x0, y1]],
                    Arrow::Left => [[x1, y0], [x0, ym], [x1, y1]],
                };
                push_triangle(out, points, paint.fg);
                continue;
            }
            if let Some(glyph) = atlas.glyph(paint.c) {
                let origin = cell(col, line);
                let pos = [origin[0] + glyph.offset[0], origin[1] + glyph.offset[1]];
                let kind = if glyph.colored { 1.0 } else { 0.0 };
                push_quad(out, pos, glyph.size, glyph.uv, paint.fg, paint.bg, kind);
            }
        }
    }

    push_cursor(frame, metrics, out);
}

/// Bar and underline cursors are drawn as thin quads over the cell.
/// Block cursors are handled by inverting the cell in `cell_paint`.
fn push_cursor(frame: &Frame<'_>, metrics: CellMetrics, out: &mut Vec<Vertex>) {
    let Some((col, line)) = frame.cursor else {
        return;
    };
    let origin = [
        frame.padding[0] + col as f32 * metrics.width,
        frame.padding[1] + line as f32 * metrics.height,
    ];
    let (pos, size) = match frame.cursor_kind {
        CursorKind::Block => return,
        CursorKind::Bar => (origin, [CURSOR_THICKNESS, metrics.height]),
        CursorKind::Underline => (
            [origin[0], origin[1] + metrics.height - CURSOR_THICKNESS],
            [metrics.width, CURSOR_THICKNESS],
        ),
    };
    push_rect(
        out,
        pos,
        size,
        NO_GLYPH,
        frame.cursor_color,
        frame.cursor_color,
    );
}

/// Solid powerline separators the font draws with antialiased edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrow {
    Right,
    Left,
}

fn powerline_arrow(c: char) -> Option<Arrow> {
    match c {
        '\u{e0b0}' => Some(Arrow::Right),
        '\u{e0b2}' => Some(Arrow::Left),
        _ => None,
    }
}

/// One triangle filled with `color`. The uv sentinel makes the shader use the colour only.
fn push_triangle(out: &mut Vec<Vertex>, points: [[f32; 2]; 3], color: [f32; 4]) {
    for pos in points {
        out.push(Vertex {
            pos,
            uv: [NO_GLYPH[0], NO_GLYPH[1]],
            fg: color,
            bg: color,
            kind: 0.0,
        });
    }
}

/// Filled areas of a Block Elements character (U+2580..=U+259F, minus the shades) as
/// `[x0, y0, x1, y1]` fractions of the cell, with the number of rectangles used.
fn block_rects(c: char) -> Option<([[f32; 4]; 3], usize)> {
    const NONE: [f32; 4] = [0.0; 4];
    const UL: [f32; 4] = [0.0, 0.0, 0.5, 0.5];
    const UR: [f32; 4] = [0.5, 0.0, 1.0, 0.5];
    const LL: [f32; 4] = [0.0, 0.5, 0.5, 1.0];
    const LR: [f32; 4] = [0.5, 0.5, 1.0, 1.0];
    let code = c as u32;
    let one = |rect: [f32; 4]| Some(([rect, NONE, NONE], 1));
    match code {
        0x2580 => one([0.0, 0.0, 1.0, 0.5]),
        // Lower one eighth to seven eighths, then the full block.
        0x2581..=0x2588 => one([0.0, 1.0 - (code - 0x2580) as f32 / 8.0, 1.0, 1.0]),
        // Left seven eighths down to one eighth.
        0x2589..=0x258F => one([0.0, 0.0, (0x2590 - code) as f32 / 8.0, 1.0]),
        0x2590 => one([0.5, 0.0, 1.0, 1.0]),
        0x2594 => one([0.0, 0.0, 1.0, 0.125]),
        0x2595 => one([0.875, 0.0, 1.0, 1.0]),
        0x2596 => one(LL),
        0x2597 => one(LR),
        0x2598 => one(UL),
        0x2599 => Some(([UL, LL, LR], 3)),
        0x259A => Some(([UL, LR, NONE], 2)),
        0x259B => Some(([UL, UR, LL], 3)),
        0x259C => Some(([UL, UR, LR], 3)),
        0x259D => one(UR),
        0x259E => Some(([UR, LL, NONE], 2)),
        0x259F => Some(([UR, LL, LR], 3)),
        _ => None,
    }
}

/// How much of the foreground shows through for a shade character: 25%, 50% or 75%.
fn shade_ratio(c: char) -> Option<f32> {
    match c {
        '\u{2591}' => Some(0.25),
        '\u{2592}' => Some(0.5),
        '\u{2593}' => Some(0.75),
        _ => None,
    }
}

/// Linear blend from `from` to `to` by `t` in 0..=1, per channel.
fn mix(from: [f32; 4], to: [f32; 4], t: f32) -> [f32; 4] {
    let mut out = [0.0; 4];
    for (i, channel) in out.iter_mut().enumerate() {
        *channel = from[i] + (to[i] - from[i]) * t;
    }
    out
}

/// Cell at `(col, line)` with the cursor applied as an inverted block.
fn cell_paint(frame: &Frame<'_>, col: usize, line: usize) -> CellPaint {
    let mut paint = frame.cells[line * frame.columns + col];
    if frame.cursor == Some((col, line)) && frame.cursor_kind == CursorKind::Block {
        paint.bg = frame.cursor_color;
        paint.fg = frame.cursor_text;
    }
    paint
}

/// Two triangles for an axis-aligned rectangle. `uv` is `[u0, v0, u1, v1]`,
/// or `NO_GLYPH` for a plain background quad.
fn push_rect(
    out: &mut Vec<Vertex>,
    pos: [f32; 2],
    size: [f32; 2],
    uv: [f32; 4],
    fg: [f32; 4],
    bg: [f32; 4],
) {
    push_quad(out, pos, size, uv, fg, bg, 0.0);
}

/// Two triangles covering a rectangle, with texture coordinates `uv` and the glyph `kind`.
fn push_quad(
    out: &mut Vec<Vertex>,
    pos: [f32; 2],
    size: [f32; 2],
    uv: [f32; 4],
    fg: [f32; 4],
    bg: [f32; 4],
    kind: f32,
) {
    let [x0, y0] = pos;
    let [x1, y1] = [pos[0] + size[0], pos[1] + size[1]];
    let [u0, v0, u1, v1] = uv;
    let corner = |x: f32, y: f32, u: f32, v: f32| Vertex {
        pos: [x, y],
        uv: [u, v],
        fg,
        bg,
        kind,
    };
    let tl = corner(x0, y0, u0, v0);
    let tr = corner(x1, y0, u1, v0);
    let bl = corner(x0, y1, u0, v1);
    let br = corner(x1, y1, u1, v1);
    out.extend_from_slice(&[tl, tr, bl, tr, br, bl]);
}

/// Solid rectangles `(x, y, width, height)` in one colour each, appended to `out`.
/// Used for dividers between panes.
pub fn build_solid(rects: &[([f32; 4], [f32; 4])], out: &mut Vec<Vertex>) {
    out.clear();
    append_solid(rects, out);
}

/// Like `build_solid`, but adds the rectangles to what `out` already holds.
pub fn append_solid(rects: &[([f32; 4], [f32; 4])], out: &mut Vec<Vertex>) {
    for (rect, color) in rects {
        push_rect(
            out,
            [rect[0], rect[1]],
            [rect[2], rect[3]],
            NO_GLYPH,
            *color,
            *color,
        );
    }
}

/// Cell count for a viewport of `width` x `height` pixels.
pub fn grid_size(metrics: CellMetrics, width: f32, height: f32) -> (usize, usize) {
    // A font with a zero-sized cell would divide by zero and ask for an unbounded grid.
    if metrics.width <= 0.0 || metrics.height <= 0.0 {
        return (1, 1);
    }
    let columns = (width / metrics.width).floor().max(1.0) as usize;
    let lines = (height / metrics.height).floor().max(1.0) as usize;
    (columns, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_with(kind: CursorKind, cells: &[CellPaint]) -> Frame<'_> {
        Frame {
            columns: 2,
            lines: 2,
            cells,
            cursor: Some((1, 0)),
            cursor_kind: kind,
            cursor_color: [0.5; 4],
            cursor_text: [0.2; 4],
            padding: [0.0; 2],
        }
    }

    fn blank_cells() -> Vec<CellPaint> {
        vec![
            CellPaint {
                c: ' ',
                fg: [1.0; 4],
                bg: [0.0; 4],
            };
            4
        ]
    }

    #[test]
    fn block_cursor_inverts_cell_without_extra_quad() {
        let cells = blank_cells();
        let frame = frame_with(CursorKind::Block, &cells);
        assert_eq!(cell_paint(&frame, 1, 0).bg, [0.5; 4]);
        assert_eq!(cell_paint(&frame, 0, 0).bg, [0.0; 4]);
    }

    #[test]
    fn bar_and_underline_cursors_are_extra_quads_at_the_cell_edge() {
        let metrics = CellMetrics {
            width: 10.0,
            height: 20.0,
            baseline: 15.0,
        };
        let cells = blank_cells();
        let mut out = Vec::new();
        let frame = frame_with(CursorKind::Bar, &cells);
        push_cursor(&frame, metrics, &mut out);
        assert_eq!(out.len(), 6);
        assert_eq!(out[0].pos, [10.0, 0.0]);
        out.clear();
        let frame = frame_with(CursorKind::Underline, &cells);
        push_cursor(&frame, metrics, &mut out);
        assert_eq!(out[0].pos, [10.0, 18.0]);
    }

    #[test]
    fn grid_size_floors_and_never_returns_zero() {
        let m = CellMetrics {
            width: 10.0,
            height: 20.0,
            baseline: 15.0,
        };
        assert_eq!(grid_size(m, 95.0, 45.0), (9, 2));
        assert_eq!(grid_size(m, 3.0, 3.0), (1, 1));
    }

    #[test]
    fn shade_characters_are_flat_tints() {
        assert_eq!(shade_ratio('\u{2592}'), Some(0.5));
        assert_eq!(shade_ratio('a'), None);
        assert_eq!(mix([0.0; 4], [1.0; 4], 0.25), [0.25; 4]);
    }

    #[test]
    fn powerline_arrows_are_triangles_to_the_cell_edges() {
        assert_eq!(powerline_arrow('\u{e0b0}'), Some(Arrow::Right));
        assert_eq!(powerline_arrow('\u{e0b2}'), Some(Arrow::Left));
        assert_eq!(powerline_arrow('a'), None);
        let mut out = Vec::new();
        push_triangle(&mut out, [[0.0, 0.0], [10.0, 5.0], [0.0, 10.0]], [1.0; 4]);
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].pos, [10.0, 5.0]);
    }

    #[test]
    fn block_elements_fill_exact_cell_fractions() {
        assert_eq!(
            block_rects('\u{2588}'),
            Some(([[0.0, 0.0, 1.0, 1.0], [0.0; 4], [0.0; 4]], 1))
        );
        assert_eq!(block_rects('\u{2584}').unwrap().0[0], [0.0, 0.5, 1.0, 1.0]);
        assert_eq!(block_rects('\u{258C}').unwrap().0[0], [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(block_rects('\u{259B}').unwrap().1, 3);
        assert_eq!(block_rects('\u{2591}'), None);
        assert_eq!(block_rects('a'), None);
    }
}
