//! Load and use fonts.
use std::hash::Hash;

/// A font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Font {
    /// The [`Family`] of the [`Font`].
    pub family: Family,
    /// The [`Weight`] of the [`Font`].
    pub weight: Weight,
    /// The [`Stretch`] of the [`Font`].
    pub stretch: Stretch,
    /// The [`Style`] of the [`Font`].
    pub style: Style,
    /// The room after every letter, on top of its own: `letter-spacing`.
    /// Less than zero brings the letters together.
    ///
    /// It is a part of the font so that it goes wherever words go: a canvas, a field and a measured
    /// line have it too.
    pub letter_spacing: Em,
}

impl Font {
    /// A non-monospaced sans-serif font with normal [`Weight`].
    pub const DEFAULT: Font = Font {
        family: Family::SansSerif,
        weight: Weight::Normal,
        stretch: Stretch::Normal,
        style: Style::Normal,
        letter_spacing: Em::ZERO,
    };

    /// A monospaced font with normal [`Weight`].
    pub const MONOSPACE: Font = Font {
        family: Family::Monospace,
        ..Self::DEFAULT
    };

    /// Creates a non-monospaced [`Font`] with the given [`Family::Name`] and
    /// normal [`Weight`].
    pub const fn with_name(name: &'static str) -> Self {
        Font {
            family: Family::Name(name),
            ..Self::DEFAULT
        }
    }

    /// The same [`Font`] with so much more room after every letter, in shares
    /// of its size: `0.05` is the `letter-spacing: 0.05em` of CSS.
    ///
    /// Letters that the font draws as one, such as "fi", are drawn apart then, as in a browser.
    #[must_use]
    pub const fn letter_spacing(self, em: f32) -> Self {
        Font {
            letter_spacing: Em::new(em),
            ..self
        }
    }
}

/// A length in shares of the size of the letters, the `em` of CSS.
///
/// A [`Font`] is a key of the texts that are remembered, and is compared with others in patterns, so the
/// number is kept as its bits: equal lengths are equal bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Em(u32);

impl Em {
    /// Nothing.
    pub const ZERO: Self = Self(0);

    /// So many sizes of the letters.
    pub const fn new(em: f32) -> Self {
        // There are two zeros
        if em == 0.0 {
            Self::ZERO
        } else {
            Self(em.to_bits())
        }
    }

    /// How many sizes of the letters it is.
    pub const fn get(self) -> f32 {
        f32::from_bits(self.0)
    }

    /// The length in pixels beside letters of the given size.
    pub fn to_absolute(self, size: impl Into<crate::Pixels>) -> f32 {
        self.get() * size.into().0
    }
}

impl From<f32> for Em {
    fn from(em: f32) -> Self {
        Self::new(em)
    }
}

impl std::fmt::Debug for Em {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Em").field(&self.get()).finish()
    }
}

/// A font family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Family {
    /// The name of a font family of choice.
    Name(&'static str),

    /// Serif fonts represent the formal text style for a script.
    Serif,

    /// Glyphs in sans-serif fonts, as the term is used in CSS, are generally low
    /// contrast and have stroke endings that are plain — without any flaring,
    /// cross stroke, or other ornamentation.
    #[default]
    SansSerif,

    /// Glyphs in cursive fonts generally use a more informal script style, and
    /// the result looks more like handwritten pen or brush writing than printed
    /// letterwork.
    Cursive,

    /// Fantasy fonts are primarily decorative or expressive fonts that contain
    /// decorative or expressive representations of characters.
    Fantasy,

    /// The sole criterion of a monospace font is that all glyphs have the same
    /// fixed width.
    Monospace,
}

/// The weight of some text.
#[allow(missing_docs)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Weight {
    Thin,
    ExtraLight,
    Light,
    #[default]
    Normal,
    Medium,
    Semibold,
    Bold,
    ExtraBold,
    Black,
}

/// The width of some text.
#[allow(missing_docs)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Stretch {
    UltraCondensed,
    ExtraCondensed,
    Condensed,
    SemiCondensed,
    #[default]
    Normal,
    SemiExpanded,
    Expanded,
    ExtraExpanded,
    UltraExpanded,
}

/// The style of some text.
#[allow(missing_docs)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Style {
    #[default]
    Normal,
    Italic,
    Oblique,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_is_a_key() {
        use std::collections::HashSet;

        assert_eq!(Em::new(-0.0), Em::ZERO);
        assert_eq!(Em::new(f32::NAN), Em::new(f32::NAN));
        assert_eq!(Em::new(-0.05).get(), -0.05);
        assert_ne!(Font::DEFAULT.letter_spacing(0.1), Font::DEFAULT);

        let fonts: HashSet<Font> = [0.0, -0.0, 0.1, 0.1, 0.2]
            .map(|em| Font::MONOSPACE.letter_spacing(em))
            .into();
        assert_eq!(fonts.len(), 3);
    }
}
