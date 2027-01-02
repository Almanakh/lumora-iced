use crate::core::alignment;
use crate::core::text::{Alignment, Shaping};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Transformation};
use crate::graphics::text::cache::{self, Cache};
use crate::graphics::text::editor;
use crate::graphics::text::font_system;
use crate::graphics::text::paragraph;

use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::hash_map;

#[derive(Debug)]
pub struct Pipeline {
    glyph_cache: GlyphCache,
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Pipeline {
            glyph_cache: GlyphCache::new(),
            cache: RefCell::new(Cache::new()),
        }
    }

    // TODO: Shared engine
    #[allow(dead_code)]
    pub fn load_font(&mut self, bytes: Cow<'static, [u8]>) {
        font_system()
            .write()
            .expect("Write font system")
            .load_font(bytes);

        self.cache = RefCell::new(Cache::new());
    }

    pub fn draw_paragraph(
        &mut self,
        paragraph: &paragraph::Weak,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        seen: Rectangle,
        transformation: Transformation,
    ) {
        let Some(paragraph) = paragraph.upgrade() else {
            return;
        };

        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            paragraph.buffer(),
            paragraph.shifts(),
            position,
            color,
            pixels,
            clip_mask,
            seen,
            transformation,
        );
    }

    pub fn draw_editor(
        &mut self,
        editor: &editor::Weak,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        seen: Rectangle,
        transformation: Transformation,
    ) {
        let Some(editor) = editor.upgrade() else {
            return;
        };

        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            editor.buffer(),
            &[],
            position,
            color,
            pixels,
            clip_mask,
            seen,
            transformation,
        );
    }

    pub fn draw_cached(
        &mut self,
        content: &str,
        bounds: Rectangle,
        color: Color,
        size: Pixels,
        line_height: Pixels,
        font: Font,
        align_x: Alignment,
        align_y: alignment::Vertical,
        shaping: Shaping,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        seen: Rectangle,
        transformation: Transformation,
    ) {
        let line_height = f32::from(line_height);

        let mut font_system = font_system().write().expect("Write font system");
        let font_system = font_system.raw();

        let key = cache::Key {
            bounds: bounds.size(),
            content,
            font,
            size: size.into(),
            line_height,
            shaping,
            align_x,
        };

        let (_, entry) = self.cache.get_mut().allocate(font_system, key);

        let width = entry.min_bounds.width;
        let height = entry.min_bounds.height;

        let x = match align_x {
            Alignment::Default | Alignment::Left | Alignment::Justified => {
                bounds.x
            }
            Alignment::Center => bounds.x - width / 2.0,
            Alignment::Right => bounds.x - width,
        };

        let y = match align_y {
            alignment::Vertical::Top => bounds.y,
            alignment::Vertical::Center => bounds.y - height / 2.0,
            alignment::Vertical::Bottom => bounds.y - height,
        };

        draw(
            font_system,
            &mut self.glyph_cache,
            &entry.buffer,
            &[],
            Point::new(x, y),
            color,
            pixels,
            clip_mask,
            seen,
            transformation,
        );
    }

    pub fn draw_raw(
        &mut self,
        buffer: &cosmic_text::Buffer,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        seen: Rectangle,
        transformation: Transformation,
    ) {
        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            buffer,
            &[],
            position,
            color,
            pixels,
            clip_mask,
            seen,
            transformation,
        );
    }

    pub fn trim_cache(&mut self) {
        self.cache.get_mut().trim();
        self.glyph_cache.trim();
    }
}

/// Draws the letters of `buffer`. `seen` is the part of the screen where they
/// may show, in pixels: the rest is cut by `clip_mask`.
fn draw(
    font_system: &mut cosmic_text::FontSystem,
    glyph_cache: &mut GlyphCache,
    buffer: &cosmic_text::Buffer,
    shifts: &[f32],
    position: Point,
    color: Color,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: Option<&tiny_skia::Mask>,
    seen: Rectangle,
    transformation: Transformation,
) {
    let position = position * transformation;
    let scale_factor = transformation.scale_factor();

    // How far a letter may lean out of its line
    let raised = shifts.iter().fold(0.0, |most: f32, by| most.max(by.abs()));
    let reach = (2.0 * buffer.metrics().font_size + raised) * scale_factor;

    let mut swash = cosmic_text::SwashCache::new();

    for run in buffer.layout_runs() {
        let top = position.y + run.line_top * scale_factor;
        let bottom = top + run.line_height * scale_factor;

        if bottom + reach < seen.y {
            continue;
        }

        if top - reach > seen.y + seen.height {
            break;
        }

        for glyph in run.glyphs {
            let up = paragraph::shift(shifts, glyph) * scale_factor;
            let top = paragraph::whole_top(position.y - up);
            let physical_glyph =
                glyph.physical((position.x, top), scale_factor);

            if let Some((buffer, placement)) = glyph_cache.allocate(
                physical_glyph.cache_key,
                glyph.color_opt.map(from_color).unwrap_or(color),
                font_system,
                &mut swash,
            ) {
                let pixmap = tiny_skia::PixmapRef::from_bytes(
                    buffer,
                    placement.width,
                    placement.height,
                )
                .expect("Create glyph pixel map");

                let opacity = color.a
                    * glyph
                        .color_opt
                        .map(|c| c.a() as f32 / 255.0)
                        .unwrap_or(1.0);

                lay(
                    pixels,
                    pixmap,
                    physical_glyph.x + placement.left,
                    physical_glyph.y - placement.top
                        + (run.line_y * scale_factor).round() as i32,
                    opacity,
                    clip_mask,
                );
            }
        }
    }
}

/// Lays the picture of a letter over `pixels`.
///
/// It is `PixmapMut::draw_pixmap` for this one case, to the last bit: the same
/// sums in the same order. That one builds a chain of steps for every picture
/// and samples it as if it was turned, and a letter is small.
fn lay(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    letter: tiny_skia::PixmapRef<'_>,
    x: i32,
    y: i32,
    opacity: f32,
    clip_mask: Option<&tiny_skia::Mask>,
) {
    const PIXEL: usize = 4;
    const UNIT: f32 = 1.0 / 255.0;

    // From where to where the letter is on the screen, along one side
    let visible = |at: i32, length: u32, limit: u32| {
        let start = i64::from(at).clamp(0, i64::from(limit));
        let end =
            (i64::from(at) + i64::from(length)).clamp(0, i64::from(limit));

        (start < end).then_some((
            start as usize..end as usize,
            (start - i64::from(at)) as usize,
        ))
    };

    let width = pixels.width() as usize;

    let (Some((columns, skipped_columns)), Some((rows, skipped_rows))) = (
        visible(x, letter.width(), pixels.width()),
        visible(y, letter.height(), pixels.height()),
    ) else {
        return;
    };

    // Same as the clamp of `tiny_skia::Pattern`
    let opacity = opacity.clamp(0.0, 1.0);
    let pixels = pixels.data_mut();

    for (row, letter_row) in rows.zip(skipped_rows..) {
        let ground = &mut pixels[(row * width + columns.start) * PIXEL..]
            [..columns.len() * PIXEL];
        let ink = &letter.data()[(letter_row * letter.width() as usize
            + skipped_columns)
            * PIXEL..][..columns.len() * PIXEL];
        let cover = clip_mask.map(|mask| {
            &mask.data()[row * mask.width() as usize + columns.start..]
                [..columns.len()]
        });

        let pairs = ground
            .chunks_exact_mut(PIXEL)
            .zip(ink.chunks_exact(PIXEL))
            .enumerate();

        for (column, (ground, ink)) in pairs {
            let cover = cover.map_or(u8::MAX, |cover| cover[column]);

            if ink[3] == 0 || cover == 0 {
                continue;
            }

            if opacity == 1.0 && cover == u8::MAX {
                // In whole numbers it is the same: a sum of 255ths is never
                // halfway between two of them
                let rest = u32::from(u8::MAX - ink[3]);

                for (ground, ink) in ground.iter_mut().zip(ink) {
                    let under = (u32::from(*ground) * rest + 127) / 255;
                    *ground = (u32::from(*ink) + under).min(255) as u8;
                }
            } else {
                let cover = f32::from(cover) / 255.0;
                let shade = |ink: u8| f32::from(ink) * UNIT * opacity * cover;
                let rest = 1.0 - shade(ink[3]);

                for (ground, ink) in ground.iter_mut().zip(ink) {
                    let sum = f32::from(*ground) * UNIT * rest + shade(*ink);
                    *ground =
                        (sum.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
                }
            }
        }
    }
}

fn from_color(color: cosmic_text::Color) -> Color {
    let [r, g, b, a] = color.as_rgba();

    Color::from_rgba8(r, g, b, a as f32 / 255.0)
}

#[derive(Debug, Clone, Default)]
struct GlyphCache {
    entries: FxHashMap<
        (cosmic_text::CacheKey, [u8; 3]),
        (Vec<u32>, cosmic_text::Placement),
    >,
    recently_used: FxHashSet<(cosmic_text::CacheKey, [u8; 3])>,
    trim_count: usize,
}

impl GlyphCache {
    const TRIM_INTERVAL: usize = 300;
    const CAPACITY_LIMIT: usize = 16 * 1024;

    fn new() -> Self {
        GlyphCache::default()
    }

    fn allocate(
        &mut self,
        cache_key: cosmic_text::CacheKey,
        color: Color,
        font_system: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> Option<(&[u8], cosmic_text::Placement)> {
        let [r, g, b, _a] = color.into_rgba8();
        let key = (cache_key, [r, g, b]);

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(key) {
            // TODO: Outline support
            let image = swash.get_image_uncached(font_system, cache_key)?;

            let glyph_size = image.placement.width as usize
                * image.placement.height as usize;

            // A space has no picture, and that is remembered as well: to look
            // for it again takes as long as to draw a letter
            let mut buffer = vec![0u32; glyph_size];

            match image.content {
                cosmic_text::SwashContent::Mask => {
                    let mut i = 0;
                    // Lumora: coverage corrected by the text colour.
                    let correct = if CORRECT.with(std::cell::Cell::get) {
                        correcting_table(r, g, b)
                    } else {
                        std::array::from_fn(|i| i as u8)
                    };

                    // TODO: Blend alpha

                    for _y in 0..image.placement.height {
                        for _x in 0..image.placement.width {
                            buffer[i] = bytemuck::cast(
                                tiny_skia::ColorU8::from_rgba(
                                    b,
                                    g,
                                    r,
                                    correct[usize::from(image.data[i])],
                                )
                                .premultiply(),
                            );

                            i += 1;
                        }
                    }
                }
                cosmic_text::SwashContent::Color => {
                    let mut i = 0;

                    for _y in 0..image.placement.height {
                        for _x in 0..image.placement.width {
                            // TODO: Blend alpha
                            buffer[i >> 2] = bytemuck::cast(
                                tiny_skia::ColorU8::from_rgba(
                                    image.data[i + 2],
                                    image.data[i + 1],
                                    image.data[i],
                                    image.data[i + 3],
                                )
                                .premultiply(),
                            );

                            i += 4;
                        }
                    }
                }
                cosmic_text::SwashContent::SubpixelMask => {
                    // TODO
                }
            }

            let _ = entry.insert((buffer, image.placement));
        }

        let _ = self.recently_used.insert(key);

        self.entries
            .get(&key)
            .filter(|(buffer, _)| !buffer.is_empty())
            .map(|(buffer, placement)| {
                (bytemuck::cast_slice(buffer.as_slice()), *placement)
            })
    }

    pub fn trim(&mut self) {
        if self.trim_count > Self::TRIM_INTERVAL
            || self.recently_used.len() >= Self::CAPACITY_LIMIT
        {
            self.entries
                .retain(|key, _| self.recently_used.contains(key));

            self.recently_used.clear();

            self.entries.shrink_to(Self::CAPACITY_LIMIT);
            self.recently_used.shrink_to(Self::CAPACITY_LIMIT);

            self.trim_count = 0;
        } else {
            self.trim_count += 1;
        }
    }
}

// Lumora: glyph coverage corrected by the text colour, as Skia does
// (`SkTMaskGamma_build_correcting_lut`), so words weigh what they weigh in a browser. The ground
// is guessed as the inverse of the text's luminance; the coverage gets contrast, then is
// corrected so a blend in sRGB values looks like a blend in linear light. Light words on a dark
// ground gain coverage, dark words on a light one lose a little. The same numbers and formula
// are in `cryoglyph/src/shader.wgsl` (the graphics card), and the two must match.
// Colours are sRGB values (iced's `web-colors`).
const PREBLEND_GAMMA: f32 = 2.2;
const PREBLEND_CONTRAST: f32 = 1.0;

thread_local! {
    static CORRECT: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Draws on this thread leave out every text while `hidden` is on. Only
/// for a test that reads the ground under the words of a frame it already laid out: the same
/// layers, letters off.
pub fn set_text_hidden(hidden: bool) {
    HIDDEN.with(|cell| cell.set(hidden));
}

pub(crate) fn hidden() -> bool {
    HIDDEN.with(std::cell::Cell::get)
}

/// Turns the correction off and on for renderers made on this thread
/// after the call. Only for a test that measures the colour of the ink under letters, not their
/// weight: with the coverage as is, white and black ink give it exactly.
pub fn set_coverage_correction(on: bool) {
    CORRECT.with(|correct| correct.set(on));
}

fn correcting_table(r: u8, g: u8, b: u8) -> [u8; 256] {
    let linear = |x: f32| x.powf(PREBLEND_GAMMA);
    let encoded = |x: f32| x.powf(1.0 / PREBLEND_GAMMA);
    let luminance = 0.2126 * linear(f32::from(r) / 255.0)
        + 0.7152 * linear(f32::from(g) / 255.0)
        + 0.0722 * linear(f32::from(b) / 255.0);
    let src = encoded(luminance);
    let dst = 1.0 - src;
    let linear_dst = linear(dst);
    // Contrast tapers off to nothing as the text becomes white.
    let contrast = PREBLEND_CONTRAST * linear_dst;
    let mut table = [0u8; 256];
    for (i, out) in table.iter_mut().enumerate() {
        let raw = i as f32 / 255.0;
        let coverage = raw + (1.0 - raw) * contrast * raw;
        let corrected = if (src - dst).abs() < 1.0 / 256.0 {
            // Text as bright as its guessed ground: no blend to correct.
            coverage
        } else {
            let wanted = luminance * coverage + (1.0 - coverage) * linear_dst;
            (encoded(wanted) - dst) / (src - dst)
        };
        *out = (255.0 * corrected.clamp(0.0, 1.0)).round() as u8;
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random and are the same every time.
    struct Dice(u32);

    impl Dice {
        fn roll(&mut self) -> u8 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 >> 11) as u8
        }

        fn picture(&mut self, width: u32, height: u32) -> tiny_skia::Pixmap {
            let pixels = (0..width * height)
                .flat_map(|_| {
                    // Fully seen and not seen at all are the most frequent
                    let alpha = match self.roll() % 4 {
                        0 => 0,
                        1 => 255,
                        _ => self.roll(),
                    };
                    let color = tiny_skia::ColorU8::from_rgba(
                        self.roll(),
                        self.roll(),
                        self.roll(),
                        alpha,
                    )
                    .premultiply();

                    [color.red(), color.green(), color.blue(), color.alpha()]
                })
                .collect();

            tiny_skia::Pixmap::from_vec(
                pixels,
                tiny_skia::IntSize::from_wh(width, height).unwrap(),
            )
            .unwrap()
        }
    }

    #[test]
    fn a_letter_is_laid_as_tiny_skia_lays_a_picture() {
        let mut dice = Dice(2_161);
        let ground = dice.picture(97, 61);
        let letter = dice.picture(31, 23);

        let mut mask = tiny_skia::Mask::new(97, 61).unwrap();
        for cover in mask.data_mut() {
            *cover = match dice.roll() % 3 {
                0 => 0,
                1 => 255,
                _ => dice.roll(),
            };
        }

        for clip_mask in [None, Some(&mask)] {
            for opacity in [1.0, 0.999, 0.5, 0.31, 0.004, 0.0] {
                // In the middle, over every edge, and out of the picture
                for (x, y) in
                    [(20, 15), (-9, -7), (80, 50), (-9, 50), (97, 3), (5, -40)]
                {
                    let mut expected = ground.clone();
                    expected.draw_pixmap(
                        x,
                        y,
                        letter.as_ref(),
                        &tiny_skia::PixmapPaint {
                            opacity,
                            ..tiny_skia::PixmapPaint::default()
                        },
                        tiny_skia::Transform::identity(),
                        clip_mask,
                    );

                    let mut laid = ground.clone();
                    lay(
                        &mut laid.as_mut(),
                        letter.as_ref(),
                        x,
                        y,
                        opacity,
                        clip_mask,
                    );

                    // A picture that begins before the screen is drawn one
                    // pixel too wide by tiny-skia: that is not taken over
                    let is_letter = |n: usize| {
                        let (column, row) = (n as i32 % 97, n as i32 / 97);

                        (x..x + 31).contains(&column)
                            && (y..y + 23).contains(&row)
                    };

                    let is_same = laid
                        .pixels()
                        .iter()
                        .zip(expected.pixels())
                        .zip(ground.pixels())
                        .enumerate()
                        .all(|(n, ((laid, expected), ground))| {
                            laid == if is_letter(n) { expected } else { ground }
                        });

                    assert!(
                        is_same,
                        "at {x}, {y} with opacity {opacity}, mask: {}",
                        clip_mask.is_some()
                    );
                }
            }
        }
    }
}
