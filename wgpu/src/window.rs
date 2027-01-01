//! Display rendering results on windows.
pub mod compositor;

pub(crate) mod screen;

pub use compositor::Compositor;
pub use wgpu::Surface;
