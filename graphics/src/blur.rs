//! How a picture is blurred, the same way by every renderer.
//!
//! A wide blur leaves nothing small in a picture, so it is counted on a smaller copy of it: the picture
//! is halved a few times, blurred there with what is left of the deviation, and stretched back. The
//! two resizes blur a little themselves; the plan takes that off, so the whole has the asked deviation.

/// The widest deviation counted with the pixels of the picture as they are.
const WIDEST: f32 = 6.0;

/// The way to blur a picture with a given deviation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    /// How many times the picture is halved first.
    pub halvings: u32,
    /// The deviation of the blur of the small picture, in its own pixels.
    pub deviation: f32,
}

impl Plan {
    /// Plans a blur with the given standard deviation, in physical pixels. `None` when it cannot be
    /// seen.
    pub fn new(deviation: f32) -> Option<Self> {
        if !deviation.is_finite() || deviation < 0.05 {
            return None;
        }

        let mut halvings = 0;
        while deviation / side(halvings) > WIDEST {
            halvings += 1;
        }

        let step = side(halvings);
        // The spread of the mean of `step` pixels, and that of a straight line between two of them.
        let resized = if halvings == 0 {
            0.0
        } else {
            (step * step - 1.0) / 12.0 + step * step / 6.0
        };

        Some(Self {
            halvings,
            deviation: (deviation * deviation - resized).max(0.0).sqrt() / step,
        })
    }

    /// The side of a pixel of the small picture, in pixels of the large one.
    pub fn step(&self) -> u32 {
        1 << self.halvings
    }

    /// How many pixels of the small picture to each side are counted.
    pub fn radius(&self) -> u32 {
        (self.deviation * 3.0).ceil() as u32
    }

    /// The share of a pixel `distance` pixels away, before they are made to add up to one.
    pub fn weight(&self, distance: u32) -> f32 {
        let distance = distance as f32 / self.deviation;

        (-0.5 * distance * distance).exp()
    }
}

fn side(halvings: u32) -> f32 {
    (1_u32 << halvings) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blur_nobody_sees_is_not_planned() {
        assert_eq!(Plan::new(0.0), None);
        assert_eq!(Plan::new(f32::NAN), None);
    }

    #[test]
    fn a_wide_blur_is_counted_on_a_small_picture() {
        assert_eq!(Plan::new(6.0).unwrap().halvings, 0);
        assert_eq!(Plan::new(6.1).unwrap().halvings, 1);

        for deviation in [0.5, 3.0, 7.0, 25.0, 100.0] {
            let plan = Plan::new(deviation).unwrap();
            assert!(plan.radius() <= 18, "{deviation}: {plan:?}");
            assert!(plan.deviation > 0.0, "{deviation}: {plan:?}");
        }
    }
}
