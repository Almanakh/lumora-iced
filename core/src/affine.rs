use crate::{Point, Radians, Rectangle, Transformation, Vector};

/// Any straight 2D transformation: a move, a turn, a stretch, a slant, and what they make together.
///
/// The numbers are those of `matrix(a, b, c, d, x, y)` in CSS: a point goes to
/// `(a * x + c * y + self.x, b * x + d * y + self.y)`.
///
/// [`Transformation`] moves and scales what is drawn, while it is drawn. An [`Affine`] is for a
/// picture that has been drawn already: see [`Group`](crate::renderer::Group).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    /// How much of `x` goes to `x`.
    pub a: f32,
    /// How much of `x` goes to `y`.
    pub b: f32,
    /// How much of `y` goes to `x`.
    pub c: f32,
    /// How much of `y` goes to `y`.
    pub d: f32,
    /// The move along `x`.
    pub x: f32,
    /// The move along `y`.
    pub y: f32,
}

impl Affine {
    /// Everything stays where it is.
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        x: 0.0,
        y: 0.0,
    };

    /// A move.
    pub fn translate(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            ..Self::IDENTITY
        }
    }

    /// A stretch from the corner of the window.
    pub fn scale(x: f32, y: f32) -> Self {
        Self {
            a: x,
            d: y,
            ..Self::IDENTITY
        }
    }

    /// A turn around the corner of the window, clockwise.
    pub fn rotate(angle: impl Into<Radians>) -> Self {
        let (sin, cos) = f32::from(angle.into()).sin_cos();

        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            ..Self::IDENTITY
        }
    }

    /// A slant along each of the two axes.
    pub fn skew(x: impl Into<Radians>, y: impl Into<Radians>) -> Self {
        Self {
            b: f32::from(y.into()).tan(),
            c: f32::from(x.into()).tan(),
            ..Self::IDENTITY
        }
    }

    /// This [`Affine`], and after it `next`.
    pub fn then(self, next: Self) -> Self {
        let Point { x, y } = next.apply(Point::new(self.x, self.y));

        Self {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            x,
            y,
        }
    }

    /// The same turn or stretch, but around `center`.
    pub fn around(self, center: Point) -> Self {
        Self::translate(-center.x, -center.y)
            .then(self)
            .then(Self::translate(center.x, center.y))
    }

    /// The same [`Affine`] of what `transformation` has moved and scaled.
    pub fn within(self, transformation: Transformation) -> Self {
        let scale = transformation.scale_factor();
        let Vector { x, y } = transformation.translation();
        let there = Self::scale(scale, scale).then(Self::translate(x, y));

        match there.inverse() {
            Some(back) => back.then(self).then(there),
            None => self,
        }
    }

    /// The way back. `None` when a side has shrunk to nothing.
    pub fn inverse(self) -> Option<Self> {
        let determinant = self.a * self.d - self.b * self.c;

        if !determinant.is_normal() {
            return None;
        }

        let turned = Self {
            a: self.d / determinant,
            b: -self.b / determinant,
            c: -self.c / determinant,
            d: self.a / determinant,
            x: 0.0,
            y: 0.0,
        };
        let origin = turned.apply(Point::new(self.x, self.y));

        Some(Self {
            x: -origin.x,
            y: -origin.y,
            ..turned
        })
    }

    /// Where a point goes.
    pub fn apply(self, point: Point) -> Point {
        Point::new(
            self.a * point.x + self.c * point.y + self.x,
            self.b * point.x + self.d * point.y + self.y,
        )
    }

    /// The smallest upright rectangle around `bounds` after the transformation.
    pub fn around_bounds(self, bounds: Rectangle) -> Rectangle {
        if self == Self::IDENTITY {
            return bounds;
        }

        let (right, bottom) =
            (bounds.x + bounds.width, bounds.y + bounds.height);
        let corners = [
            Point::new(bounds.x, bounds.y),
            Point::new(right, bounds.y),
            Point::new(right, bottom),
            Point::new(bounds.x, bottom),
        ]
        .map(|corner| self.apply(corner));
        let least = |side: fn(&Point) -> f32| {
            corners.iter().map(side).fold(f32::INFINITY, f32::min)
        };
        let most = |side: fn(&Point) -> f32| {
            corners.iter().map(side).fold(f32::NEG_INFINITY, f32::max)
        };
        let (x, y) = (least(|p| p.x), least(|p| p.y));

        Rectangle {
            x,
            y,
            width: most(|p| p.x) - x,
            height: most(|p| p.y) - y,
        }
    }
}

impl Default for Affine {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Degrees;

    fn near(a: Point, b: Point) {
        assert!(
            (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3,
            "{a:?} is not {b:?}"
        );
    }

    #[test]
    fn a_turn_is_clockwise_and_around_its_center() {
        let turn = Affine::rotate(Degrees(90.0)).around(Point::new(10.0, 10.0));

        near(turn.apply(Point::new(20.0, 10.0)), Point::new(10.0, 20.0));
        near(turn.apply(Point::new(10.0, 10.0)), Point::new(10.0, 10.0));
    }

    #[test]
    fn the_way_back_leads_back() {
        let there = Affine::skew(Degrees(10.0), Degrees(5.0))
            .then(Affine::scale(2.0, 0.5))
            .then(Affine::rotate(Degrees(33.0)))
            .around(Point::new(40.0, -7.0));
        let point = Point::new(12.0, 34.0);

        near(there.inverse().unwrap().apply(there.apply(point)), point);
        assert_eq!(Affine::scale(0.0, 1.0).inverse(), None);
    }

    #[test]
    fn a_turn_inside_a_scaled_window_turns_the_same_point() {
        let window =
            Transformation::translate(5.0, 7.0) * Transformation::scale(1.25);
        let turn = Affine::rotate(Degrees(20.0)).around(Point::new(30.0, 40.0));
        let point = Point::new(3.0, 4.0);

        near(
            turn.within(window).apply(point * window),
            turn.apply(point) * window,
        );
    }
}
