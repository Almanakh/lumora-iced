#![allow(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod window;

mod engine;
mod group;
mod layer;
mod primitive;
mod settings;
mod text;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(feature = "geometry")]
pub mod geometry;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use layer::Layer;
pub use primitive::Primitive;
pub use settings::Settings;
// Lumora: the test switch of the coverage correction.
pub use text::{set_coverage_correction, set_text_hidden};

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use crate::engine::Engine;
use crate::graphics::Viewport;
use crate::graphics::compositor;
use crate::graphics::cover::{Cover, Plate, Seen};
use crate::graphics::text::{Editor, Paragraph};

/// A [`tiny-skia`] graphics renderer for [`iced`].
///
/// [`tiny-skia`]: https://github.com/RazrFalcon/tiny-skia
/// [`iced`]: https://github.com/iced-rs/iced
#[derive(Debug)]
pub struct Renderer {
    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,
    engine: Engine, // TODO: Shared engine
    // Lumora: which plates are seen.
    cover: Cover,
}

impl Renderer {
    pub fn new(default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            default_font,
            default_text_size,
            layers: layer::Stack::new(),
            engine: Engine::new(),
            cover: Cover::default(),
        }
    }

    pub fn layers(&mut self) -> &[Layer] {
        self.layers.flush();
        self.layers.as_slice()
    }

    /// The groups of [`layers`](Self::layers).
    pub fn groups(&self) -> &[graphics::layer::Group] {
        self.layers.groups()
    }

    /// Both at once.
    fn recorded(&self) -> (&[Layer], &[graphics::layer::Group]) {
        (self.layers.as_slice(), self.layers.groups())
    }

    pub fn draw(
        &mut self,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut tiny_skia::Mask,
        viewport: &Viewport,
        damage: &[Rectangle],
        background_color: Color,
    ) {
        let scale_factor = viewport.scale_factor();
        let screen =
            Rectangle::with_size(viewport.logical_size()) * scale_factor;

        self.layers.flush();

        // Lumora: only of the plates that are painted anew.
        if let Some(changed) = damage
            .iter()
            .map(|piece| whole_pixels(*piece * scale_factor))
            .reduce(|a, b| a.union(&b))
        {
            self.cover.look(
                self.layers.as_slice(),
                self.layers.groups(),
                scale_factor,
                changed,
                |layer| {
                    layer.quads.iter().map(|(quad, background)| {
                        Plate::new(quad, background.into())
                    })
                },
            );
        }

        // Lumora: the mask of the piece itself, beside the mask of a layer in it.
        let mut piece_mask = None;
        let clip_mask = &mut engine::ClipMask::new(clip_mask);

        for &damage_bounds in damage {
            // Lumora: whole pixels of the screen, outwards. At a scale of 125 % a
            // piece ended inside a pixel: its edge was blended over the old picture, not over
            // a cleared ground, and stayed as a seam.
            let damage_bounds = whole_pixels(damage_bounds * scale_factor);

            let path = tiny_skia::PathBuilder::from_rect(
                tiny_skia::Rect::from_xywh(
                    damage_bounds.x,
                    damage_bounds.y,
                    damage_bounds.width,
                    damage_bounds.height,
                )
                .expect("Create damage rectangle"),
            );

            pixels.fill_path(
                &path,
                &tiny_skia::Paint {
                    shader: tiny_skia::Shader::SolidColor(engine::into_color(
                        background_color,
                    )),
                    anti_alias: false,
                    blend_mode: tiny_skia::BlendMode::Source,
                    ..Default::default()
                },
                tiny_skia::FillRule::default(),
                tiny_skia::Transform::identity(),
                None,
            );

            let piece = engine::Piece {
                bounds: damage_bounds,
                mask: if screen.is_within(&damage_bounds) {
                    None
                } else {
                    let mask = piece_mask.get_or_insert_with(|| {
                        tiny_skia::Mask::new(
                            clip_mask.width(),
                            clip_mask.height(),
                        )
                        .expect("Create piece mask")
                    });
                    engine::ClipMask::new(mask)
                        .set(damage_bounds, damage_bounds);
                    Some(&*mask)
                },
            };

            draw_layers(
                self.layers.as_slice(),
                self.layers.groups(),
                None,
                Some(&self.cover),
                &mut self.engine,
                pixels,
                clip_mask,
                Transformation::scale(scale_factor),
                screen.union(&damage_bounds),
                piece,
            );
        }

        self.engine.trim();
    }
}

/// Draws the layers of the group `inside`, or those of the window, and the groups
/// between them. Before it was a part of [`Renderer::draw`].
#[allow(clippy::too_many_arguments)]
fn draw_layers(
    layers: &[Layer],
    groups: &[graphics::layer::Group],
    inside: Option<usize>,
    cover: Option<&Cover>,
    engine: &mut Engine,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: &mut engine::ClipMask<'_>,
    transformation: Transformation,
    screen: Rectangle,
    piece: engine::Piece<'_>,
) {
    let (mut at, last) = inside.map_or((0, layers.len()), |group| {
        (groups[group].layers.start, groups[group].layers.end)
    });
    let first = inside.map_or(0, |group| group + 1);
    let mut next = groups
        .iter()
        .enumerate()
        .skip(first)
        .take_while(|(_, group)| group.layers.start < last)
        .filter(|(_, group)| group.parent == inside);

    loop {
        let group = next.next();
        let end = group.map_or(last, |(_, group)| group.layers.start);

        for (index, layer) in layers.iter().enumerate().take(end).skip(at) {
            // Lumora: the layer on the screen, not cut by the piece; what cuts
            // what is in `Piece`.
            let Some(layer_bounds) = (layer.bounds * transformation)
                .intersection(&screen)
                .filter(|layer| {
                    whole_pixels(*layer).intersects(&piece.bounds)
                })
            else {
                continue;
            };

            clip_mask.set(layer_bounds, piece.bounds);

            if !layer.quads.is_empty() {
                let render_span = debug::render(debug::Primitive::Quad);
                for (number, (quad, background)) in
                    layer.quads.iter().enumerate()
                {
                    engine.draw_quad(
                        quad,
                        background,
                        cover.map_or(Seen::Whole, |cover| {
                            cover.seen(index, number)
                        }),
                        transformation,
                        pixels,
                        clip_mask,
                        layer_bounds,
                        piece,
                    );
                }
                render_span.finish();
            }

            if !layer.primitives.is_empty() {
                let render_span = debug::render(debug::Primitive::Triangle);

                for group in &layer.primitives {
                    let Some(group_bounds) = (group.clip_bounds()
                        * transformation)
                        .intersection(&layer_bounds)
                    else {
                        continue;
                    };

                    if !whole_pixels(group_bounds)
                        .intersects(&piece.bounds)
                    {
                        continue;
                    }

                    clip_mask.set(group_bounds, piece.bounds);

                    for primitive in group.as_slice() {
                        engine.draw_primitive(
                            primitive,
                            transformation
                                * group.transformation(),
                            pixels,
                            clip_mask,
                            group_bounds,
                            piece,
                        );
                    }

                    clip_mask.set(layer_bounds, piece.bounds);
                }

                render_span.finish();
            }

            if !layer.images.is_empty() {
                let render_span = debug::render(debug::Primitive::Image);

                for image in &layer.images {
                    engine.draw_image(
                        image,
                        transformation,
                        pixels,
                        clip_mask,
                        layer_bounds,
                        piece,
                    );
                }

                render_span.finish();
            }

            if !layer.text.is_empty() {
                let render_span = debug::render(debug::Primitive::Image);

                for group in &layer.text {
                    for text in group.as_slice() {
                        engine.draw_text(
                            text,
                            transformation
                                * group.transformation(),
                            pixels,
                            clip_mask,
                            layer_bounds,
                            piece,
                        );
                    }
                }

                render_span.finish();
            }
        }

        let Some((number, group)) = group else {
            break;
        };
        draw_group(
            layers,
            groups,
            number,
            engine,
            pixels,
            transformation,
            piece.bounds,
        );
        at = group.layers.end;
    }
}

/// Draws a group on a picture of its own and lays it in the piece `piece`.
fn draw_group(
    layers: &[Layer],
    groups: &[graphics::layer::Group],
    number: usize,
    engine: &mut Engine,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    transformation: Transformation,
    piece: Rectangle,
) {
    let this = &groups[number];
    let area = graphics::layer::area(layers, groups, number);
    let screen = Rectangle::with_size(Size::new(
        pixels.width() as f32,
        pixels.height() as f32,
    ));
    let clip = snapped(this.clip * transformation);

    let Some(place) = whole_pixels(area.painted * transformation)
        .intersection(&piece)
        .and_then(|place| place.intersection(&clip))
        .and_then(|place| place.intersection(&screen))
    else {
        return;
    };

    let effect = this.on_screen(transformation);
    let Some(back) = effect.transform.inverse() else {
        return;
    };

    // Only what is seen in `place` is drawn: a group may be larger than the window. A round corner is
    // smoothed differently where the edge of a picture crosses it, so the edge is kept a little away.
    const AWAY: f32 = 4.0;
    let seen = back
        .around_bounds(place)
        .expand(effect.filter.reach() + AWAY);
    let content = area
        .content
        .map(|content| whole_pixels(content * transformation))
        .and_then(|content| content.intersection(&whole_pixels(seen)))
        .and_then(|content| {
            let mut picture = tiny_skia::Pixmap::new(
                content.width as u32,
                content.height as u32,
            )?;
            let mut mask =
                tiny_skia::Mask::new(picture.width(), picture.height())?;
            let whole = Rectangle::with_size(content.size());

            draw_layers(
                layers,
                groups,
                Some(number),
                None,
                engine,
                &mut picture.as_mut(),
                &mut engine::ClipMask::new(&mut mask),
                Transformation::translate(-content.x, -content.y)
                    * transformation,
                whole,
                engine::Piece {
                    bounds: whole,
                    mask: None,
                },
            );

            Some(group::Picture::content(
                picture,
                content.position(),
                &effect.filter,
            ))
        });

    let backdrop = if effect.backdrop.is_none() {
        None
    } else {
        group::Picture::backdrop(
            pixels.as_ref(),
            effect.transform.around_bounds(effect.bounds),
            place,
            &effect.backdrop,
        )
    };

    group::lay(pixels, place, &effect, content.as_ref(), backdrop.as_ref());
}

/// The whole pixels a graphics card cuts a layer by.
fn snapped(bounds: Rectangle) -> Rectangle {
    let (left, top) = (bounds.x.round(), bounds.y.round());

    Rectangle {
        x: left,
        y: top,
        width: (bounds.x + bounds.width).round() - left,
        height: (bounds.y + bounds.height).round() - top,
    }
}

/// The smallest rectangle of whole pixels around `bounds`.
pub(crate) fn whole_pixels(bounds: Rectangle) -> Rectangle {
    let (left, top) = (bounds.x.floor(), bounds.y.floor());
    Rectangle {
        x: left,
        y: top,
        width: (bounds.x + bounds.width).ceil() - left,
        height: (bounds.y + bounds.height).ceil() - top,
    }
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_group(&mut self, group: renderer::Group) {
        self.layers.push_group(group);
    }

    fn end_group(&mut self) {
        self.layers.pop_group();
    }

    fn start_kept(&mut self) {
        self.layers.push_kept();
    }

    fn end_kept(&mut self) -> Option<renderer::Kept> {
        Some(self.layers.pop_kept())
    }

    fn draw_kept(&mut self, kept: &renderer::Kept) -> bool {
        self.layers.reuse(kept)
    }

    fn place(&self) -> Option<renderer::Place> {
        Some(self.layers.place())
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(
        &mut self,
        quad: renderer::Quad,
        background: impl Into<Background>,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
    }

    fn allocate_image(
        &mut self,
        _handle: &core::image::Handle,
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>)
        + Send
        + 'static,
    ) {
        #[cfg(feature = "image")]
        #[allow(unsafe_code)]
        // TODO: Concurrency
        callback(self.engine.raster_pipeline.load(_handle));

        #[cfg(not(feature = "image"))]
        callback(Err(core::image::Error::Unsupported));
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::with_name("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn default_font(&self) -> Self::Font {
        self.default_font
    }

    fn default_size(&self) -> Pixels {
        self.default_text_size
    }

    fn fill_paragraph(
        &mut self,
        text: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();

        layer.draw_paragraph(
            text,
            position,
            color,
            clip_bounds,
            transformation,
        );
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(
                    primitives,
                    clip_bounds,
                    transformation,
                );

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(
                    cache.primitives,
                    cache.clip_bounds,
                    transformation,
                );

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(
                    cache.text,
                    cache.clip_bounds,
                    transformation,
                );
            }
        }
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: graphics::Mesh) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: iced_graphics::mesh::Cache) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.engine.raster_pipeline.load(handle)
    }

    fn measure_image(
        &self,
        handle: &Self::Handle,
    ) -> Option<crate::core::Size<u32>> {
        self.engine.raster_pipeline.dimensions(handle)
    }

    fn draw_image(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(
        &self,
        handle: &core::svg::Handle,
    ) -> crate::core::Size<u32> {
        self.engine.vector_pipeline.viewport_dimensions(handle)
    }

    fn draw_svg(
        &mut self,
        svg: core::Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl compositor::Default for Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| {
            !["tiny-skia", "tiny_skia"].contains(&backend)
        }) {
            return None;
        }

        Some(Self::new(default_font, default_text_size))
    }

    fn name(&self) -> String {
        "tiny-skia".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        let viewport = Viewport::with_physical_size(size, scale_factor);

        window::compositor::screenshot(self, &viewport, background_color)
    }
}
