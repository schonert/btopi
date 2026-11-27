//! Draws a vt100 screen with egui, and sets up the monospace fonts it needs.

use egui::{
    Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Rect, Sense, Stroke, Ui, Vec2,
};
use std::sync::Arc;

pub const MONO: &str = "btopi-mono";
pub const MONO_BOLD: &str = "btopi-mono-bold";

pub fn mono() -> FontFamily {
    FontFamily::Name(MONO.into())
}

pub fn mono_bold() -> FontFamily {
    FontFamily::Name(MONO_BOLD.into())
}

pub fn ui_medium() -> FontFamily {
    FontFamily::Name("btopi-ui-medium".into())
}

/// Terminal background and default foreground.
#[derive(Clone, Copy)]
pub struct TermStyle {
    pub fg: Color32,
    pub bg: Color32,
    pub font_size: f32,
}

#[derive(Clone)]
pub struct FontReport {
    /// Where the terminal font came from, for the settings window.
    pub source: String,
    pub has_box_drawing: bool,
}

impl FontReport {
    /// Before the first egui pass there are no font metrics to ask for.
    pub fn unprobed(source: String) -> Self {
        Self {
            source,
            has_box_drawing: true,
        }
    }
}

/// Monospace faces to try, as (path, regular face index, bold face index).
fn candidates(user_path: &str) -> Vec<(String, u32, u32)> {
    let mut v = Vec::new();
    let user = crate::config::expand_tilde(user_path.trim());
    if !user.is_empty() {
        v.push((user, 0, 0));
    }
    v.extend(
        [
            // macOS. Menlo.ttc carries Regular at 0 and Bold at 1.
            ("/System/Library/Fonts/Menlo.ttc", 0, 1),
            ("/System/Library/Fonts/SFNSMono.ttf", 0, 0),
            ("/System/Library/Fonts/Monaco.ttf", 0, 0),
            // Linux.
            ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 0, 0),
            ("/usr/share/fonts/TTF/DejaVuSansMono.ttf", 0, 0),
            (
                "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
                0,
                0,
            ),
        ]
        .map(|(p, r, b)| (p.to_owned(), r, b)),
    );
    v
}

/// Registers the terminal font families. egui's built-in Hack stays on as a
/// fallback for anything the chosen face is missing.
pub fn install_fonts(ctx: &egui::Context, user_path: &str) -> String {
    let mut defs = FontDefinitions::default();
    let mut source = "built-in (Hack)".to_owned();
    let mut regular = vec!["Hack".to_owned()];
    let mut bold = vec!["Hack".to_owned()];

    for (path, r_idx, b_idx) in candidates(user_path) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
        defs.font_data.insert(
            "btopi-face".to_owned(),
            Arc::new(FontData::from_blob(Arc::clone(&blob), r_idx)),
        );
        defs.font_data.insert(
            "btopi-face-bold".to_owned(),
            Arc::new(FontData::from_blob(blob, b_idx)),
        );
        regular.insert(0, "btopi-face".to_owned());
        bold.insert(0, "btopi-face-bold".to_owned());
        source = path;
        break;
    }

    // The chrome uses the platform's UI font; only the terminal is monospace.
    let mut ui_fonts = defs.families[&FontFamily::Proportional].clone();
    let mut medium_fonts = Vec::new();
    for (path, medium_path, medium_index) in [
        ("/System/Library/Fonts/SFNS.ttf", None, 0),
        ("/System/Library/Fonts/HelveticaNeue.ttc", None, 10),
        (
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            Some("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"),
            0,
        ),
        (
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            Some("/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"),
            0,
        ),
        (
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            Some("/usr/share/fonts/TTF/DejaVuSans-Bold.ttf"),
            0,
        ),
    ] {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
        let face = FontData::from_blob(Arc::clone(&blob), 0);
        let mut medium = medium_path
            .and_then(|path| std::fs::read(path).ok())
            .map(FontData::from_owned)
            .unwrap_or_else(|| FontData::from_blob(blob, medium_index));
        if face
            .variation_axes()
            .iter()
            .any(|axis| axis.tag == *b"wght")
        {
            medium.tweak.coords.push(b"wght", 560.0);
        }
        defs.font_data.insert("btopi-ui".into(), Arc::new(face));
        defs.font_data
            .insert("btopi-ui-medium".into(), Arc::new(medium));
        ui_fonts.insert(0, "btopi-ui".into());
        medium_fonts.push("btopi-ui-medium".into());
        break;
    }
    medium_fonts.extend(ui_fonts.iter().cloned());

    defs.families.insert(FontFamily::Proportional, ui_fonts);
    defs.families.insert(ui_medium(), medium_fonts);
    defs.families.insert(FontFamily::Monospace, regular.clone());
    defs.families.insert(FontFamily::Name(MONO.into()), regular);
    defs.families
        .insert(FontFamily::Name(MONO_BOLD.into()), bold);
    ctx.set_fonts(defs);
    source
}

/// Which of btop's drawing characters the active font can actually render.
/// Braille is not asked about: we draw it ourselves.
pub fn probe_glyphs(ctx: &egui::Context, source: String) -> FontReport {
    let id = FontId::new(13.0, mono());
    let has_box_drawing = ctx.fonts_mut(|f| f.has_glyph(&id, '\u{2502}')); // │
    FontReport {
        source,
        has_box_drawing,
    }
}

/// Width and height of one character cell, snapped to whole physical pixels so
/// box-drawing lines meet up.
pub fn cell_size(ctx: &egui::Context, font_size: f32) -> Vec2 {
    let ppp = ctx.pixels_per_point().max(0.5);
    ctx.fonts_mut(|f| {
        let id = FontId::new(font_size, mono());
        let w = f.glyph_width(&id, 'M');
        let h = f.row_height(&id);
        Vec2::new(
            ((w * ppp).round().max(1.0)) / ppp,
            ((h * ppp).round().max(1.0)) / ppp,
        )
    })
}

// ------------------------------------------------------------------- colours

/// A modern take on the 16 ANSI colours. btop mostly sends truecolor, so these
/// only show up for themes and text that use the terminal defaults.
const ANSI16: [Color32; 16] = [
    Color32::from_rgb(0x1c, 0x1f, 0x26), // black
    Color32::from_rgb(0xe0, 0x5c, 0x5c), // red
    Color32::from_rgb(0x5c, 0xc8, 0x7a), // green
    Color32::from_rgb(0xd8, 0xb5, 0x50), // yellow
    Color32::from_rgb(0x56, 0x9c, 0xd6), // blue
    Color32::from_rgb(0xb4, 0x7c, 0xd8), // magenta
    Color32::from_rgb(0x4e, 0xc0, 0xc0), // cyan
    Color32::from_rgb(0xc8, 0xcc, 0xd4), // white
    Color32::from_rgb(0x5a, 0x61, 0x70), // bright black
    Color32::from_rgb(0xff, 0x7b, 0x72), // bright red
    Color32::from_rgb(0x7e, 0xe7, 0x97), // bright green
    Color32::from_rgb(0xf2, 0xcc, 0x60), // bright yellow
    Color32::from_rgb(0x79, 0xc0, 0xff), // bright blue
    Color32::from_rgb(0xd2, 0xa8, 0xff), // bright magenta
    Color32::from_rgb(0x76, 0xe3, 0xea), // bright cyan
    Color32::from_rgb(0xf0, 0xf3, 0xf8), // bright white
];

fn indexed(i: u8) -> Color32 {
    match i {
        0..=15 => ANSI16[i as usize],
        16..=231 => {
            let n = i - 16;
            let step = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            Color32::from_rgb(step(n / 36), step((n % 36) / 6), step(n % 6))
        }
        _ => Color32::from_gray(8 + (i - 232) * 10),
    }
}

fn resolve(c: vt100::Color, default: Color32, brighten: bool) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) => indexed(if brighten && i < 8 { i + 8 } else { i }),
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

fn dimmed(c: Color32) -> Color32 {
    Color32::from_rgb(
        (f32::from(c.r()) * 0.6) as u8,
        (f32::from(c.g()) * 0.6) as u8,
        (f32::from(c.b()) * 0.6) as u8,
    )
}

fn cell_colors(cell: &vt100::Cell, st: &TermStyle) -> (Color32, Color32) {
    let (mut fg, mut bg) = (cell.fgcolor(), cell.bgcolor());
    let (mut fg_default, mut bg_default) = (st.fg, st.bg);
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
        std::mem::swap(&mut fg_default, &mut bg_default);
    }
    let mut f = resolve(fg, fg_default, cell.bold());
    if cell.dim() {
        f = dimmed(f);
    }
    (f, resolve(bg, bg_default, false))
}

// ------------------------------------------------------- drawing characters

/// Box drawing, blocks and geometric shapes. These are rendered from the
/// regular face even in bold text: bold monospace faces often lack them
/// (macOS Menlo-Bold has no box drawing at all), and a fallback font with
/// different metrics would break the lines apart.
fn is_graphic(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{25FF}' | '\u{2800}'..='\u{28FF}')
}

/// Braille cells carry a 2×4 dot grid in the low 8 bits of the codepoint.
fn braille_dots(c: char) -> Option<u8> {
    let cp = c as u32;
    // `then`, not `then_some`: the subtraction must not run for other chars.
    (0x2800..=0x28FF).contains(&cp).then(|| (cp - 0x2800) as u8)
}

/// No monospace font shipped with macOS has braille — not even the one egui
/// bundles — and btop draws every graph with it. So we paint the dots: exact,
/// aligned to the cell, and the same on any machine.
fn paint_braille(
    painter: &egui::Painter,
    origin: egui::Pos2,
    cell: Vec2,
    dots: u8,
    color: Color32,
    pixel: f32,
) {
    // Dot n of the pattern, as (column, row) in the 2×4 grid.
    const GRID: [(u8, u8); 8] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (1, 0),
        (1, 1),
        (1, 2),
        (0, 3),
        (1, 3),
    ];
    let sub = Vec2::new(cell.x / 2.0, cell.y / 4.0);
    let size = Vec2::new((sub.x * 0.8).max(pixel), (sub.y * 0.8).max(pixel));
    for (bit, (col, row)) in GRID.iter().enumerate() {
        if dots & (1 << bit) == 0 {
            continue;
        }
        let center = origin
            + Vec2::new(
                (f32::from(*col) + 0.5) * sub.x,
                (f32::from(*row) + 0.5) * sub.y,
            );
        painter.rect_filled(Rect::from_center_size(center, size), 0.0, color);
    }
}

// ------------------------------------------------------------------ painting

/// Paints the screen and returns the response for the area it covers.
pub fn draw(ui: &mut Ui, screen: &vt100::Screen, cell: Vec2, st: &TermStyle) -> egui::Response {
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    let size = Vec2::new(f32::from(cols) * cell.x, f32::from(rows) * cell.y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if !ui.is_rect_visible(rect) {
        return response;
    }

    let painter = ui.painter_at(rect);
    let origin = rect.min;
    let pixel = 1.0 / ui.ctx().pixels_per_point().max(0.5);
    let normal = FontId::new(st.font_size, mono());
    let strong = FontId::new(st.font_size, mono_bold());

    for row in 0..rows {
        let y = origin.y + f32::from(row) * cell.y;

        // Backgrounds, merged into runs so a full-width bar is one rectangle.
        let mut run_start = 0u16;
        let mut run: Option<Color32> = None;
        for col in 0..=cols {
            let here = if col == cols {
                None
            } else {
                screen.cell(row, col).map(|c| cell_colors(c, st).1)
            };
            if here != run {
                if let Some(color) = run {
                    if color != st.bg {
                        painter.rect_filled(
                            Rect::from_min_size(
                                egui::pos2(origin.x + f32::from(run_start) * cell.x, y),
                                Vec2::new(f32::from(col - run_start) * cell.x, cell.y),
                            ),
                            0.0,
                            color,
                        );
                    }
                }
                run = here;
                run_start = col;
            }
        }

        // Glyphs, one cell at a time so nothing can drift out of its column.
        for col in 0..cols {
            let Some(c) = screen.cell(row, col) else {
                continue;
            };
            if c.is_wide_continuation() || !c.has_contents() {
                continue;
            }
            let text = c.contents();
            let blank = text.chars().all(char::is_whitespace);
            if blank && !c.underline() {
                continue;
            }
            let (fg, _) = cell_colors(c, st);
            let x = origin.x + f32::from(col) * cell.x;
            let single = {
                let mut it = text.chars();
                match (it.next(), it.next()) {
                    (Some(ch), None) => Some(ch),
                    _ => None,
                }
            };
            if !blank {
                if let Some(dots) = single.and_then(braille_dots) {
                    paint_braille(&painter, egui::pos2(x, y), cell, dots, fg, pixel);
                } else {
                    let bold = c.bold() && !single.is_some_and(is_graphic);
                    painter.text(
                        egui::pos2(x, y),
                        Align2::LEFT_TOP,
                        text,
                        if bold { strong.clone() } else { normal.clone() },
                        fg,
                    );
                }
            }
            if c.underline() {
                let width = if c.is_wide() { cell.x * 2.0 } else { cell.x };
                painter.hline(x..=(x + width), y + cell.y - 1.0, Stroke::new(1.0, fg));
            }
        }
    }

    if !screen.hide_cursor() {
        let (crow, ccol) = screen.cursor_position();
        if crow < rows && ccol < cols {
            painter.rect_filled(
                Rect::from_min_size(
                    egui::pos2(
                        origin.x + f32::from(ccol) * cell.x,
                        origin.y + f32::from(crow) * cell.y,
                    ),
                    cell,
                ),
                0.0,
                st.fg.gamma_multiply(0.5),
            );
        }
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU16;

    const STYLE: TermStyle = TermStyle {
        fg: Color32::from_rgb(200, 200, 200),
        bg: Color32::from_rgb(10, 10, 10),
        font_size: 13.0,
    };

    /// The colours of the first cell after printing `text`.
    fn first_cell_colors(text: &str) -> (Color32, Color32) {
        let n = |v| NonZeroU16::new(v).unwrap();
        let mut parser = vt100::Parser::new(n(2), n(10), 0);
        parser.process(text.as_bytes());
        cell_colors(parser.screen().cell(0, 0).unwrap(), &STYLE)
    }

    #[test]
    fn braille_cells_carry_their_dots_in_the_low_byte() {
        assert_eq!(braille_dots('\u{2800}'), Some(0));
        assert_eq!(braille_dots('\u{2801}'), Some(1));
        assert_eq!(braille_dots('\u{28FF}'), Some(0xFF));
        assert_eq!(braille_dots('\u{27FF}'), None);
        assert_eq!(braille_dots('\u{2900}'), None);
        assert_eq!(braille_dots('a'), None);
    }

    #[test]
    fn box_drawing_blocks_and_braille_are_graphic() {
        for c in ['─', '│', '┼', '█', '▁', '■', '⣿'] {
            assert!(is_graphic(c), "{c}");
        }
        for c in ['a', '%', '\u{24FF}', '\u{2600}'] {
            assert!(!is_graphic(c), "{c}");
        }
    }

    #[test]
    fn the_256_colour_palette_has_its_cube_and_grey_ramp() {
        for i in 0..16 {
            assert_eq!(indexed(i), ANSI16[usize::from(i)]);
        }
        assert_eq!(indexed(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(indexed(196), Color32::from_rgb(255, 0, 0));
        assert_eq!(indexed(21), Color32::from_rgb(0, 0, 255));
        assert_eq!(indexed(67), Color32::from_rgb(95, 135, 175));
        assert_eq!(indexed(231), Color32::from_rgb(255, 255, 255));
        assert_eq!(indexed(232), Color32::from_gray(8));
        assert_eq!(indexed(255), Color32::from_gray(238));
    }

    #[test]
    fn bold_brightens_only_the_first_eight_colours() {
        let d = Color32::RED;
        assert_eq!(resolve(vt100::Color::Default, d, true), d);
        assert_eq!(resolve(vt100::Color::Idx(1), d, true), ANSI16[9]);
        assert_eq!(resolve(vt100::Color::Idx(1), d, false), ANSI16[1]);
        assert_eq!(resolve(vt100::Color::Idx(9), d, true), ANSI16[9]);
        assert_eq!(resolve(vt100::Color::Idx(100), d, true), indexed(100));
        assert_eq!(
            resolve(vt100::Color::Rgb(1, 2, 3), d, true),
            Color32::from_rgb(1, 2, 3)
        );
    }

    #[test]
    fn plain_cells_use_the_default_colours() {
        assert_eq!(first_cell_colors("x"), (STYLE.fg, STYLE.bg));
    }

    #[test]
    fn inverse_cells_swap_foreground_and_background() {
        assert_eq!(first_cell_colors("\x1b[7mx"), (STYLE.bg, STYLE.fg));
        assert_eq!(first_cell_colors("\x1b[7;31;44mx"), (ANSI16[4], ANSI16[1]));
    }

    #[test]
    fn bold_brightens_the_foreground_but_not_the_background() {
        assert_eq!(first_cell_colors("\x1b[1;31;41mx"), (ANSI16[9], ANSI16[1]));
    }

    #[test]
    fn dim_cells_darken_the_foreground() {
        assert_eq!(
            first_cell_colors("\x1b[2;38;2;100;200;50mx"),
            (Color32::from_rgb(60, 120, 30), STYLE.bg)
        );
    }
}
