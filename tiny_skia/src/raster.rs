use crate::core::image as raster;
use crate::core::{Rectangle, Size};
use crate::graphics;

use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::hash_map;

#[derive(Debug)]
pub struct Pipeline {
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Self {
            cache: RefCell::new(Cache::default()),
        }
    }

    pub fn load(
        &self,
        handle: &raster::Handle,
    ) -> Result<raster::Allocation, raster::Error> {
        let mut cache = self.cache.borrow_mut();
        let image = cache.allocate(handle)?;

        #[allow(unsafe_code)]
        Ok(unsafe {
            raster::allocate(handle, Size::new(image.width(), image.height()))
        })
    }

    pub fn dimensions(&self, handle: &raster::Handle) -> Option<Size<u32>> {
        let mut cache = self.cache.borrow_mut();
        let image = cache.allocate(handle).ok()?;

        Some(Size::new(image.width(), image.height()))
    }

    pub fn draw(
        &mut self,
        handle: &raster::Handle,
        filter_method: raster::FilterMethod,
        bounds: Rectangle,
        opacity: f32,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        transform: tiny_skia::Transform,
        clip_mask: Option<&tiny_skia::Mask>,
    ) {
        let mut cache = self.cache.borrow_mut();

        let Ok(image) = cache.allocate(handle) else {
            return;
        };

        let width_scale = bounds.width / image.width() as f32;
        let height_scale = bounds.height / image.height() as f32;

        // The place is a part of the transform: counted in pixels of the
        // picture, it is lost when a small picture is drawn large
        let transform = transform
            .pre_translate(bounds.x, bounds.y)
            .pre_scale(width_scale, height_scale);

        // A picture as it is, on whole pixels, is copied
        let (x, y, transform) = if transform.is_translate()
            && transform.tx.fract() == 0.0
            && transform.ty.fract() == 0.0
        {
            (
                transform.tx as i32,
                transform.ty as i32,
                tiny_skia::Transform::identity(),
            )
        } else {
            (0, 0, transform)
        };

        let quality = match filter_method {
            raster::FilterMethod::Linear => tiny_skia::FilterQuality::Bilinear,
            raster::FilterMethod::Nearest => tiny_skia::FilterQuality::Nearest,
        };

        pixels.draw_pixmap(
            x,
            y,
            image,
            &tiny_skia::PixmapPaint {
                quality,
                opacity,
                ..Default::default()
            },
            transform,
            clip_mask,
        );
    }

    /// The picture laid on `bounds` (pixels of the screen), seen through
    /// `shape`. Only the shape is painted, however large the picture is.
    pub fn cut(
        &mut self,
        handle: &raster::Handle,
        filter_method: raster::FilterMethod,
        bounds: Rectangle,
        opacity: f32,
        shape: &tiny_skia::Path,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
    ) {
        let mut cache = self.cache.borrow_mut();

        let Ok(image) = cache.allocate(handle) else {
            return;
        };

        let quality = match filter_method {
            raster::FilterMethod::Linear => tiny_skia::FilterQuality::Bilinear,
            raster::FilterMethod::Nearest => tiny_skia::FilterQuality::Nearest,
        };

        let place = tiny_skia::Transform::from_row(
            bounds.width / image.width() as f32,
            0.0,
            0.0,
            bounds.height / image.height() as f32,
            bounds.x,
            bounds.y,
        );

        pixels.fill_path(
            shape,
            &tiny_skia::Paint {
                shader: tiny_skia::Pattern::new(
                    image,
                    tiny_skia::SpreadMode::Pad,
                    quality,
                    opacity,
                    place,
                ),
                anti_alias: true,
                ..Default::default()
            },
            tiny_skia::FillRule::EvenOdd,
            tiny_skia::Transform::identity(),
            clip_mask,
        );
    }

    pub fn trim_cache(&mut self) {
        self.cache.borrow_mut().trim();
    }
}

#[derive(Debug, Default)]
struct Cache {
    entries: FxHashMap<raster::Id, Result<Entry, raster::Error>>,
    hits: FxHashSet<raster::Id>,
}

impl Cache {
    pub fn allocate(
        &mut self,
        handle: &raster::Handle,
    ) -> Result<tiny_skia::PixmapRef<'_>, raster::Error> {
        let id = handle.id();
        let _ = self.hits.insert(id);

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(id) {
            // A picture that cannot be read is remembered too: it is asked for
            // in every frame
            let _ = entry.insert(Entry::load(handle));
        }

        match &self.entries[&id] {
            Ok(entry) => Ok(tiny_skia::PixmapRef::from_bytes(
                bytemuck::cast_slice(&entry.pixels),
                entry.width,
                entry.height,
            )
            .expect("Build pixmap from image bytes")),
            Err(error) => Err(error.clone()),
        }
    }

    fn trim(&mut self) {
        self.entries.retain(|key, _| self.hits.contains(key));
        self.hits.clear();
    }
}

#[derive(Debug)]
struct Entry {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

impl Entry {
    fn load(handle: &raster::Handle) -> Result<Self, raster::Error> {
        let image = graphics::image::load(handle)?;

        if image.width() == 0 || image.height() == 0 {
            return Err(raster::Error::Empty);
        }

        let pixels = image
            .pixels()
            .map(|pixel| {
                let [r, g, b, a] = pixel.0;

                bytemuck::cast(
                    tiny_skia::ColorU8::from_rgba(b, g, r, a).premultiply(),
                )
            })
            .collect();

        Ok(Self {
            width: image.width(),
            height: image.height(),
            pixels,
        })
    }
}
