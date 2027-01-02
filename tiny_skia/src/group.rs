//! A part of the window drawn on its own and laid as one picture: paler, blurred,
//! recolored, cut by round corners, turned. `iced_wgpu` does the same with the same numbers, in
//! `wgpu/src/group.rs`: a change here is a change there.
use crate::core::renderer::{Blend, Filter, Group};
use crate::core::{Affine, Point, Rectangle, border};
use crate::graphics::blur::Plan;

use std::ops::Range;

/// Blue, green, red, alpha: the order of the channels in a window. The colors carry their alpha.
type Pixel = [f32; 4];

const CLEAR: Pixel = [0.0; 4];

/// A finished picture, or a small copy of it after a blur.
pub struct Picture {
    pixels: Pixels,
    width: usize,
    height: usize,
    /// The corner of the picture on the screen.
    origin: Point,
    /// The side of its pixel on the screen.
    step: f32,
    /// Past the edge: the pixels of the edge, or nothing.
    held: bool,
}

/// A picture that nothing is done to stays as it was drawn. As numbers with a point
/// it is four times larger, and it took more time to get the memory than to count.
enum Pixels {
    Drawn(Vec<u8>),
    Counted(Vec<Pixel>),
}

/// A part of a picture that is there already.
#[derive(Clone, Copy)]
struct View<'a> {
    data: &'a [u8],
    /// How many bytes are between two rows.
    stride: usize,
    width: usize,
    height: usize,
}

impl<'a> View<'a> {
    fn new(pixmap: tiny_skia::PixmapRef<'a>, place: Rectangle) -> Self {
        let [x, y, width, height] =
            [place.x, place.y, place.width, place.height].map(|n| n as usize);
        let stride = pixmap.width() as usize * 4;

        Self {
            data: &pixmap.data()[y * stride + x * 4..],
            stride,
            width,
            height,
        }
    }

    fn row(&self, y: usize) -> &'a [[u8; 4]] {
        self.data[y * self.stride..][..self.width * 4].as_chunks().0
    }
}

impl Picture {
    /// The picture a group was drawn to, after `filter`; `origin` is its corner on the screen.
    pub fn content(
        pixmap: tiny_skia::Pixmap,
        origin: Point,
        filter: &Filter,
    ) -> Self {
        let (width, height) =
            (pixmap.width() as usize, pixmap.height() as usize);

        if Plan::new(filter.blur).is_none() && !filter.recolors() {
            return Self {
                pixels: Pixels::Drawn(pixmap.take()),
                width,
                height,
                origin,
                step: 1.0,
                held: false,
            };
        }

        let whole = Rectangle {
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
        };

        Self::filtered(View::new(pixmap.as_ref(), whole), origin, false, filter)
    }

    /// What is on the screen already under `glass`, in whole pixels, after `filter`: as much of it as is
    /// needed for what is seen in `place`. Past the edge of the glass its pixels go on, as in a browser: a
    /// light beside it does not come in.
    pub fn backdrop(
        pixmap: tiny_skia::PixmapRef<'_>,
        glass: Rectangle,
        place: Rectangle,
        filter: &Filter,
    ) -> Option<Self> {
        let screen = Rectangle {
            x: 0.0,
            y: 0.0,
            width: pixmap.width() as f32,
            height: pixmap.height() as f32,
        };
        let glass = crate::whole_pixels(glass).intersection(&screen)?;

        // Lumora: a piece of the glass that is painted again does not count all of it. The
        // small copy of a blur has its pixels where that of the whole glass has them, or the piece would
        // be seen on it.
        let step = Plan::new(filter.blur).map_or(1, |plan| plan.step()) as f32;
        let needed = place.expand(filter.reach() + 2.0 * step);
        let back = |from: f32, to: f32| ((to - from) / step).floor() * step;
        let (x, y) = (back(glass.x, needed.x), back(glass.y, needed.y));
        let place = crate::whole_pixels(Rectangle {
            x: glass.x + x,
            y: glass.y + y,
            width: needed.x + needed.width - (glass.x + x),
            height: needed.y + needed.height - (glass.y + y),
        })
        .intersection(&glass)?;

        Some(Self::filtered(
            View::new(pixmap, place),
            place.position(),
            true,
            filter,
        ))
    }

    fn filtered(
        from: View<'_>,
        origin: Point,
        held: bool,
        filter: &Filter,
    ) -> Self {
        let plan = Plan::new(filter.blur);
        let step = plan.map_or(1, |plan| plan.step()) as usize;
        let room = match plan {
            // One more: the last pixel is the clear one the edge is drawn to.
            Some(plan) if !held => plan.radius() as usize + 1,
            _ => 0,
        };

        let (mut pixels, width) = halved(from, step, room, held);
        if let Some(plan) = plan {
            blur(&mut pixels, width, plan, held);
        }
        if filter.recolors() {
            for pixel in &mut pixels {
                *pixel = recolored(*pixel, &filter.color);
            }
        }

        let past = (room * step) as f32;

        Self {
            height: pixels.len() / width,
            pixels: Pixels::Counted(pixels),
            width,
            origin: Point::new(origin.x - past, origin.y - past),
            step: step as f32,
            held,
        }
    }

    /// Adds `weight` of a row of the picture to `line`, from its pixel `first` on; past the edge of the
    /// picture it is the row of the edge, or nothing.
    fn add_row(&self, line: &mut [Pixel], y: isize, first: isize, weight: f32) {
        let last = self.height as isize - 1;
        let y = if self.held { y.clamp(0, last) } else { y };
        if !(0..=last).contains(&y) {
            return;
        }

        let y = y as usize * self.width;
        match &self.pixels {
            Pixels::Drawn(bytes) => {
                let row = bytes[y * 4..][..self.width * 4].as_chunks().0;
                self.add_to(line, row, first, weight);
            }
            Pixels::Counted(pixels) => {
                self.add_to(line, &pixels[y..][..self.width], first, weight);
            }
        }
    }

    fn add_to<T: Copy>(
        &self,
        line: &mut [Pixel],
        row: &[[T; 4]],
        first: isize,
        weight: f32,
    ) where
        f32: From<T>,
    {
        let place = |column: isize| {
            (column - first).clamp(0, line.len() as isize) as usize
        };
        let (start, end) = (place(0), place(row.len() as isize));

        if self.held {
            for pixel in &mut line[..start] {
                add(pixel, &row[0], weight);
            }
            for pixel in &mut line[end..] {
                add(pixel, &row[row.len() - 1], weight);
            }
        }
        if start < end {
            add_all(
                &mut line[start..end],
                &row[first.max(0) as usize..],
                weight,
            );
        }
    }

    #[inline]
    fn at(&self, x: isize, y: isize) -> Pixel {
        let (width, height) = (self.width as isize, self.height as isize);
        let (x, y) = if self.held {
            (x.clamp(0, width - 1), y.clamp(0, height - 1))
        } else if (0..width).contains(&x) && (0..height).contains(&y) {
            (x, y)
        } else {
            return CLEAR;
        };

        let at = y as usize * self.width + x as usize;
        match &self.pixels {
            Pixels::Drawn(bytes) => bytes.as_chunks().0[at].map(f32::from),
            Pixels::Counted(pixels) => pixels[at],
        }
    }

    /// The color at a point of the screen, on a straight line between the pixels around it.
    #[inline]
    fn color(&self, point: Point) -> Pixel {
        let x = (point.x - self.origin.x) / self.step - 0.5;
        let y = (point.y - self.origin.y) / self.step - 0.5;
        let (left, top) = (x.floor(), y.floor());
        let (right, down) = (x - left, y - top);
        let (left, top) = (left as isize, top as isize);

        if right < 1e-4 && down < 1e-4 {
            return self.at(left, top);
        }

        let mix = |a: Pixel, b: Pixel, share: f32| -> Pixel {
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * share)
        };

        mix(
            mix(self.at(left, top), self.at(left + 1, top), right),
            mix(self.at(left, top + 1), self.at(left + 1, top + 1), right),
            down,
        )
    }
}

impl Picture {
    /// [`color`](Self::color) of a whole row of the screen, from the middle of its
    /// first pixel on. `rows` is room to count in.
    fn colors(&self, from: Point, line: &mut [Pixel], rows: &mut Vec<Pixel>) {
        if line.is_empty() {
            return;
        }

        let along = |x: f32| (from.x + x - self.origin.x) / self.step - 0.5;
        let y = (from.y - self.origin.y) / self.step - 0.5;
        let (first, top) = (along(0.0).floor(), y.floor());
        let count = along(line.len() as f32 - 1.0).floor() - first + 2.0;
        let down = y - top;

        // The two rows of the picture the pixels lie between, as one
        rows.clear();
        rows.resize(count as usize, CLEAR);
        for (row, share) in [(top, 1.0 - down), (top + 1.0, down)] {
            if share > 1e-4 {
                self.add_row(rows, row as isize, first as isize, share);
            }
        }

        let share = along(0.0) - first;
        if self.step > 1.0 {
            for (x, color) in line.iter_mut().enumerate() {
                let x = along(x as f32) - first;
                let left = (x as usize).min(rows.len() - 2);
                let share = x - left as f32;
                let (left, right) = (rows[left], rows[left + 1]);

                *color = std::array::from_fn(|i| {
                    left[i] + (right[i] - left[i]) * share
                });
            }
        } else if share < 1e-4 {
            line.copy_from_slice(&rows[..line.len()]);
        } else {
            line.fill(CLEAR);
            add_all(line, rows, 1.0 - share);
            add_all(line, &rows[1..], share);
        }
    }
}

/// The small copy of a picture, a pixel for every `step` × `step` of it, and `room` clear ones around for
/// what a blur spreads; and how wide it is.
fn halved(
    from: View<'_>,
    step: usize,
    room: usize,
    held: bool,
) -> (Vec<Pixel>, usize) {
    let across = from.width.div_ceil(step);
    let down = from.height.div_ceil(step);
    let width = across + room * 2;

    let mut pixels = vec![CLEAR; width * (down + room * 2)];
    let mut sums = vec![[0_u32; 4]; across];
    let share = 1.0 / (step * step) as f32;

    for (y, line) in pixels
        .chunks_exact_mut(width)
        .skip(room)
        .take(down)
        .enumerate()
    {
        let line = &mut line[room..][..across];

        if step == 1 {
            for (pixel, from) in line.iter_mut().zip(from.row(y)) {
                *pixel = from.map(f32::from);
            }
            continue;
        }

        sums.fill([0; 4]);
        for y in y * step..(y + 1) * step {
            // The last row and the last column may go over the edge.
            let y = if held { y.min(from.height - 1) } else { y };
            if y >= from.height {
                continue;
            }

            let blocks = from.row(y).chunks(step);
            for (sum, block) in sums.iter_mut().zip(blocks) {
                for pixel in block {
                    for (sum, channel) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(*channel);
                    }
                }
                if held && block.len() < step {
                    let past = (step - block.len()) as u32;
                    let last = block[block.len() - 1];
                    for (sum, channel) in sum.iter_mut().zip(last) {
                        *sum += u32::from(channel) * past;
                    }
                }
            }
        }

        for (pixel, sum) in line.iter_mut().zip(&sums) {
            *pixel = sum.map(|sum| sum as f32 * share);
        }
    }

    (pixels, width)
}

/// Blurs a picture along its rows, then along its columns, in its place.
///
/// Every weight goes over a whole row, and not every pixel over all the weights. The
/// sum is the same, and a processor counts four numbers of it at once.
fn blur(pixels: &mut [Pixel], width: usize, plan: Plan, held: bool) {
    let radius = plan.radius() as usize;
    let mut weights: Vec<f32> =
        (0..=plan.radius()).map(|at| plan.weight(at)).collect();
    let whole = weights[0] + 2.0 * weights[1..].iter().sum::<f32>();
    for weight in &mut weights {
        *weight /= whole;
    }

    // A row with what is past its ends
    let mut row = vec![CLEAR; width + radius * 2];
    for line in pixels.chunks_exact_mut(width) {
        if held {
            row[..radius].fill(line[0]);
            row[radius + width..].fill(line[width - 1]);
        }
        row[radius..][..width].copy_from_slice(line);

        scale(line, weights[0]);
        for (at, weight) in weights.iter().enumerate().skip(1) {
            add_both(line, &row[radius - at..], &row[radius + at..], *weight);
        }
    }

    // The last rows as they were: the sum is written over them
    let height = pixels.len() / width;
    let count = radius + 1;
    let mut kept = vec![CLEAR; width * count];
    for y in 0..height {
        let (done, rest) = pixels.split_at_mut((y + 1) * width);
        let line = &mut done[y * width..];
        kept[y % count * width..][..width].copy_from_slice(line);

        let above = |at: usize| {
            let row = if held {
                Some(y.saturating_sub(at))
            } else {
                y.checked_sub(at)
            };
            row.map(|row| &kept[row % count * width..][..width])
        };
        let below = |at: usize| match (height - 1 - y, held) {
            (0, true) => Some(&kept[y % count * width..][..width]),
            (left, _) if at <= left => Some(&rest[(at - 1) * width..][..width]),
            (left, true) => Some(&rest[(left - 1) * width..][..width]),
            _ => None,
        };

        scale(line, weights[0]);
        for (at, weight) in weights.iter().enumerate().skip(1) {
            match (above(at), below(at)) {
                (Some(above), Some(below)) => {
                    add_both(line, above, below, *weight);
                }
                (Some(row), None) | (None, Some(row)) => {
                    add_all(line, row, *weight);
                }
                (None, None) => {}
            }
        }
    }
}

/// Adds `weight` of a pixel to another.
#[inline]
fn add<T: Copy>(sum: &mut Pixel, pixel: &[T; 4], weight: f32)
where
    f32: From<T>,
{
    for (sum, channel) in sum.iter_mut().zip(pixel) {
        *sum += f32::from(*channel) * weight;
    }
}

/// The same for every pixel of a row.
#[inline]
fn add_all<T: Copy>(line: &mut [Pixel], row: &[[T; 4]], weight: f32)
where
    f32: From<T>,
{
    let line = line.as_flattened_mut();

    for (sum, channel) in line.iter_mut().zip(row.as_flattened()) {
        *sum += f32::from(*channel) * weight;
    }
}

/// The same for two rows at once.
#[inline]
fn add_both(line: &mut [Pixel], one: &[Pixel], other: &[Pixel], weight: f32) {
    let line = line.as_flattened_mut();
    let (one, other) = (one.as_flattened(), other.as_flattened());

    for ((sum, one), other) in line.iter_mut().zip(one).zip(other) {
        *sum += (one + other) * weight;
    }
}

#[inline]
fn scale(line: &mut [Pixel], weight: f32) {
    for channel in line.as_flattened_mut() {
        *channel *= weight;
    }
}

/// Lays a group on the screen, in the whole pixels of `place`. `effect` is in pixels of the screen.
pub fn lay(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    place: Rectangle,
    effect: &Group,
    content: Option<&Picture>,
    backdrop: Option<&Picture>,
) {
    let Some(back) = effect.transform.inverse() else {
        return;
    };
    // How much finer the screen is than the picture: an edge is one pixel of the screen wide.
    let fine = (effect.transform.a * effect.transform.d
        - effect.transform.b * effect.transform.c)
        .abs()
        .sqrt();
    let boxed = effect.clip || backdrop.is_some();
    let opacity = effect.opacity.clamp(0.0, 1.0);
    // Most groups stand straight, and a row of the screen is a row of the picture then.
    let straight = Affine {
        x: 0.0,
        y: 0.0,
        ..effect.transform
    } == Affine::IDENTITY;

    let width = pixels.width() as usize;
    let [x, y, w, h] =
        [place.x, place.y, place.width, place.height].map(|n| n as usize);

    let mut over = vec![CLEAR; w];
    let mut glass = vec![CLEAR; w];
    let mut inside = vec![1.0; w];
    let mut room = Vec::new();

    for (row, line) in pixels
        .data_mut()
        .chunks_exact_mut(width * 4)
        .enumerate()
        .skip(y)
        .take(h)
    {
        let line = &mut line.as_chunks_mut::<4>().0[x..x + w];
        let start = Point::new(x as f32 + 0.5, row as f32 + 0.5);
        let place = |column: usize| {
            back.apply(Point::new(start.x + column as f32, start.y))
        };

        match content {
            Some(content) if straight => {
                content.colors(place(0), &mut over, &mut room);
            }
            Some(content) => {
                for (column, over) in over.iter_mut().enumerate() {
                    *over = content.color(place(column));
                }
            }
            None => over.fill(CLEAR),
        }

        if boxed {
            let share = |column: usize| {
                (0.5 - outside(place(column), effect) * fine).clamp(0.0, 1.0)
            };

            // Between the corners all the pixels of a row are as far from the edge
            let plain = if straight {
                between_corners(place(0).x, w, effect)
            } else {
                0..0
            };
            if !plain.is_empty() {
                let all = share(plain.start);
                inside[plain.clone()].fill(all);
            }
            for column in (0..plain.start).chain(plain.end..w) {
                inside[column] = share(column);
            }
        }

        if effect.clip {
            for (over, inside) in over.iter_mut().zip(&inside) {
                *over = over.map(|channel| channel * inside);
            }
        }

        if let Some(backdrop) = backdrop {
            backdrop.colors(start, &mut glass, &mut room);

            for ((over, glass), inside) in
                over.iter_mut().zip(&glass).zip(&inside)
            {
                let seen = (1.0 - over[3] / 255.0) * inside;
                add(over, glass, seen);
            }
        }

        match effect.blend {
            Blend::Normal => {}
            Blend::Mask => {
                for (under, over) in line.iter_mut().zip(&over) {
                    let seen = over[3] / 255.0 * opacity;
                    *under = under
                        .map(|under| (f32::from(under) * seen + 0.5) as u8);
                }
                continue;
            }
            Blend::PlusLighter => {
                for (under, over) in line.iter_mut().zip(&over) {
                    for (under, over) in under.iter_mut().zip(over) {
                        let sum = f32::from(*under) + over * opacity;
                        *under = (sum + 0.5) as u8;
                    }
                }
                continue;
            }
            // What is laid is the mixture then, as opaque as the picture is.
            blend => {
                for (under, over) in line.iter().zip(&mut over) {
                    *over = blended(blend, *over, under.map(f32::from));
                }
            }
        }

        for (under, over) in line.iter_mut().zip(&over) {
            let left = 1.0 - over[3] / 255.0 * opacity;
            for (under, over) in under.iter_mut().zip(over) {
                let sum = over * opacity + f32::from(*under) * left;
                *under = (sum + 0.5) as u8;
            }
        }
    }
}

/// The pixels of a row of `width` ones that have no round corner over or under them; `x` is the middle of
/// the first.
fn between_corners(x: f32, width: usize, effect: &Group) -> Range<usize> {
    let border::Radius {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    } = effect.radius;
    // One more: the edge itself is smoothed
    let left = effect.bounds.x + top_left.max(bottom_left) + 1.0;
    let right = effect.bounds.x + effect.bounds.width
        - top_right.max(bottom_right)
        - 1.0;
    let at = |place: f32| (place - x).ceil().clamp(0.0, width as f32) as usize;
    let (start, end) = (at(left), at(right));

    start..end.max(start)
}

/// How far a point is from the box with its round corners; less than nothing inside of it.
#[inline]
fn outside(point: Point, effect: &Group) -> f32 {
    let Rectangle { width, height, .. } = effect.bounds;
    let center = effect.bounds.center();
    let (x, y) = (point.x - center.x, point.y - center.y);
    let radius = match (x < 0.0, y < 0.0) {
        (true, true) => effect.radius.top_left,
        (false, true) => effect.radius.top_right,
        (false, false) => effect.radius.bottom_right,
        (true, false) => effect.radius.bottom_left,
    }
    .min(width / 2.0)
    .min(height / 2.0);
    let x = x.abs() - width / 2.0 + radius;
    let y = y.abs() - height / 2.0 + radius;

    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

fn recolored(pixel: Pixel, color: &[[f32; 4]; 3]) -> Pixel {
    let [blue, green, red, alpha] = pixel;
    let [r, g, b] = color.map(|[r, g, b, added]| {
        (r * red + g * green + b * blue + added * alpha).clamp(0.0, alpha)
    });

    [b, g, r, alpha]
}

/// The picture `over` after its colors were mixed with what is `under` it. It is as
/// opaque as it was, and where there is nothing under it, it keeps its colors.
fn blended(blend: Blend, over: Pixel, under: Pixel) -> Pixel {
    let (alpha, seen) = (over[3], under[3] / 255.0);
    if alpha <= 0.0 || seen <= 0.0 {
        return over;
    }

    // Red, green and blue from nothing to one, without their alpha
    let plain = |[blue, green, red, alpha]: Pixel| {
        [red, green, blue].map(|channel| (channel / alpha).min(1.0))
    };
    let (top, bottom) = (plain(over), plain(under));
    let each = |mix: fn(f32, f32) -> f32| {
        std::array::from_fn::<_, 3, _>(|i| mix(bottom[i], top[i]))
    };

    let mixed = match blend {
        Blend::Multiply => each(|under, over| under * over),
        Blend::Screen => each(screen),
        Blend::Overlay => each(|under, over| hard_light(over, under)),
        Blend::Darken => each(f32::min),
        Blend::Lighten => each(f32::max),
        Blend::ColorDodge => each(|under, over| {
            if under <= 0.0 {
                0.0
            } else if over >= 1.0 {
                1.0
            } else {
                (under / (1.0 - over)).min(1.0)
            }
        }),
        Blend::ColorBurn => each(|under, over| {
            if under >= 1.0 {
                1.0
            } else if over <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - under) / over).min(1.0)
            }
        }),
        Blend::HardLight => each(hard_light),
        Blend::SoftLight => each(|under, over| {
            if over <= 0.5 {
                under - (1.0 - 2.0 * over) * under * (1.0 - under)
            } else {
                let lit = if under <= 0.25 {
                    ((16.0 * under - 12.0) * under + 4.0) * under
                } else {
                    under.sqrt()
                };
                under + (2.0 * over - 1.0) * (lit - under)
            }
        }),
        Blend::Difference => each(|under, over| (under - over).abs()),
        Blend::Exclusion => {
            each(|under, over| under + over - 2.0 * under * over)
        }
        Blend::Hue => {
            with_light(with_saturation(top, saturation(bottom)), light(bottom))
        }
        Blend::Saturation => {
            with_light(with_saturation(bottom, saturation(top)), light(bottom))
        }
        Blend::Color => with_light(top, light(bottom)),
        Blend::Luminosity => with_light(bottom, light(top)),
        // No other is asked for
        _ => top,
    };

    let channel = |i: usize| {
        (top[i] * (1.0 - seen) + mixed[i] * seen).clamp(0.0, 1.0) * alpha
    };
    [channel(2), channel(1), channel(0), alpha]
}

fn screen(under: f32, over: f32) -> f32 {
    under + over - under * over
}

fn hard_light(under: f32, over: f32) -> f32 {
    if over <= 0.5 {
        under * 2.0 * over
    } else {
        screen(under, 2.0 * over - 1.0)
    }
}

fn light([red, green, blue]: [f32; 3]) -> f32 {
    0.3 * red + 0.59 * green + 0.11 * blue
}

fn saturation(color: [f32; 3]) -> f32 {
    let (least, most) = ends(color);
    most - least
}

fn ends([red, green, blue]: [f32; 3]) -> (f32, f32) {
    (red.min(green).min(blue), red.max(green).max(blue))
}

/// The color with another lightness, moved back into what can be shown.
fn with_light(color: [f32; 3], wanted: f32) -> [f32; 3] {
    let missing = wanted - light(color);
    let color = color.map(|channel| channel + missing);
    let (least, most) = ends(color);

    color.map(|channel| {
        let mut channel = channel;
        if least < 0.0 {
            channel = wanted + (channel - wanted) * wanted / (wanted - least);
        }
        if most > 1.0 {
            channel =
                wanted + (channel - wanted) * (1.0 - wanted) / (most - wanted);
        }
        channel
    })
}

fn with_saturation(color: [f32; 3], wanted: f32) -> [f32; 3] {
    let (least, most) = ends(color);
    if most <= least {
        return [0.0; 3];
    }

    color.map(|channel| (channel - least) * wanted / (most - least))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Size;

    /// Spots of colors with hard edges between them, different everywhere.
    fn spots(width: u32, height: u32) -> tiny_skia::Pixmap {
        let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
        let pixels = pixmap.data_mut().as_chunks_mut::<4>().0;
        for (at, pixel) in pixels.iter_mut().enumerate() {
            let (x, y) = (at as u32 % width, at as u32 / width);
            let spot = (x / 7 * 31 + y / 5 * 57) % 256;
            *pixel = [spot, (spot * 3) % 256, 255 - spot, 255].map(|n| n as u8);
        }
        pixmap
    }

    /// Every pixel over all the weights, as it is written in a book.
    fn slow(
        pixels: &[Pixel],
        width: usize,
        plan: Plan,
        held: bool,
    ) -> Vec<Pixel> {
        let reach = plan.radius() as isize;
        let whole: f32 = (-reach..=reach)
            .map(|at| plan.weight(at.unsigned_abs() as u32))
            .sum();
        let along = |pixels: &[Pixel], across: isize, down: isize| {
            let (w, h) = (width as isize, (pixels.len() / width) as isize);
            let at = |x: isize, y: isize| {
                let inside = (0..w).contains(&x) && (0..h).contains(&y);
                let (x, y) = (x.clamp(0, w - 1), y.clamp(0, h - 1));
                if inside || held {
                    pixels[(y * w + x) as usize]
                } else {
                    CLEAR
                }
            };
            let mut blurred = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    let mut sum = CLEAR;
                    for n in -reach..=reach {
                        let weight =
                            plan.weight(n.unsigned_abs() as u32) / whole;
                        add(
                            &mut sum,
                            &at(x + n * across, y + n * down),
                            weight,
                        );
                    }
                    blurred.push(sum);
                }
            }
            blurred
        };
        along(&along(pixels, 1, 0), 0, 1)
    }

    #[test]
    fn a_blur_by_rows_is_the_blur_by_pixels() {
        // Smaller than the reach of the blur too
        for (width, height) in [(1, 1), (1, 9), (9, 1), (3, 2), (40, 30)] {
            for radius in [1.0, 3.0, 12.0] {
                for held in [false, true] {
                    let plan = Plan::new(radius).unwrap();
                    let (sharp, _) = halved(
                        View::new(
                            spots(width, height).as_ref(),
                            Rectangle::with_size(Size::new(
                                width as f32,
                                height as f32,
                            )),
                        ),
                        1,
                        0,
                        held,
                    );
                    let width = width as usize;
                    let (mut fast, slow) =
                        (sharp.clone(), slow(&sharp, width, plan, held));
                    blur(&mut fast, width, plan, held);

                    let most = fast
                        .as_flattened()
                        .iter()
                        .zip(slow.as_flattened())
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0, f32::max);
                    assert!(
                        most < 0.01,
                        "{width} × {height}, {radius}, {held}: {most}"
                    );
                }
            }
        }
    }

    /// Glass half behind the edge of a list, or the window.
    #[test]
    fn a_piece_of_a_glass_is_as_in_the_whole_one() {
        let screen = spots(200, 160);
        let glass = Rectangle {
            x: 13.0,
            y: 9.0,
            width: 150.0,
            height: 120.0,
        };
        let laid = |place: Rectangle, filter: Filter| {
            let effect = Group {
                backdrop: filter,
                radius: 9.0.into(),
                ..Group::new(glass)
            };
            let under =
                Picture::backdrop(screen.as_ref(), glass, place, &filter);
            let mut laid = screen.clone();
            lay(&mut laid.as_mut(), place, &effect, None, under.as_ref());
            laid
        };

        for radius in [0.0, 2.0, 6.0, 12.0, 40.0] {
            let filter = Filter::NONE.blur(radius).brightness(0.9);
            let whole = laid(glass, filter);
            assert!(whole != screen, "{radius}: no glass");

            for (x, y, width, height) in
                [(60, 50, 31, 23), (13, 9, 20, 20), (140, 101, 23, 28)]
            {
                let piece = laid(
                    Rectangle {
                        x: x as f32,
                        y: y as f32,
                        width: width as f32,
                        height: height as f32,
                    },
                    filter,
                );
                for y in y..y + height {
                    for x in x..x + width {
                        assert_eq!(
                            piece.pixel(x, y),
                            whole.pixel(x, y),
                            "{radius} at {x}, {y}"
                        );
                    }
                }
            }
        }
    }
}
