use crate::{Rectangle, Transformation};

use std::sync::atomic::{AtomicU64, Ordering};

/// A part of a frame that the renderer can draw again in the next one without recording it.
///
/// [`start_kept`] and [`end_kept`] record it, [`draw_kept`] draws it again. A renderer keeps the parts of
/// one frame: a part that was not drawn in the last frame is gone.
///
/// [`start_kept`]: super::Renderer::start_kept
/// [`end_kept`]: super::Renderer::end_kept
/// [`draw_kept`]: super::Renderer::draw_kept
#[derive(Debug, PartialEq, Eq)]
pub struct Kept(u64);

impl Kept {
    /// A new [`Kept`], different from every other one of the program.
    pub fn unique() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);

        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The number of the [`Kept`].
    pub fn id(&self) -> u64 {
        self.0
    }
}

/// Where the things drawn now land in the frame: [`Renderer::place`].
///
/// What is drawn over a [`Kept`] part in every frame, a light in it, finds its place by this one, asked for
/// as the part was recorded.
///
/// [`Renderer::place`]: super::Renderer::place
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// What the layer shows, in the coordinates of the frame.
    pub clip: Rectangle,
    /// From the coordinates of what is drawn to those of the frame.
    pub transformation: Transformation,
    /// How many groups are open.
    pub groups: usize,
}
