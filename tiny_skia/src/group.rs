//! A part of the window drawn on its own and laid as one picture: paler, blurred,
//! recolored, cut by round corners, turned. `iced_wgpu` does the same with the same numbers, in
//! `wgpu/src/group.rs`: a change here is a change there.
use crate::core::renderer::{Filter, Group};
use crate::core::{Point, Rectangle};
use crate::graphics::blur::Plan;

/// Blue, green, red, alpha: the order of the channels in a window. The colors carry their alpha.
type Pixel = [f32; 4];

const CLEAR: Pixel = [0.0; 4];

/// A finished picture, or a small copy of it after a blur.
pub struct Picture {
    pixels: Vec<Pixel>,
    width: usize,
    height: usize,
    /// The corner of the picture on the screen.
    origin: Point,
    /// The side of its pixel on the screen.
    step: f32,
    /// Past the edge: the pixels of the edge, or nothing.
    held: bool,
}

impl Picture {
    /// The picture a group was drawn to; `origin` is its corner on the screen.
    pub fn content(pixmap: tiny_skia::PixmapRef<'_>, origin: Point) -> Self {
        Self::of(
            pixmap,
            Rectangle {
                x: 0.0,
                y: 0.0,
                width: pixmap.width() as f32,
                height: pixmap.height() as f32,
            },
            origin,
            false,
        )
    }

    /// What is on the screen already, in the whole pixels of `place`. Past its edge the same pixels
    /// go on, as in a browser: a light beside the glass does not come in.
    pub fn backdrop(
        pixmap: tiny_skia::PixmapRef<'_>,
        place: Rectangle,
    ) -> Option<Self> {
        let screen = Rectangle {
            x: 0.0,
            y: 0.0,
            width: pixmap.width() as f32,
            height: pixmap.height() as f32,
        };
        let place = crate::whole_pixels(place).intersection(&screen)?;

        Some(Self::of(pixmap, place, place.position(), true))
    }

    fn of(
        pixmap: tiny_skia::PixmapRef<'_>,
        place: Rectangle,
        origin: Point,
        held: bool,
    ) -> Self {
        let [x, y, width, height] =
            [place.x, place.y, place.width, place.height].map(|n| n as usize);
        let row = pixmap.width() as usize * 4;
        let pixels = pixmap
            .data()
            .chunks_exact(row)
            .skip(y)
            .take(height)
            .flat_map(|row| row[x * 4..(x + width) * 4].as_chunks::<4>().0)
            .map(|pixel| pixel.map(f32::from))
            .collect();

        Self {
            pixels,
            width,
            height,
            origin,
            step: 1.0,
            held,
        }
    }

    pub fn filtered(mut self, filter: &Filter) -> Self {
        if let Some(plan) = Plan::new(filter.blur) {
            self = self.halved(plan).blurred(plan);
        }

        if filter.recolors() {
            for pixel in &mut self.pixels {
                *pixel = recolored(*pixel, &filter.color);
            }
        }

        self
    }

    /// The small copy of the plan, with room around it for what the blur spreads.
    fn halved(self, plan: Plan) -> Self {
        let step = plan.step() as usize;
        let room = if self.held {
            0
        } else {
            // One more: the last pixel is the clear one the edge is drawn to.
            plan.radius() as usize + 1
        };
        let width = self.width.div_ceil(step) + room * 2;
        let height = self.height.div_ceil(step) + room * 2;
        let mut pixels = vec![CLEAR; width * height];

        for y in 0..height - room * 2 {
            for x in 0..width - room * 2 {
                let mut sum = CLEAR;
                for row in y * step..(y + 1) * step {
                    for column in x * step..(x + 1) * step {
                        let from = self.at(column as isize, row as isize);
                        for (sum, from) in sum.iter_mut().zip(from) {
                            *sum += from;
                        }
                    }
                }
                pixels[(y + room) * width + x + room] =
                    sum.map(|sum| sum / (step * step) as f32);
            }
        }

        let past = (room * step) as f32;

        Self {
            pixels,
            width,
            height,
            origin: Point::new(self.origin.x - past, self.origin.y - past),
            step: step as f32,
            held: self.held,
        }
    }

    /// Blurred along the rows, then along the columns.
    fn blurred(self, plan: Plan) -> Self {
        let radius = plan.radius() as isize;
        let mut weights: Vec<f32> =
            (0..=plan.radius()).map(|at| plan.weight(at)).collect();
        let whole = weights[0] + 2.0 * weights[1..].iter().sum::<f32>();
        for weight in &mut weights {
            *weight /= whole;
        }

        let along = |from: &Self, dx: isize, dy: isize| {
            let mut pixels = Vec::with_capacity(from.pixels.len());
            for y in 0..from.height as isize {
                for x in 0..from.width as isize {
                    let mut sum = CLEAR;
                    for at in -radius..=radius {
                        let weight = weights[at.unsigned_abs()];
                        let from = from.at(x + dx * at, y + dy * at);
                        for (sum, from) in sum.iter_mut().zip(from) {
                            *sum += from * weight;
                        }
                    }
                    pixels.push(sum);
                }
            }
            pixels
        };

        let rows = along(&self, 1, 0);
        let half = Self {
            pixels: rows,
            ..self
        };
        let pixels = along(&half, 0, 1);

        Self { pixels, ..half }
    }

    fn at(&self, x: isize, y: isize) -> Pixel {
        let (width, height) = (self.width as isize, self.height as isize);
        let (x, y) = if self.held {
            (x.clamp(0, width - 1), y.clamp(0, height - 1))
        } else if (0..width).contains(&x) && (0..height).contains(&y) {
            (x, y)
        } else {
            return CLEAR;
        };

        self.pixels[y as usize * self.width + x as usize]
    }

    /// The color at a point of the screen, on a straight line between the pixels around it.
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

    let width = pixels.width() as usize;
    let [x, y, w, h] =
        [place.x, place.y, place.width, place.height].map(|n| n as usize);

    for (row, line) in pixels
        .data_mut()
        .chunks_exact_mut(width * 4)
        .enumerate()
        .skip(y)
        .take(h)
    {
        for (column, under) in line
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
            .skip(x)
            .take(w)
        {
            let there = Point::new(column as f32 + 0.5, row as f32 + 0.5);
            let here = back.apply(there);
            let inside = if boxed {
                (0.5 - outside(here, effect) * fine).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let mut over = content.map_or(CLEAR, |it| it.color(here));
            if effect.clip {
                over = over.map(|channel| channel * inside);
            }
            if let Some(backdrop) = backdrop {
                let seen = (1.0 - over[3] / 255.0) * inside;
                let glass = backdrop.color(there);
                for (over, glass) in over.iter_mut().zip(glass) {
                    *over += glass * seen;
                }
            }

            let left = 1.0 - over[3] / 255.0 * opacity;
            for (under, over) in under.iter_mut().zip(over) {
                let sum = over * opacity + f32::from(*under) * left;
                *under = (sum + 0.5) as u8;
            }
        }
    }
}

/// How far a point is from the box with its round corners; less than nothing inside of it.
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
