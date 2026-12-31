use crate::border;
use crate::{Affine, Radians, Rectangle, Transformation};

/// A part of the window that is drawn on its own, as one picture, and then laid on what is under it.
///
/// This is what CSS calls a stacking context with effects: what is inside is drawn as usual, and
/// only the finished picture is made paler, blurred, recolored or turned. A plate with words on it
/// fades as a whole: the plate does not show through the words.
///
/// The order is that of CSS: [`filter`](Self::filter), then [`clip`](Self::clip), then
/// [`opacity`](Self::opacity), and [`transform`](Self::transform) moves the result.
///
/// Draw one with [`Renderer::with_group`](crate::Renderer::with_group).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    /// The box of the group: the one of the widget, before [`transform`](Self::transform).
    ///
    /// What is drawn outside of it, a shadow for instance, belongs to the picture too, unless
    /// [`clip`](Self::clip) is set.
    pub bounds: Rectangle,

    /// The corners of the box, for [`clip`](Self::clip) and [`backdrop`](Self::backdrop).
    pub radius: border::Radius,

    /// Whether the picture is cut by the box, with its round corners: `clip-path: inset(0 round …)`.
    /// A blur does not come out of it. To blur a part that is cut already, as `overflow: hidden`
    /// with a `filter` does, put a group that cuts inside of the one that blurs.
    pub clip: bool,

    /// How much of the picture is seen, from `0.0` to `1.0`.
    pub opacity: f32,

    /// What is done to the picture: `filter`.
    pub filter: Filter,

    /// What is done to the part of the window under the box: `backdrop-filter`.
    pub backdrop: Filter,

    /// Where the finished picture goes: `transform`.
    pub transform: Affine,
}

impl Group {
    /// A [`Group`] in the given box that changes nothing yet.
    pub fn new(bounds: Rectangle) -> Self {
        Self {
            bounds,
            radius: border::Radius::default(),
            clip: false,
            opacity: 1.0,
            filter: Filter::NONE,
            backdrop: Filter::NONE,
            transform: Affine::IDENTITY,
        }
    }

    /// Whether it looks the same without the [`Group`], so none is needed.
    pub fn is_plain(&self) -> bool {
        self.opacity >= 1.0
            && !self.clip
            && self.filter.is_none()
            && self.backdrop.is_none()
            && self.transform == Affine::IDENTITY
    }

    /// Whether there is nothing to see.
    pub fn is_invisible(&self) -> bool {
        self.opacity <= 0.0 || self.transform.inverse().is_none()
    }
}

impl std::ops::Mul<Transformation> for Group {
    type Output = Self;

    fn mul(self, transformation: Transformation) -> Self {
        let scale = transformation.scale_factor();

        Self {
            bounds: self.bounds * transformation,
            radius: self.radius * scale,
            filter: self.filter * scale,
            backdrop: self.backdrop * scale,
            transform: self.transform.within(transformation),
            ..self
        }
    }
}

/// What is done to a finished picture: a blur and a change of its colors.
///
/// The functions are those of the `filter` property of CSS, with the numbers of its
/// specification. They are applied in the order of the calls:
///
/// ```
/// # use iced_core::renderer::Filter;
/// let faded = Filter::NONE.grayscale(1.0).brightness(0.6).blur(4.0);
/// ```
///
/// Colors are only held within their limits at the end, so a color that passes through white on its
/// way, as in `brightness(4.0).brightness(0.25)`, comes back whole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Filter {
    /// The standard deviation of the blur, the number of `blur()` in CSS.
    pub blur: f32,

    /// The change of colors: a row for red, green and blue, with the shares of red, green and blue
    /// and what is added.
    pub color: [[f32; 4]; 3],
}

impl Filter {
    /// Nothing is changed.
    pub const NONE: Self = Self {
        blur: 0.0,
        color: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    };

    /// Whether nothing is changed.
    pub fn is_none(&self) -> bool {
        self.blur <= 0.0 && !self.recolors()
    }

    /// Whether the colors are changed.
    pub fn recolors(&self) -> bool {
        self.color != Self::NONE.color
    }

    /// `blur()`: the standard deviation, in logical pixels. Two blurs add up as they do in CSS.
    #[must_use]
    pub fn blur(self, deviation: f32) -> Self {
        Self {
            blur: self.blur.hypot(deviation.max(0.0)),
            ..self
        }
    }

    /// `brightness()`: `1.0` leaves it, `0.0` is black.
    #[must_use]
    pub fn brightness(self, amount: f32) -> Self {
        self.each(amount.max(0.0), 0.0)
    }

    /// `contrast()`: `1.0` leaves it, `0.0` is gray.
    #[must_use]
    pub fn contrast(self, amount: f32) -> Self {
        let amount = amount.max(0.0);

        self.each(amount, 0.5 - 0.5 * amount)
    }

    /// `invert()`: `0.0` leaves it, `1.0` is a negative.
    #[must_use]
    pub fn invert(self, amount: f32) -> Self {
        let amount = amount.clamp(0.0, 1.0);

        self.each(1.0 - 2.0 * amount, amount)
    }

    /// `grayscale()`: `0.0` leaves it, `1.0` has no color.
    #[must_use]
    pub fn grayscale(self, amount: f32) -> Self {
        let left = 1.0 - amount.clamp(0.0, 1.0);

        self.colors([
            [
                0.2126 + 0.7874 * left,
                0.7152 - 0.7152 * left,
                0.0722 - 0.0722 * left,
            ],
            [
                0.2126 - 0.2126 * left,
                0.7152 + 0.2848 * left,
                0.0722 - 0.0722 * left,
            ],
            [
                0.2126 - 0.2126 * left,
                0.7152 - 0.7152 * left,
                0.0722 + 0.9278 * left,
            ],
        ])
    }

    /// `sepia()`: `0.0` leaves it, `1.0` is an old photograph.
    #[must_use]
    pub fn sepia(self, amount: f32) -> Self {
        let left = 1.0 - amount.clamp(0.0, 1.0);

        self.colors([
            [
                0.393 + 0.607 * left,
                0.769 - 0.769 * left,
                0.189 - 0.189 * left,
            ],
            [
                0.349 - 0.349 * left,
                0.686 + 0.314 * left,
                0.168 - 0.168 * left,
            ],
            [
                0.272 - 0.272 * left,
                0.534 - 0.534 * left,
                0.131 + 0.869 * left,
            ],
        ])
    }

    /// `saturate()`: `1.0` leaves it, `0.0` has no color, more is brighter color.
    #[must_use]
    pub fn saturate(self, amount: f32) -> Self {
        let s = amount.max(0.0);

        self.colors([
            [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s],
        ])
    }

    /// `hue-rotate()`: every color moves around the wheel by the angle.
    #[must_use]
    pub fn hue_rotate(self, angle: impl Into<Radians>) -> Self {
        let (sin, cos) = f32::from(angle.into()).sin_cos();

        self.colors([
            [
                0.213 + cos * 0.787 - sin * 0.213,
                0.715 - cos * 0.715 - sin * 0.715,
                0.072 - cos * 0.072 + sin * 0.928,
            ],
            [
                0.213 - cos * 0.213 + sin * 0.143,
                0.715 + cos * 0.285 + sin * 0.140,
                0.072 - cos * 0.072 - sin * 0.283,
            ],
            [
                0.213 - cos * 0.213 - sin * 0.787,
                0.715 - cos * 0.715 + sin * 0.715,
                0.072 + cos * 0.928 + sin * 0.072,
            ],
        ])
    }

    /// How far a point spreads: past it nothing of the blur is seen.
    pub fn reach(&self) -> f32 {
        self.blur.max(0.0) * 3.0
    }

    /// Every channel by itself: a share of it and what is added.
    fn each(self, share: f32, added: f32) -> Self {
        Self {
            color: self.color.map(|[r, g, b, plus]| {
                [r * share, g * share, b * share, plus * share + added]
            }),
            ..self
        }
    }

    /// Channels mixed with one another.
    fn colors(self, next: [[f32; 3]; 3]) -> Self {
        let now = self.color;

        Self {
            color: next.map(|[r, g, b]| {
                std::array::from_fn(|i| {
                    r * now[0][i] + g * now[1][i] + b * now[2][i]
                })
            }),
            ..self
        }
    }
}

impl Default for Filter {
    fn default() -> Self {
        Self::NONE
    }
}

impl std::ops::Mul<f32> for Filter {
    type Output = Self;

    fn mul(self, scale: f32) -> Self {
        Self {
            blur: self.blur * scale,
            ..self
        }
    }
}
