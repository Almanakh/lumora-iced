//! Write your own renderer.
#[cfg(debug_assertions)]
mod null;

mod group;
mod kept;

pub use group::{Blend, Filter, Group, draw_with_shadows};
pub use kept::{Kept, Place};

use crate::image;
use crate::{
    Background, Border, Color, Font, Pixels, Rectangle, Shadow, Size,
    Transformation, Vector,
};

/// A component that can be used by widgets to draw themselves on a screen.
pub trait Renderer {
    /// Starts recording a new layer.
    fn start_layer(&mut self, bounds: Rectangle);

    /// Ends recording a new layer.
    ///
    /// The new layer will clip its contents to the provided `bounds`.
    fn end_layer(&mut self);

    /// Draws the primitives recorded in the given closure in a new layer.
    ///
    /// The layer will clip its contents to the provided `bounds`.
    fn with_layer(&mut self, bounds: Rectangle, f: impl FnOnce(&mut Self)) {
        self.start_layer(bounds);
        f(self);
        self.end_layer();
    }

    /// Starts recording with a new [`Transformation`].
    fn start_transformation(&mut self, transformation: Transformation);

    /// Ends recording a new layer.
    ///
    /// The new layer will clip its contents to the provided `bounds`.
    fn end_transformation(&mut self);

    /// Applies a [`Transformation`] to the primitives recorded in the given closure.
    fn with_transformation(
        &mut self,
        transformation: Transformation,
        f: impl FnOnce(&mut Self),
    ) {
        self.start_transformation(transformation);
        f(self);
        self.end_transformation();
    }

    /// Applies a translation to the primitives recorded in the given closure.
    fn with_translation(
        &mut self,
        translation: Vector,
        f: impl FnOnce(&mut Self),
    ) {
        self.with_transformation(
            Transformation::translate(translation.x, translation.y),
            f,
        );
    }

    /// Starts recording a [`Group`]: a part that is drawn on its own and laid as one picture.
    ///
    /// A renderer without groups draws what is inside as it is, in a layer.
    fn start_group(&mut self, group: Group) {
        self.start_layer(group.bounds);
    }

    /// Ends recording a [`Group`].
    fn end_group(&mut self) {
        self.end_layer();
    }

    /// Draws the primitives recorded in the given closure as one picture.
    ///
    /// Nothing is recorded if it could not be seen, and no [`Group`] is made if it changes nothing.
    fn with_group(&mut self, group: Group, f: impl FnOnce(&mut Self)) {
        if group.is_invisible() {
            return;
        }

        if group.is_plain() {
            return f(self);
        }

        let group = group.drawn();

        // Lumora: glass takes the place of what is under it, and the picture is mixed with the
        // glass then.
        let (glass, group) = group.parted();
        if let Some(glass) = glass {
            self.start_group(glass);
            self.end_group();
        }

        self.start_group(group);
        f(self);
        self.end_group();
    }

    /// Starts recording a part of the frame that may be drawn again as it is: [`Kept`].
    ///
    /// The part is a layer of its own: what is drawn after it lies over it.
    fn start_kept(&mut self) {}

    /// Ends recording a part started with [`start_kept`](Self::start_kept).
    ///
    /// Returns `None` if the renderer keeps nothing.
    fn end_kept(&mut self) -> Option<Kept> {
        None
    }

    /// Draws a part of the last frame again, without recording anything.
    ///
    /// Returns `false`, with nothing drawn, if the part is not in the last frame or stood there under
    /// another clip or [`Transformation`]: record it anew then.
    ///
    /// As in any frame, the paragraphs and the editors it shows have to be alive: a renderer does not hold
    /// them.
    fn draw_kept(&mut self, _kept: &Kept) -> bool {
        false
    }

    /// Where the things drawn now land in the frame.
    ///
    /// Returns `None` if the renderer does not say.
    fn place(&self) -> Option<Place> {
        None
    }

    /// Fills a [`Quad`] with the provided [`Background`].
    fn fill_quad(&mut self, quad: Quad, background: impl Into<Background>);

    /// Resets the [`Renderer`] to start drawing in the `new_bounds` from scratch.
    fn reset(&mut self, new_bounds: Rectangle);

    /// Creates an [`image::Allocation`] for the given [`image::Handle`] and calls the given callback with it.
    fn allocate_image(
        &mut self,
        handle: &image::Handle,
        callback: impl FnOnce(Result<image::Allocation, image::Error>)
        + Send
        + 'static,
    );
}

/// A polygon with four sides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    /// The bounds of the [`Quad`].
    pub bounds: Rectangle,

    /// The [`Border`] of the [`Quad`]. The border is drawn on the inside of the [`Quad`].
    pub border: Border,

    /// The [`Shadow`] of the [`Quad`].
    pub shadow: Shadow,

    /// Whether the [`Quad`] should be snapped to the pixel grid.
    pub snap: bool,
}

impl Default for Quad {
    fn default() -> Self {
        Self {
            bounds: Rectangle::with_size(Size::ZERO),
            border: Border::default(),
            shadow: Shadow::default(),
            snap: cfg!(feature = "crisp"),
        }
    }
}

/// The styling attributes of a [`Renderer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The text color
    pub text_color: Color,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            text_color: Color::BLACK,
        }
    }
}

/// A headless renderer is a renderer that can render offscreen without
/// a window nor a compositor.
pub trait Headless {
    /// Creates a new [`Headless`] renderer;
    fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> impl Future<Output = Option<Self>>
    where
        Self: Sized;

    /// Returns the unique name of the renderer.
    ///
    /// This name may be used by testing libraries to uniquely identify
    /// snapshots.
    fn name(&self) -> String;

    /// Draws offscreen into a screenshot, returning a collection of
    /// bytes representing the rendered pixels in RGBA order.
    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8>;
}
