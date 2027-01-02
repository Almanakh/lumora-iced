use crate::border;
use crate::{Affine, Color, Radians, Rectangle, Shadow, Transformation};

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

    /// How the finished picture is laid on what is under it: `mix-blend-mode`.
    pub blend: Blend,

    /// Whether it is a picture of its own even if nothing else is asked of it, so
    /// that what is blended inside of it does not see what is under it: `isolation: isolate`.
    pub isolate: bool,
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
            blend: Blend::Normal,
            isolate: false,
        }
    }

    /// A [`Group`] that lays the shadow of what is drawn inside: all of it in the
    /// color of the shadow, moved and blurred. The thing itself is drawn after it, without the group.
    ///
    /// The numbers are those of `text-shadow` and `box-shadow`: a blur of `4.0` has a standard deviation
    /// of `2.0`. That of `drop-shadow()` in CSS is the deviation itself: twice as much is the same here.
    pub fn shadow(bounds: Rectangle, shadow: Shadow) -> Self {
        Self {
            opacity: shadow.color.a,
            filter: Filter::NONE
                .tint(shadow.color)
                .blur(shadow.blur_radius / 2.0),
            transform: Affine::translate(shadow.offset.x, shadow.offset.y),
            ..Self::new(bounds)
        }
    }

    /// Whether it looks the same without the [`Group`], so none is needed.
    pub fn is_plain(&self) -> bool {
        self.opacity >= 1.0
            && !self.clip
            && self.filter.is_none()
            && self.backdrop.is_none()
            && self.transform == Affine::IDENTITY
            && self.blend == Blend::Normal
            && !self.isolate
    }

    /// Whether there is nothing to see. A mask that is not seen hides everything, so it is always drawn.
    pub fn is_invisible(&self) -> bool {
        self.blend != Blend::Mask
            && (self.opacity <= 0.0 || self.transform.inverse().is_none())
    }

    /// The same, for a renderer: it never gets a picture that has lost its size. Such a mask leaves as
    /// little as one that is clear.
    pub(super) fn drawn(self) -> Self {
        if self.transform.inverse().is_some() {
            return self;
        }

        Self {
            opacity: 0.0,
            transform: Affine::IDENTITY,
            ..self
        }
    }

    /// The glass of a picture that is mixed with it, as a group of its own, and the picture without it.
    pub(super) fn parted(self) -> (Option<Self>, Self) {
        if self.backdrop.is_none()
            || matches!(self.blend, Blend::Normal | Blend::Mask)
        {
            return (None, self);
        }

        let glass = Self {
            filter: Filter::NONE,
            blend: Blend::Normal,
            ..self
        };
        let picture = Self {
            backdrop: Filter::NONE,
            ..self
        };

        (Some(glass), picture)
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

/// How a picture is laid on what is under it.
///
/// These are the modes of the `mix-blend-mode` property of CSS, with the formulas of its specification,
/// and [`Mask`](Self::Mask). A picture is blended with what has been drawn under it in the same
/// [`Group`], and no further: `isolation` of CSS. Where there is nothing under it, it is laid as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Blend {
    /// Over what is under it.
    #[default]
    Normal,
    /// Darker: white changes nothing, black stays black.
    Multiply,
    /// Lighter: black changes nothing, white stays white.
    Screen,
    /// Darks darker and lights lighter, by what is under it.
    Overlay,
    /// The darker of the two, channel by channel.
    Darken,
    /// The lighter of the two, channel by channel.
    Lighten,
    /// What is under it gets lighter by the color on top.
    ColorDodge,
    /// What is under it gets darker by the color on top.
    ColorBurn,
    /// Darks darker and lights lighter, by the color on top.
    HardLight,
    /// The same, softer.
    SoftLight,
    /// How far the two are from each other.
    Difference,
    /// The same, with less contrast.
    Exclusion,
    /// The hue of the color on top, the rest from under it.
    Hue,
    /// The saturation of the color on top, the rest from under it.
    Saturation,
    /// The hue and saturation of the color on top, the lightness from under it: a tint.
    Color,
    /// The lightness of the color on top, the rest from under it.
    Luminosity,
    /// Both added together, as light.
    PlusLighter,
    /// Not a mixture: of what has been drawn in the same [`Group`], only what is under this picture stays,
    /// as much of it as the picture is opaque. The colors of the picture are not seen. This is `mask` of
    /// CSS and `destination-in` of its canvas.
    Mask,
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

    /// Everything in one color, only its shape stays. How much is seen of the
    /// color is not taken, [`Group::opacity`] is for that. CSS has no name for it alone, it is a part
    /// of `drop-shadow()`.
    #[must_use]
    pub fn tint(self, color: Color) -> Self {
        Self {
            color: [color.r, color.g, color.b]
                .map(|channel| [0.0, 0.0, 0.0, channel]),
            ..self
        }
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

/// Draws `picture` as a [`Group`] with shadows by its shape: `filter: drop-shadow()`.
/// The first shadow lies on top. They belong to the filter of the group: they are cut, faded and turned
/// with the picture.
///
/// The picture is drawn once more for each shadow. It is given the part of the window it may be seen in:
/// what is out of `viewport` may throw its shadow into it.
pub fn draw_with_shadows<Renderer>(
    renderer: &mut Renderer,
    group: Group,
    shadows: &[Shadow],
    viewport: &Rectangle,
    picture: impl Fn(&mut Renderer, &Rectangle),
) where
    Renderer: crate::Renderer,
{
    if shadows.is_empty() {
        return renderer
            .with_group(group, |renderer| picture(renderer, viewport));
    }

    let filter = group.filter;
    let whole = Group {
        filter: Filter::NONE,
        ..group
    };

    renderer.with_group(whole, |renderer| {
        // The last one lies lowest
        for shadow in shadows.iter().rev() {
            let mut shade = Group::shadow(group.bounds, *shadow);
            shade.filter.blur = shade.filter.blur.hypot(filter.blur);
            let viewport =
                (*viewport - shadow.offset).expand(shade.filter.reach());

            renderer.with_group(shade, |renderer| picture(renderer, &viewport));
        }

        // Groups lie over the layer they are in, and the picture over them
        if filter.is_none() {
            renderer.with_layer(*viewport, |renderer| {
                picture(renderer, viewport);
            });
        } else {
            let group = Group {
                filter,
                ..Group::new(group.bounds)
            };
            renderer.with_group(group, |renderer| picture(renderer, viewport));
        }
    });
}
