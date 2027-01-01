//! What of the plates of a window is seen.
//!
//! A window is painted from the bottom up, and most of the paint of a plate under other plates is
//! never seen. [`Cover`] goes over the plates from the topmost one down, remembers the opaque ones,
//! and says for every plate under them how much of it is left to paint. Both renderers ask it before
//! a frame, so they leave out the same.
//!
//! The picture stays the same to the pixel. What is not certain counts as seen.
use crate::core::renderer::Quad;
use crate::core::{Background, Gradient, Rectangle, Transformation};
use crate::layer::{Group, Layer};

use std::cell::Cell;

/// A plate smaller than this, in pixels, costs less than a look at what is over it.
const SMALL: f32 = 4_000.0;

/// So much paint less, in pixels, is worth cutting a plate in pieces.
const WORTH: f32 = 4_000.0;

/// And no more than this share of it may be left.
const LEFT: f32 = 0.75;

/// A plate is cut in no more pieces than this.
const MOST_PIECES: usize = 12;

/// The largest opaque plates that are remembered.
const MOST_LIDS: usize = 128;

/// A shadow goes with its plate when that is moved to whole pixels, so it may reach this much further.
const EDGE: f32 = 1.0;

/// The part of the side of a corner that lies outside of the rectangle inside of its arc:
/// `1 - 1 / sqrt(2)`, and a little.
const CORNER: f32 = 0.3;

/// How a plate is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// Nothing under it is seen.
    Opaque,
    /// What is under it may be seen.
    Through,
    /// It has no fill at all.
    Clear,
}

impl Fill {
    /// The fill of an opacity.
    pub fn of(alpha: f32) -> Self {
        if alpha >= 1.0 {
            Self::Opaque
        } else if alpha <= 0.0 {
            Self::Clear
        } else {
            Self::Through
        }
    }
}

impl From<&Background> for Fill {
    fn from(background: &Background) -> Self {
        match background {
            Background::Color(color) => Self::of(color.a),
            Background::Gradient(Gradient::Linear(linear)) => {
                let mut stops =
                    linear.stops.iter().flatten().map(|stop| stop.color.a);
                // What a gradient without stops looks like is up to the renderer.
                let first = stops.next().map_or(Self::Through, Self::of);

                if stops.all(|alpha| Self::of(alpha) == first) {
                    first
                } else {
                    Self::Through
                }
            }
        }
    }
}

/// A plate as [`Cover`] sees it, in the coordinates of its window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plate {
    /// Its box.
    pub bounds: Rectangle,
    /// Its shadow, if it has one.
    pub shadow: Option<Rectangle>,
    /// The largest of its corners.
    pub radius: f32,
    /// How thick its border is.
    pub border: f32,
    /// What is inside of the border.
    pub fill: Fill,
}

impl Plate {
    /// The plate of a [`Quad`].
    pub fn new(quad: &Quad, fill: Fill) -> Self {
        let shadow = quad.shadow;

        Self {
            bounds: quad.bounds,
            shadow: (shadow.color.a > 0.0).then(|| {
                (quad.bounds + shadow.offset).expand(shadow.blur_radius)
            }),
            radius: <[f32; 4]>::from(quad.border.radius)
                .into_iter()
                .fold(0.0, f32::max),
            border: quad.border.width,
            fill,
        }
    }

    /// The part that has its fill and nothing else, in whole pixels of a screen with this scale.
    pub fn inside(&self, scale: f32) -> Rectangle {
        let half = self.bounds.width.min(self.bounds.height) / 2.0;
        let border = self.border.max(0.0) * scale;
        let edge =
            border + hairline(border) + self.radius.min(half) * scale * CORNER;
        let bounds = self.bounds * scale;

        inwards(bounds.shrink(edge))
            .intersection(&inwards(snapped(bounds).shrink(edge)))
            .unwrap_or_default()
    }

    /// The pixels it may paint.
    fn ink(&self, scale: f32) -> Rectangle {
        let ink = (self.bounds * scale)
            .expand(hairline(self.border.max(0.0) * scale));

        outwards(
            self.shadow.map_or(ink, |shadow| {
                ink.union(&(shadow * scale).expand(EDGE))
            }),
        )
    }

    fn is_finite(&self) -> bool {
        let Rectangle {
            x,
            y,
            width,
            height,
        } = self.bounds;

        [x, y, width, height].into_iter().all(f32::is_finite)
    }
}

/// `tiny-skia` draws a border thinner than a pixel as a line of one: it goes this much over both of its
/// edges.
fn hairline(border: f32) -> f32 {
    if border > 0.0 && border < 1.0 {
        (1.0 - border) / 2.0
    } else {
        0.0
    }
}

/// The place of a plate that a graphics card moves to whole pixels. Its border and its corners are
/// counted from there. Where it is not certain to which pixel an edge goes, it is the inner one.
fn snapped(bounds: Rectangle) -> Rectangle {
    between(
        (bounds.x + 0.002).round(),
        (bounds.y + 0.002).round(),
        (bounds.x + bounds.width).round(),
        (bounds.y + bounds.height).round(),
    )
}

/// What is left to paint of a plate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seen<'a> {
    /// All of it.
    Whole,
    /// Nothing: it is not seen.
    Nothing,
    /// These parts, in whole pixels of the screen. They do not overlap.
    Pieces(&'a [Rectangle]),
}

#[derive(Debug, Clone, Copy)]
enum Part {
    Whole,
    Nothing,
    Pieces { start: usize, end: usize },
}

/// What of the plates of a frame is seen.
#[derive(Debug, Default)]
pub struct Cover {
    /// Of every plate, the topmost one first.
    parts: Vec<Part>,
    /// Of every layer, where its plates end in `parts`. `None`: they are all painted whole.
    layers: Vec<Option<usize>>,
    pieces: Vec<Rectangle>,
    /// The opaque plates found so far, the largest first: it hides the most.
    lids: Vec<Rectangle>,
    left: Vec<Rectangle>,
    next: Vec<Rectangle>,
}

thread_local! {
    static PAINTS_HIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// Paints what is hidden too, in this thread. The picture is the same; it is there for the tests that
/// check it.
pub fn set_paints_hidden(paints: bool) {
    PAINTS_HIDDEN.set(paints);
}

impl Cover {
    /// Looks at the plates of a frame: at `screen`, in pixels, and no further. `plates` are those of
    /// a layer in the order they are painted.
    pub fn look<'a, T, P>(
        &mut self,
        layers: &'a [T],
        groups: &[Group],
        scale: f32,
        screen: Rectangle,
        plates: impl Fn(&'a T) -> P,
    ) where
        T: Layer,
        P: DoubleEndedIterator<Item = Plate>,
    {
        self.parts.clear();
        self.pieces.clear();
        self.lids.clear();
        self.layers.clear();
        self.layers.resize(layers.len(), None);

        if PAINTS_HIDDEN.get() {
            return;
        }

        let mut groups = groups
            .iter()
            .rev()
            .filter(|group| group.parent.is_none())
            .peekable();
        let mut at = layers.len();

        while at > 0 {
            // A group is painted whole, on a picture of its own. What it reads below itself has to be
            // there: it may blur in the light of a place that is hidden later.
            if let Some(group) = groups.next_if(|group| {
                group.layers.end == at && !group.layers.is_empty()
            }) {
                if !group.effect.backdrop.is_none() {
                    self.lids.clear();
                }
                at = group.layers.start;
                continue;
            }

            at -= 1;

            let layer = &layers[at];
            let Some(clip) = (layer.bounds() * Transformation::scale(scale))
                .intersection(&screen)
            else {
                continue;
            };

            for plate in plates(layer).rev() {
                let part = self.place(&plate, scale, clip);
                self.parts.push(part);
            }
            self.layers[at] = Some(self.parts.len());
        }
    }

    /// What is left of the plate `plate` of the layer `layer`.
    pub fn seen(&self, layer: usize, plate: usize) -> Seen<'_> {
        let Some(end) = self.layers.get(layer).copied().flatten() else {
            return Seen::Whole;
        };

        match self.parts[end - 1 - plate] {
            Part::Whole => Seen::Whole,
            Part::Nothing => Seen::Nothing,
            Part::Pieces { start, end } => {
                Seen::Pieces(&self.pieces[start..end])
            }
        }
    }

    fn place(&mut self, plate: &Plate, scale: f32, clip: Rectangle) -> Part {
        let bare = plate.shadow.is_none();
        let empty = plate.fill == Fill::Clear && bare;

        if empty && plate.border <= 0.0 {
            return Part::Nothing;
        }

        // It is nowhere, or everywhere: nothing can be told about it
        if !plate.is_finite() {
            return Part::Whole;
        }

        let Some(ink) = plate.ink(scale).intersection(&outwards(clip)) else {
            return Part::Nothing;
        };

        if ink.area() < SMALL {
            return Part::Whole;
        }

        let inside = plate.inside(scale);
        self.left.clear();
        self.left.push(ink);
        // Only the border of a plate without a fill is painted.
        if empty {
            self.cut(inside);
        }
        for lid in 0..self.lids.len() {
            if self.left.is_empty() {
                break;
            }
            self.cut(self.lids[lid]);
        }

        if plate.fill == Fill::Opaque
            && let Some(lid) = inside.intersection(&inwards(clip))
            && lid.area() >= SMALL
        {
            let at =
                self.lids.partition_point(|other| other.area() > lid.area());
            self.lids.insert(at, lid);
            self.lids.truncate(MOST_LIDS);
        }

        if self.left.is_empty() {
            return Part::Nothing;
        }

        let left: f32 = self.left.iter().map(Rectangle::area).sum();
        if ink.area() - left < WORTH || left > ink.area() * LEFT {
            return Part::Whole;
        }

        let start = self.pieces.len();
        self.pieces.extend_from_slice(&self.left);
        Part::Pieces {
            start,
            end: self.pieces.len(),
        }
    }

    /// Takes `lid` out of what is left. A lid that would only break it in crumbs is passed over.
    fn cut(&mut self, lid: Rectangle) {
        if !self.left.iter().any(|piece| piece.intersects(&lid)) {
            return;
        }

        self.next.clear();
        without(&self.left, &lid, &mut self.next);
        if self.next.len() <= MOST_PIECES {
            std::mem::swap(&mut self.left, &mut self.next);
        }
    }
}

/// Adds what is left of `pieces` without `hole` to `left`: rectangles that do not overlap.
pub fn without(
    pieces: &[Rectangle],
    hole: &Rectangle,
    left: &mut Vec<Rectangle>,
) {
    for piece in pieces {
        let Some(cut) = piece.intersection(hole) else {
            left.push(*piece);
            continue;
        };

        let right = piece.x + piece.width;
        let bottom = piece.y + piece.height;
        let cut_right = cut.x + cut.width;
        let cut_bottom = cut.y + cut.height;

        left.extend(
            [
                between(piece.x, piece.y, right, cut.y),
                between(piece.x, cut_bottom, right, bottom),
                between(piece.x, cut.y, cut.x, cut_bottom),
                between(cut_right, cut.y, right, cut_bottom),
            ]
            .into_iter()
            .filter(|part| part.width > 0.0 && part.height > 0.0),
        );
    }
}

fn between(left: f32, top: f32, right: f32, bottom: f32) -> Rectangle {
    Rectangle {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// The smallest rectangle of whole pixels around `bounds`.
fn outwards(bounds: Rectangle) -> Rectangle {
    between(
        bounds.x.floor(),
        bounds.y.floor(),
        (bounds.x + bounds.width).ceil(),
        (bounds.y + bounds.height).ceil(),
    )
}

/// The largest rectangle of whole pixels in `bounds`.
fn inwards(bounds: Rectangle) -> Rectangle {
    let (left, top) = (bounds.x.ceil(), bounds.y.ceil());

    between(
        left,
        top,
        (bounds.x + bounds.width).floor().max(left),
        (bounds.y + bounds.height).floor().max(top),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::renderer;
    use crate::core::{Border, Color, Point, Size, border};

    #[derive(Default)]
    struct Sheet {
        bounds: Rectangle,
        plates: Vec<Plate>,
    }

    impl Layer for Sheet {
        fn with_bounds(bounds: Rectangle) -> Self {
            Self {
                bounds,
                plates: Vec::new(),
            }
        }

        fn bounds(&self) -> Rectangle {
            self.bounds
        }

        fn flush(&mut self) {}
        fn resize(&mut self, bounds: Rectangle) {
            self.bounds = bounds;
        }
        fn reset(&mut self) {}
        fn start(&self) -> usize {
            1
        }
        fn end(&self) -> usize {
            1
        }
        fn merge(&mut self, _layer: &mut Self) {}
    }

    const WINDOW: Rectangle =
        Rectangle::new(Point::ORIGIN, Size::new(400.0, 300.0));

    fn plate(bounds: Rectangle, fill: Fill) -> Plate {
        Plate {
            bounds,
            shadow: None,
            radius: 0.0,
            border: 0.0,
            fill,
        }
    }

    fn sheet(plates: impl IntoIterator<Item = Plate>) -> Sheet {
        Sheet {
            bounds: WINDOW,
            plates: plates.into_iter().collect(),
        }
    }

    fn look(sheets: &[Sheet], groups: &[Group], scale: f32) -> Cover {
        let mut cover = Cover::default();
        cover.look(sheets, groups, scale, WINDOW * scale, |sheet| {
            sheet.plates.iter().copied()
        });
        cover
    }

    fn glass(layers: std::ops::Range<usize>, backdrop: f32) -> Group {
        Group {
            layers,
            clip: WINDOW,
            effect: renderer::Group {
                backdrop: if backdrop > 0.0 {
                    renderer::Filter::NONE.blur(backdrop)
                } else {
                    renderer::Filter::NONE
                },
                ..renderer::Group::new(Rectangle::new(
                    Point::ORIGIN,
                    Size::new(100.0, 100.0),
                ))
            },
            parent: None,
        }
    }

    #[test]
    fn what_is_under_an_opaque_plate_is_not_painted() {
        let under = plate(WINDOW, Fill::Opaque);
        let sheets = |fill| {
            [
                sheet([under]),
                sheet([plate(WINDOW, fill)]),
                sheet([plate(
                    Rectangle {
                        width: 300.0,
                        ..WINDOW
                    },
                    Fill::Opaque,
                )]),
            ]
        };

        let hidden = sheets(Fill::Opaque);
        let cover = look(&hidden, &[], 1.0);
        assert_eq!(cover.seen(0, 0), Seen::Nothing);
        let right = Rectangle::new(
            Point::new(300.0, 0.0),
            Size::new(100.0, WINDOW.height),
        );
        let Seen::Pieces(pieces) = cover.seen(1, 0) else {
            panic!("{:?}", cover.seen(1, 0));
        };
        assert_eq!(pieces, [right]);
        assert_eq!(cover.seen(2, 0), Seen::Whole);

        let through = sheets(Fill::Through);
        assert!(matches!(
            look(&through, &[], 1.0).seen(0, 0),
            Seen::Pieces(_)
        ));
    }

    #[test]
    fn a_border_alone_is_painted_as_a_border() {
        let frame = Plate {
            border: 2.0,
            ..plate(WINDOW, Fill::Clear)
        };
        let sheets = [sheet([plate(WINDOW, Fill::Clear), frame])];
        let cover = look(&sheets, &[], 1.0);

        assert_eq!(cover.seen(0, 0), Seen::Nothing);
        let Seen::Pieces(pieces) = cover.seen(0, 1) else {
            panic!("{:?}", cover.seen(0, 1));
        };
        let painted: f32 = pieces.iter().map(Rectangle::area).sum();
        assert!(painted < WINDOW.area() / 20.0, "{painted}");
    }

    /// A blurred backdrop takes light from places that are hidden after it, so all of what is under it is
    /// there. A group without one reads nothing.
    #[test]
    fn what_a_glass_reads_is_painted() {
        let sheets = [
            sheet([plate(WINDOW, Fill::Opaque)]),
            sheet([plate(WINDOW, Fill::Opaque)]),
            sheet([plate(WINDOW, Fill::Opaque)]),
        ];
        let seen = |backdrop| {
            let cover = look(&sheets, &[glass(1..2, backdrop)], 1.0);
            // The layers of a group are painted whole.
            assert_eq!(cover.seen(1, 0), Seen::Whole);
            cover.seen(0, 0) == Seen::Whole
        };

        assert!(seen(4.0));
        assert!(!seen(0.0));
    }

    #[test]
    fn a_gradient_is_opaque_when_all_of_it_is() {
        let fill = |from: f32, to: f32| {
            Fill::from(&Background::from(
                crate::core::gradient::Linear::new(0.0)
                    .add_stop(
                        0.0,
                        Color {
                            a: from,
                            ..Color::WHITE
                        },
                    )
                    .add_stop(
                        1.0,
                        Color {
                            a: to,
                            ..Color::BLACK
                        },
                    ),
            ))
        };
        assert_eq!(fill(1.0, 1.0), Fill::Opaque);
        assert_eq!(fill(0.0, 0.0), Fill::Clear);
        assert_eq!(fill(1.0, 0.0), Fill::Through);
        assert_eq!(fill(0.5, 0.5), Fill::Through);
        assert_eq!(
            Fill::from(&Background::from(crate::core::gradient::Linear::new(
                0.0
            ))),
            Fill::Through
        );
    }

    /// Whatever the plates are: a pixel of a plate that is left out is hidden by an opaque plate over
    /// it, all of it, or the plate has nothing there. And the plates are left out more often than not.
    #[test]
    fn nothing_seen_is_left_out() {
        let mut state = 0x2164_u64;
        let mut random = move |most: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % most) as f32
        };
        let (mut left_out, mut all) = (0_u64, 0_u64);

        for round in 0..60 {
            let scale = [1.0, 1.1, 1.25, 1.5][round % 4];
            let mut place = |least: f32| {
                let width = least + random(WINDOW.width as u64);
                let height = least + random(WINDOW.height as u64);
                Rectangle::new(
                    Point::new(
                        random(4 * WINDOW.width as u64) / 4.0 - width / 2.0,
                        random(4 * WINDOW.height as u64) / 4.0 - height / 2.0,
                    ),
                    Size::new(width, height),
                )
            };
            let mut sheets: Vec<Sheet> = Vec::new();
            for _ in 0..6 {
                sheets.push(Sheet {
                    bounds: place(150.0),
                    plates: (0..4)
                        .map(|_| plate(place(20.0), Fill::Opaque))
                        .collect(),
                });
            }
            for plate in sheets.iter_mut().flat_map(|sheet| &mut sheet.plates) {
                plate.fill =
                    [Fill::Opaque, Fill::Opaque, Fill::Through, Fill::Clear]
                        [random(4) as usize];
                plate.radius = [0.0, 0.0, 8.0, 40.0, 900.0][random(5) as usize];
                plate.border = [0.0, 0.4, 1.0, 3.5][random(4) as usize];
                plate.shadow = (random(4) == 0.0).then(|| {
                    (plate.bounds + crate::core::Vector::new(3.0, 5.0))
                        .expand(12.0)
                });
            }

            let cover = look(&sheets, &[], scale);
            let screen = WINDOW * scale;
            // Every fourth pixel of a row and of a column.
            for y in (0..screen.height as u32).step_by(4) {
                for x in (0..screen.width as u32).step_by(4) {
                    let pixel = Rectangle::new(
                        Point::new(x as f32, y as f32),
                        Size::new(1.0, 1.0),
                    );
                    let mut hidden = false;

                    for (layer, sheet) in sheets.iter().enumerate().rev() {
                        // The pixels a layer may paint, and those it surely does.
                        if !(sheet.bounds * scale).intersects(&pixel) {
                            continue;
                        }
                        let surely = pixel.is_within(&(sheet.bounds * scale));

                        for (number, plate) in
                            sheet.plates.iter().enumerate().rev()
                        {
                            let ink =
                                plate.shadow.map_or(plate.bounds, |shadow| {
                                    plate.bounds.union(&shadow)
                                }) * scale;
                            let ink =
                                ink.expand(hairline(plate.border * scale));
                            if ink.intersects(&pixel) {
                                all += 1;
                                let painted = match cover.seen(layer, number) {
                                    Seen::Whole => true,
                                    Seen::Nothing => false,
                                    Seen::Pieces(pieces) => {
                                        let over = pieces
                                            .iter()
                                            .filter(|piece| {
                                                pixel.is_within(piece)
                                            })
                                            .count();
                                        assert!(over < 2, "painted twice");
                                        over == 1
                                    }
                                };
                                if !painted {
                                    left_out += 1;
                                    assert!(
                                        hidden
                                            || (plate.fill == Fill::Clear
                                                && plate.shadow.is_none()
                                                && (plate.border <= 0.0
                                                    || inside(
                                                        plate, scale, pixel
                                                    ))),
                                        "round {round}: {plate:?} at {x}, {y}"
                                    );
                                }
                            }
                            hidden |= surely
                                && plate.fill == Fill::Opaque
                                && inside(plate, scale, pixel);
                        }
                    }
                }
            }
        }

        assert!(left_out * 3 > all, "{left_out} of {all}");
    }

    /// Whether all of the pixel lies in the fill of the plate, past its border and its corners, where
    /// it is and where a graphics card moves it to.
    fn inside(plate: &Plate, scale: f32, pixel: Rectangle) -> bool {
        let bounds = plate.bounds * scale;
        let edge = |at: f32| (at + 0.001).round_ties_even();
        let moved = between(
            edge(bounds.x),
            edge(bounds.y),
            edge(bounds.x + bounds.width),
            edge(bounds.y + bounds.height),
        );

        [bounds, moved]
            .into_iter()
            .all(|bounds| inside_of(plate, bounds, scale, pixel))
    }

    fn inside_of(
        plate: &Plate,
        bounds: Rectangle,
        scale: f32,
        pixel: Rectangle,
    ) -> bool {
        let radius = plate
            .radius
            .min(plate.bounds.width.min(plate.bounds.height) / 2.0)
            * scale;
        let border = plate.border * scale;
        let border = border + hairline(border);

        [
            (pixel.x, pixel.y),
            (pixel.x + 1.0, pixel.y),
            (pixel.x, pixel.y + 1.0),
            (pixel.x + 1.0, pixel.y + 1.0),
        ]
        .into_iter()
        .all(|(x, y)| {
            let half = Size::new(bounds.width / 2.0, bounds.height / 2.0);
            let away = Point::new(
                (x - bounds.x - half.width).abs() - half.width + radius,
                (y - bounds.y - half.height).abs() - half.height + radius,
            );
            let distance = away.x.max(away.y).min(0.0)
                + away.x.max(0.0).hypot(away.y.max(0.0))
                - radius;
            distance <= -border + 0.001
        })
    }

    #[test]
    fn a_quad_is_a_plate_with_its_shadow() {
        let plate = Plate::new(
            &Quad {
                bounds: WINDOW,
                border: Border {
                    width: 3.0,
                    radius: border::top_left(1).top_right(9),
                    ..Border::default()
                },
                shadow: crate::core::Shadow {
                    color: Color::BLACK,
                    offset: crate::core::Vector::new(5.0, 0.0),
                    blur_radius: 10.0,
                },
                ..Quad::default()
            },
            Fill::Opaque,
        );
        assert_eq!((plate.radius, plate.border), (9.0, 3.0));
        assert_eq!(
            plate.shadow,
            Some(Rectangle::new(
                Point::new(-5.0, -10.0),
                Size::new(420.0, 320.0)
            ))
        );
    }

    #[test]
    fn a_plate_that_is_nowhere_hides_nothing() {
        let ground = plate(WINDOW, Fill::Opaque);
        for wrong in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for x in [true, false] {
                let mut lost = plate(WINDOW, Fill::Opaque);
                if x {
                    lost.bounds.x = wrong;
                } else {
                    lost.bounds.height = wrong;
                }
                let cover = look(&[sheet([ground, lost])], &[], 1.0);
                assert_eq!(cover.seen(0, 0), Seen::Whole);
                assert_eq!(cover.seen(0, 1), Seen::Whole);
            }
        }
    }
}
