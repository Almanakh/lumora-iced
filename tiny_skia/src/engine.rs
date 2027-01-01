use crate::Primitive;
use crate::core::renderer::Quad;
use crate::core::{
    Background, Color, Gradient, Radians, Rectangle, Shadow, Size,
    Transformation, Vector,
};
use crate::graphics::cover::{self, Fill, Plate, Seen};
use crate::graphics::{Image, Text};
use crate::text;

use std::ops::Range;

/// The piece of the screen under repair. What is drawn into it is cut by it
/// and by the layer apart: whether the layer cuts an item is asked of the whole layer, as when the
/// whole screen is drawn. Upstream asked the layer already cut by the piece, and an item that fits
/// its layer lost the pixels its smooth edge lays past an edge of the layer inside a pixel: the old
/// picture stayed there as a line.
#[derive(Clone, Copy)]
pub struct Piece<'a> {
    /// Whole pixels.
    pub bounds: Rectangle,
    /// `bounds`, filled; `None` — the whole screen, nothing to cut.
    pub mask: Option<&'a tiny_skia::Mask>,
}

impl Piece<'_> {
    /// How far past its box an item may paint: the smooth edge, the overhang of a letter.
    const SPILL: f32 = 2.0;

    /// Whether an item in the box `item`, cut by `clip`, paints anything in the piece.
    fn meets(&self, item: Rectangle, clip: Rectangle) -> bool {
        clip.intersects(&item)
            && self.bounds.intersects(&item.expand(Self::SPILL))
    }

    /// What cuts an item in the box `item`: `clip_mask` (`clip` inside the piece), the piece
    /// alone, or nothing.
    fn mask<'a>(
        &'a self,
        item: Rectangle,
        clip: Rectangle,
        clip_mask: &'a tiny_skia::Mask,
    ) -> Option<&'a tiny_skia::Mask> {
        if !item.is_within(&clip) {
            Some(clip_mask)
        } else if item.expand(Self::SPILL).is_within(&self.bounds) {
            None
        } else {
            self.mask
        }
    }

    /// [`Self::mask`] of a picture in the box `picture`, turned by `rotation`,
    /// which is also cut by its own `place`; `None` — nothing of it is to be drawn. Upstream did not
    /// read the place (their `5ae0ee72` does): a picture larger than its place came out of it.
    #[cfg(any(feature = "image", feature = "svg"))]
    fn cut<'a>(
        &'a self,
        picture: Rectangle,
        rotation: crate::core::Radians,
        place: Rectangle,
        layer: Rectangle,
        clip_mask: &'a mut ClipMask<'_>,
    ) -> Option<Option<&'a tiny_skia::Mask>> {
        // An error of rounding is not a cut.
        const NEAR: f32 = 0.01;
        let turned = picture.rotate(rotation);

        if turned.is_within(&place.expand(NEAR)) {
            return self
                .meets(picture, layer)
                .then(|| self.mask(picture, layer, clip_mask));
        }

        let cut = place.intersection(&layer)?;
        self.meets(turned, cut).then(|| {
            clip_mask.set(cut, self.bounds);
            Some(&**clip_mask)
        })
    }
}

#[derive(Debug)]
pub struct Engine {
    text_pipeline: text::Pipeline,

    #[cfg(feature = "image")]
    pub(crate) raster_pipeline: crate::raster::Pipeline,
    #[cfg(feature = "svg")]
    pub(crate) vector_pipeline: crate::vector::Pipeline,
}

impl Engine {
    pub fn new() -> Self {
        Self {
            text_pipeline: text::Pipeline::new(),
            #[cfg(feature = "image")]
            raster_pipeline: crate::raster::Pipeline::new(),
            #[cfg(feature = "svg")]
            vector_pipeline: crate::vector::Pipeline::new(),
        }
    }

    pub fn draw_quad(
        &mut self,
        quad: &Quad,
        background: &Background,
        seen: Seen<'_>,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut ClipMask<'_>,
        clip_bounds: Rectangle,
        piece: Piece<'_>,
    ) {
        // Lumora: it is under other plates.
        if seen == Seen::Nothing {
            return;
        }

        let physical_bounds = quad.bounds * transformation;

        // Lumora: with its shadow — a piece with only the halo of a quad in it was
        // cleared and the halo not drawn back.
        if !clip_bounds.intersects(&physical_bounds)
            || !piece.meets(
                crate::layer::painted_bounds(quad) * transformation,
                clip_bounds,
            )
        {
            return;
        }

        // Lumora: the mask of the layer, kept for the shadow below.
        let layer_mask: &tiny_skia::Mask = clip_mask;

        let clip_mask = piece.mask(physical_bounds, clip_bounds, layer_mask);

        let transform = into_transform(transformation);

        // Make sure the border radius is not larger than the bounds
        let border_width = quad
            .border
            .width
            .min(quad.bounds.width / 2.0)
            .min(quad.bounds.height / 2.0);

        let mut fill_border_radius = <[f32; 4]>::from(quad.border.radius);

        for radius in &mut fill_border_radius {
            *radius = (*radius)
                .min(quad.bounds.width / 2.0)
                .min(quad.bounds.height / 2.0);
        }

        let path = rounded_rectangle(quad.bounds, fill_border_radius);

        let shadow = quad.shadow;

        if shadow.color.a > 0.0 {
            let shadow_bounds = Rectangle {
                x: quad.bounds.x + shadow.offset.x - shadow.blur_radius,
                y: quad.bounds.y + shadow.offset.y - shadow.blur_radius,
                width: quad.bounds.width + shadow.blur_radius * 2.0,
                height: quad.bounds.height + shadow.blur_radius * 2.0,
            } * transformation;

            let radii = fill_border_radius
                .into_iter()
                .map(|radius| radius * transformation.scale_factor())
                .collect::<Vec<_>>();
            let (x, y, width, height) = (
                shadow_bounds.x as u32,
                shadow_bounds.y as u32,
                shadow_bounds.width as u32,
                shadow_bounds.height as u32,
            );
            // Lumora: only the pixels of the shadow inside the layer are worked
            // out — the rest is cut by its mask anyway. A frame has many small layers (a word in
            // a cut row, a lifted plate), and upstream worked out the whole shadow of a panel
            // for each of them. Each pixel is the same as before.
            let (x, y, width, height) = {
                let cut = crate::whole_pixels(clip_bounds)
                    .intersection(&piece.bounds)
                    .unwrap_or_default();
                let left = x.max(cut.x.max(0.0) as u32);
                let top = y.max(cut.y.max(0.0) as u32);
                let right =
                    (x + width).min((cut.x + cut.width).max(0.0) as u32);
                let bottom =
                    (y + height).min((cut.y + cut.height).max(0.0) as u32);
                (
                    left,
                    top,
                    right.saturating_sub(left),
                    bottom.saturating_sub(top),
                )
            };
            let colors = shadow_pixels(
                (x..x + width, y..y + height),
                physical_bounds,
                shadow,
                transformation.scale_factor(),
                &radii,
            );

            if let Some(pixmap) = tiny_skia::IntSize::from_wh(width, height)
                .and_then(|size| {
                    tiny_skia::Pixmap::from_vec(
                        bytemuck::cast_vec(colors),
                        size,
                    )
                })
            {
                // Lumora: the shadow is cut by the layer like the quad (upstream
                // draws it with no mask, so a halo spilled past the edge of a clipping list).
                let shadow_mask =
                    piece.mask(shadow_bounds, clip_bounds, layer_mask);
                pixels.draw_pixmap(
                    x as i32,
                    y as i32,
                    pixmap.as_ref(),
                    &tiny_skia::PixmapPaint::default(),
                    tiny_skia::Transform::default(),
                    shadow_mask,
                );
            }
        }

        // Lumora: a plate without a fill is its border alone, and what is hidden of a fill is
        // not painted.
        let fill = Fill::from(background);
        if fill != Fill::Clear
            && let Some(path) = path.clone().transform(transform)
            && let Some(path) = match seen {
                Seen::Pieces(pieces) => with_holes(
                    path,
                    Plate {
                        border: 0.0,
                        ..Plate::new(quad, fill)
                    }
                    .inside(transformation.scale_factor()),
                    pieces,
                ),
                _ => Some(path),
            }
        {
            pixels.fill_path(
                &path,
                &tiny_skia::Paint {
                    shader: match background {
                        Background::Color(color) => {
                            tiny_skia::Shader::SolidColor(into_color(*color))
                        }
                        Background::Gradient(Gradient::Linear(linear)) => {
                            let (start, end) =
                                linear.angle.to_distance(&quad.bounds);

                            let stops: Vec<tiny_skia::GradientStop> = linear
                                .stops
                                .into_iter()
                                .flatten()
                                .map(|stop| {
                                    tiny_skia::GradientStop::new(
                                        stop.offset,
                                        tiny_skia::Color::from_rgba(
                                            stop.color.b,
                                            stop.color.g,
                                            stop.color.r,
                                            stop.color.a,
                                        )
                                        .expect("Create color"),
                                    )
                                })
                                .collect();

                            tiny_skia::LinearGradient::new(
                                tiny_skia::Point {
                                    x: start.x,
                                    y: start.y,
                                },
                                tiny_skia::Point { x: end.x, y: end.y },
                                if stops.is_empty() {
                                    vec![tiny_skia::GradientStop::new(
                                        0.0,
                                        tiny_skia::Color::BLACK,
                                    )]
                                } else {
                                    stops
                                },
                                tiny_skia::SpreadMode::Pad,
                                transform,
                            )
                            .expect("Create linear gradient")
                        }
                    },
                    anti_alias: true,
                    ..tiny_skia::Paint::default()
                },
                tiny_skia::FillRule::EvenOdd,
                tiny_skia::Transform::identity(),
                clip_mask,
            );
        }

        if border_width > 0.0 {
            // Border path is offset by half the border width
            let border_bounds = Rectangle {
                x: quad.bounds.x + border_width / 2.0,
                y: quad.bounds.y + border_width / 2.0,
                width: quad.bounds.width - border_width,
                height: quad.bounds.height - border_width,
            };

            // Make sure the border radius is correct
            let mut border_radius = <[f32; 4]>::from(quad.border.radius);
            let mut is_simple_border = true;

            for radius in &mut border_radius {
                *radius = if *radius == 0.0 {
                    // Path should handle this fine
                    0.0
                } else if *radius > border_width / 2.0 {
                    *radius - border_width / 2.0
                } else {
                    is_simple_border = false;
                    0.0
                }
                .min(border_bounds.width / 2.0)
                .min(border_bounds.height / 2.0);
            }

            // Stroking a path works well in this case
            if is_simple_border {
                let border_path =
                    rounded_rectangle(border_bounds, border_radius);

                pixels.stroke_path(
                    &border_path,
                    &tiny_skia::Paint {
                        shader: tiny_skia::Shader::SolidColor(into_color(
                            quad.border.color,
                        )),
                        anti_alias: true,
                        ..tiny_skia::Paint::default()
                    },
                    &tiny_skia::Stroke {
                        width: border_width,
                        ..tiny_skia::Stroke::default()
                    },
                    transform,
                    clip_mask,
                );
            } else {
                // The inner edge of a border thicker than its corner is sharp:
                // no stroke draws that, so what is between the edges is filled
                let mut ring = tiny_skia::PathBuilder::new();
                ring.push_path(&path);

                let inner = quad.bounds.shrink(border_width);

                if inner.width > 0.0 && inner.height > 0.0 {
                    ring.push_path(&rounded_rectangle(
                        inner,
                        fill_border_radius
                            .map(|radius| (radius - border_width).max(0.0)),
                    ));
                }

                if let Some(ring) = ring.finish() {
                    pixels.fill_path(
                        &ring,
                        &tiny_skia::Paint {
                            shader: tiny_skia::Shader::SolidColor(into_color(
                                quad.border.color,
                            )),
                            anti_alias: true,
                            ..tiny_skia::Paint::default()
                        },
                        tiny_skia::FillRule::EvenOdd,
                        transform,
                        clip_mask,
                    );
                }
            }
        }
    }

    pub fn draw_text(
        &mut self,
        text: &Text,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut ClipMask<'_>,
        clip_bounds: Rectangle,
        piece: Piece<'_>,
    ) {
        // Lumora: a test draws the ground under the words (`set_text_hidden`).
        if crate::text::hidden() {
            return;
        }
        match text {
            Text::Paragraph {
                paragraph,
                position,
                color,
                clip_bounds: local_clip_bounds,
                transformation: local_transformation,
            } => {
                let transformation = transformation * *local_transformation;
                let Some(clip_bounds) = clip_bounds
                    .intersection(&(*local_clip_bounds * transformation))
                else {
                    return;
                };

                let physical_bounds =
                    Rectangle::new(*position, paragraph.min_bounds)
                        * transformation;

                if !piece.meets(physical_bounds, clip_bounds) {
                    return;
                }

                if !physical_bounds.is_within(&clip_bounds) {
                    clip_mask.set(clip_bounds, piece.bounds);
                }
                let clip_mask =
                    piece.mask(physical_bounds, clip_bounds, clip_mask);

                let seen =
                    clip_bounds.intersection(&piece.bounds).unwrap_or_default();

                self.text_pipeline.draw_paragraph(
                    paragraph,
                    *position,
                    *color,
                    pixels,
                    clip_mask,
                    seen,
                    transformation,
                );
            }
            Text::Editor {
                editor,
                position,
                color,
                clip_bounds: local_clip_bounds,
                transformation: local_transformation,
            } => {
                let transformation = transformation * *local_transformation;
                let Some(clip_bounds) = clip_bounds
                    .intersection(&(*local_clip_bounds * transformation))
                else {
                    return;
                };

                let physical_bounds =
                    Rectangle::new(*position, editor.bounds) * transformation;

                if !piece.meets(physical_bounds, clip_bounds) {
                    return;
                }

                // The last line may be taller than what is left for it.
                clip_mask.set(clip_bounds, piece.bounds);

                let seen =
                    clip_bounds.intersection(&piece.bounds).unwrap_or_default();

                self.text_pipeline.draw_editor(
                    editor,
                    *position,
                    *color,
                    pixels,
                    Some(clip_mask),
                    seen,
                    transformation,
                );
            }
            Text::Cached {
                content,
                bounds,
                color,
                size,
                line_height,
                font,
                align_x,
                align_y,
                shaping,
                clip_bounds: local_clip_bounds,
            } => {
                let physical_bounds = *local_clip_bounds * transformation;

                if !piece.meets(physical_bounds, clip_bounds) {
                    return;
                }

                if !physical_bounds.is_within(&clip_bounds) {
                    clip_mask.set(clip_bounds, piece.bounds);
                }
                let clip_mask =
                    piece.mask(physical_bounds, clip_bounds, clip_mask);

                let seen =
                    clip_bounds.intersection(&piece.bounds).unwrap_or_default();

                self.text_pipeline.draw_cached(
                    content,
                    *bounds,
                    *color,
                    *size,
                    *line_height,
                    *font,
                    *align_x,
                    *align_y,
                    *shaping,
                    pixels,
                    clip_mask,
                    seen,
                    transformation,
                );
            }
            Text::Raw {
                raw,
                transformation: local_transformation,
            } => {
                let Some(buffer) = raw.buffer.upgrade() else {
                    return;
                };

                let transformation = transformation * *local_transformation;
                let (width, height) = buffer.size();

                let physical_bounds = Rectangle::new(
                    raw.position,
                    Size::new(
                        width.unwrap_or(clip_bounds.width),
                        height.unwrap_or(clip_bounds.height),
                    ),
                ) * transformation;

                if !piece.meets(physical_bounds, clip_bounds) {
                    return;
                }

                let clip_mask =
                    piece.mask(physical_bounds, clip_bounds, clip_mask);

                let seen =
                    clip_bounds.intersection(&piece.bounds).unwrap_or_default();

                self.text_pipeline.draw_raw(
                    &buffer,
                    raw.position,
                    raw.color,
                    pixels,
                    clip_mask,
                    seen,
                    transformation,
                );
            }
        }
    }

    pub fn draw_primitive(
        &mut self,
        primitive: &Primitive,
        transformation: Transformation,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut ClipMask<'_>,
        clip_bounds: Rectangle,
        piece: Piece<'_>,
    ) {
        match primitive {
            Primitive::Fill { path, paint, rule } => {
                let physical_bounds = {
                    let bounds = path.bounds();

                    Rectangle {
                        x: bounds.x(),
                        y: bounds.y(),
                        width: bounds.width(),
                        height: bounds.height(),
                    } * transformation
                };

                if !piece.meets(physical_bounds, clip_bounds) {
                    return;
                }

                let clip_mask =
                    piece.mask(physical_bounds, clip_bounds, clip_mask);

                pixels.fill_path(
                    path,
                    paint,
                    *rule,
                    into_transform(transformation),
                    clip_mask,
                );
            }
            Primitive::Stroke {
                path,
                paint,
                stroke,
            } => {
                let physical_bounds = {
                    let bounds = path.bounds();

                    Rectangle {
                        x: bounds.x() - stroke.width / 2.0,
                        y: bounds.y() - stroke.width / 2.0,
                        width: bounds.width() + stroke.width,
                        height: bounds.height() + stroke.width,
                    } * transformation
                };

                if !piece.meets(physical_bounds, clip_bounds) {
                    return;
                }

                let clip_mask =
                    piece.mask(physical_bounds, clip_bounds, clip_mask);

                pixels.stroke_path(
                    path,
                    paint,
                    stroke,
                    into_transform(transformation),
                    clip_mask,
                );
            }
        }
    }

    pub fn draw_image(
        &mut self,
        image: &Image,
        _transformation: Transformation,
        _pixels: &mut tiny_skia::PixmapMut<'_>,
        _clip_mask: &mut ClipMask<'_>,
        _clip_bounds: Rectangle,
        _piece: Piece<'_>,
    ) {
        match image {
            #[cfg(feature = "image")]
            Image::Raster {
                image,
                bounds,
                clip_bounds,
            } => {
                let physical_bounds = *bounds * _transformation;

                // Lumora: a picture cut with round corners, as `iced_wgpu` draws it:
                // the place it is cut to and its radius. Upstream reads neither.
                if <[f32; 4]>::from(image.border_radius)
                    .iter()
                    .any(|r| *r > 0.0)
                {
                    let cut = *clip_bounds * _transformation;

                    if let Some(shape) = cut.intersection(&physical_bounds)
                        && _piece.meets(shape, _clip_bounds)
                    {
                        let clip_mask =
                            _piece.mask(shape, _clip_bounds, _clip_mask);
                        let limit = cut.width.min(cut.height) / 2.0;
                        let [top_left, top_right, bottom_right, bottom_left] =
                            <[f32; 4]>::from(image.border_radius).map(|r| {
                                (r * _transformation.scale_factor()).min(limit)
                            });
                        // A cut that sticks out of the picture ends there in a
                        // straight line: its round corners are further out.
                        // Lumora: not by an error of rounding: a
                        // canvas turns the place of its picture by an angle of 0.
                        const NEAR: f32 = 0.01;
                        let left = cut.x + NEAR >= physical_bounds.x;
                        let top = cut.y + NEAR >= physical_bounds.y;
                        let right = cut.x + cut.width
                            <= physical_bounds.x + physical_bounds.width + NEAR;
                        let bottom = cut.y + cut.height
                            <= physical_bounds.y
                                + physical_bounds.height
                                + NEAR;
                        let own = |r: f32, is: bool| if is { r } else { 0.0 };
                        let radii = [
                            own(top_left, top && left),
                            own(top_right, top && right),
                            own(bottom_right, bottom && right),
                            own(bottom_left, bottom && left),
                        ];

                        self.raster_pipeline.cut(
                            &image.handle,
                            image.filter_method,
                            physical_bounds,
                            image.opacity,
                            &rounded_rectangle(shape, radii),
                            _pixels,
                            clip_mask,
                        );
                    }

                    return;
                }

                // On whole pixels, as `iced_wgpu` puts it
                let snap = |place: Rectangle| {
                    if image.snap && image.rotation == Radians(0.0) {
                        crate::snapped(place)
                    } else {
                        place
                    }
                };
                let physical_bounds = snap(physical_bounds);

                let Some(clip_mask) = _piece.cut(
                    physical_bounds,
                    image.rotation,
                    snap(*clip_bounds * _transformation),
                    _clip_bounds,
                    _clip_mask,
                ) else {
                    return;
                };

                let center = physical_bounds.center();
                let transform = tiny_skia::Transform::from_rotate_at(
                    f32::from(image.rotation).to_degrees(),
                    center.x,
                    center.y,
                );

                self.raster_pipeline.draw(
                    &image.handle,
                    image.filter_method,
                    physical_bounds,
                    image.opacity,
                    _pixels,
                    transform,
                    clip_mask,
                );
                _clip_mask.set(_clip_bounds, _piece.bounds);
            }
            #[cfg(feature = "svg")]
            Image::Vector {
                svg,
                bounds,
                clip_bounds,
            } => {
                let physical_bounds = *bounds * _transformation;

                let Some(clip_mask) = _piece.cut(
                    physical_bounds,
                    svg.rotation,
                    *clip_bounds * _transformation,
                    _clip_bounds,
                    _clip_mask,
                ) else {
                    return;
                };

                let center = physical_bounds.center();
                let radians = f32::from(svg.rotation);

                let transform = into_transform(_transformation).post_rotate_at(
                    radians.to_degrees(),
                    center.x,
                    center.y,
                );

                self.vector_pipeline.draw(
                    &svg.handle,
                    svg.color,
                    *bounds,
                    svg.opacity,
                    _pixels,
                    transform,
                    clip_mask,
                );
                _clip_mask.set(_clip_bounds, _piece.bounds);
            }
            #[cfg(not(feature = "image"))]
            Image::Raster { .. } => {
                log::warn!(
                    "Unsupported primitive in `iced_tiny_skia`: {image:?}",
                );
            }
            #[cfg(not(feature = "svg"))]
            Image::Vector { .. } => {
                log::warn!(
                    "Unsupported primitive in `iced_tiny_skia`: {image:?}",
                );
            }
        }
    }

    pub fn trim(&mut self) {
        self.text_pipeline.trim_cache();

        #[cfg(feature = "image")]
        self.raster_pipeline.trim_cache();

        #[cfg(feature = "svg")]
        self.vector_pipeline.trim_cache();
    }
}

pub fn into_color(color: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba(color.b, color.g, color.r, color.a)
        .expect("Convert color from iced to tiny_skia")
}

fn into_transform(transformation: Transformation) -> tiny_skia::Transform {
    let translation = transformation.translation();

    tiny_skia::Transform {
        sx: transformation.scale_factor(),
        kx: 0.0,
        ky: 0.0,
        sy: transformation.scale_factor(),
        tx: translation.x,
        ty: translation.y,
    }
}

/// `path` with holes in it, so that of `inside`, whole pixels inside of the path,
/// only `pieces` are filled.
fn with_holes(
    path: tiny_skia::Path,
    inside: Rectangle,
    pieces: &[Rectangle],
) -> Option<tiny_skia::Path> {
    let mut holes = vec![inside];
    for piece in pieces {
        let mut left = Vec::with_capacity(holes.len() + 3);
        cover::without(&holes, piece, &mut left);
        holes = left;
    }

    let mut whole = tiny_skia::PathBuilder::new();
    whole.push_path(&path);
    for hole in holes {
        if let Some(hole) = tiny_skia::Rect::from_xywh(
            hole.x,
            hole.y,
            hole.width,
            hole.height,
        ) {
            whole.push_rect(hole);
        }
    }

    whole.finish()
}

fn rounded_rectangle(
    bounds: Rectangle,
    border_radius: [f32; 4],
) -> tiny_skia::Path {
    let [top_left, top_right, bottom_right, bottom_left] = border_radius;

    if top_left == 0.0
        && top_right == 0.0
        && bottom_right == 0.0
        && bottom_left == 0.0
    {
        return tiny_skia::PathBuilder::from_rect(
            tiny_skia::Rect::from_xywh(
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
            )
            .expect("Build quad rectangle"),
        );
    }

    if top_left == top_right
        && top_left == bottom_right
        && top_left == bottom_left
        && top_left == bounds.width / 2.0
        && top_left == bounds.height / 2.0
    {
        return tiny_skia::PathBuilder::from_circle(
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
            top_left,
        )
        .expect("Build circle path");
    }

    let mut builder = tiny_skia::PathBuilder::new();

    builder.move_to(bounds.x + top_left, bounds.y);
    builder.line_to(bounds.x + bounds.width - top_right, bounds.y);

    if top_right > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bounds.width - top_right,
            bounds.y,
            bounds.x + bounds.width,
            bounds.y + top_right,
            top_right,
        );
    }

    maybe_line_to(
        &mut builder,
        bounds.x + bounds.width,
        bounds.y + bounds.height - bottom_right,
    );

    if bottom_right > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bounds.width,
            bounds.y + bounds.height - bottom_right,
            bounds.x + bounds.width - bottom_right,
            bounds.y + bounds.height,
            bottom_right,
        );
    }

    maybe_line_to(
        &mut builder,
        bounds.x + bottom_left,
        bounds.y + bounds.height,
    );

    if bottom_left > 0.0 {
        arc_to(
            &mut builder,
            bounds.x + bottom_left,
            bounds.y + bounds.height,
            bounds.x,
            bounds.y + bounds.height - bottom_left,
            bottom_left,
        );
    }

    maybe_line_to(&mut builder, bounds.x, bounds.y + top_left);

    if top_left > 0.0 {
        arc_to(
            &mut builder,
            bounds.x,
            bounds.y + top_left,
            bounds.x + top_left,
            bounds.y,
            top_left,
        );
    }

    builder.finish().expect("Build rounded rectangle path")
}

fn maybe_line_to(path: &mut tiny_skia::PathBuilder, x: f32, y: f32) {
    if path.last_point() != Some(tiny_skia::Point { x, y }) {
        path.line_to(x, y);
    }
}

fn arc_to(
    path: &mut tiny_skia::PathBuilder,
    x_from: f32,
    y_from: f32,
    x_to: f32,
    y_to: f32,
    radius: f32,
) {
    let svg_arc = kurbo::SvgArc {
        from: kurbo::Point::new(f64::from(x_from), f64::from(y_from)),
        to: kurbo::Point::new(f64::from(x_to), f64::from(y_to)),
        radii: kurbo::Vec2::new(f64::from(radius), f64::from(radius)),
        x_rotation: 0.0,
        large_arc: false,
        sweep: true,
    };

    match kurbo::Arc::from_svg_arc(&svg_arc) {
        Some(arc) => {
            arc.to_cubic_beziers(0.1, |p1, p2, p| {
                path.cubic_to(
                    p1.x as f32,
                    p1.y as f32,
                    p2.x as f32,
                    p2.y as f32,
                    p.x as f32,
                    p.y as f32,
                );
            });
        }
        None => {
            path.line_to(x_to, y_to);
        }
    }
}

/// The pixels of the shadow of a plate with `bounds` (pixels of the screen) in
/// the given columns and rows.
///
/// Only a corner has to be counted pixel by pixel. Beside the corners a row is
/// one color in its middle, and between them all the rows are the same. That is
/// counted once and copied, and the pixels are those of the plain count.
fn shadow_pixels(
    (columns, rows): (Range<u32>, Range<u32>),
    bounds: Rectangle,
    shadow: Shadow,
    scale: f32,
    radii: &[f32],
) -> Vec<tiny_skia::PremultipliedColorU8> {
    let (half_width, half_height) = (bounds.width / 2.0, bounds.height / 2.0);

    let Some(size) = tiny_skia::Size::from_wh(half_width, half_height) else {
        return Vec::new();
    };

    let blur_radius = shadow.blur_radius * scale;
    let color = into_color(shadow.color);

    let color_at = |to_center: Vector| {
        let distance = rounded_box_sdf(to_center, size, radii).max(0.0);

        let mut color = color;
        color.apply_opacity(
            1.0 - smoothstep(-blur_radius, blur_radius, distance),
        );
        color.to_color_u8().premultiply()
    };

    let largest = radii.iter().copied().fold(0.0, f32::max);
    let is_middle =
        |to_center: f32, half: f32| to_center.abs() - half + largest <= 0.0;

    let width = columns.len();
    let mut pixels = Vec::with_capacity(width * rows.len());
    // Corners may differ, so the two halves of a plate do as well
    let mut middle_rows = [None; 2];

    for y in rows {
        let to_center_y =
            y as f32 - bounds.y - (shadow.offset.y * scale) - half_height;

        if is_middle(to_center_y, half_height) {
            let half = &mut middle_rows[usize::from(to_center_y > 0.0)];

            if let Some(start) = *half {
                pixels.extend_from_within(start..start + width);
                continue;
            }

            *half = Some(pixels.len());
        }

        let mut middles = [None; 2];

        for x in columns.clone() {
            let to_center_x =
                x as f32 - bounds.x - (shadow.offset.x * scale) - half_width;
            let to_center = Vector::new(to_center_x, to_center_y);

            pixels.push(if is_middle(to_center_x, half_width) {
                *middles[usize::from(to_center_x > 0.0)]
                    .get_or_insert_with(|| color_at(to_center))
            } else {
                color_at(to_center)
            });
        }
    }

    pixels
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);

    x * x * (3.0 - 2.0 * x)
}

fn rounded_box_sdf(
    to_center: Vector,
    size: tiny_skia::Size,
    radii: &[f32],
) -> f32 {
    let radius = match (to_center.x > 0.0, to_center.y > 0.0) {
        (true, true) => radii[2],
        (true, false) => radii[1],
        (false, true) => radii[3],
        (false, false) => radii[0],
    };

    let x = (to_center.x.abs() - size.width() + radius).max(0.0);
    let y = (to_center.y.abs() - size.height() + radius).max(0.0);

    (x.powf(2.0) + y.powf(2.0)).sqrt() - radius
}

/// The mask of a layer, and what is filled in it: the next layer clears that
/// place alone. Upstream cleared the whole window for every layer and for every group in it, 255
/// times in a full frame of the program.
pub struct ClipMask<'a> {
    mask: &'a mut tiny_skia::Mask,
    /// `None` — nothing.
    filled: Option<Rectangle>,
}

impl<'a> ClipMask<'a> {
    pub fn new(mask: &'a mut tiny_skia::Mask) -> Self {
        mask.clear();
        Self { mask, filled: None }
    }

    /// `bounds` inside the piece `piece`; nothing in common — an empty mask.
    pub fn set(&mut self, bounds: Rectangle, piece: Rectangle) {
        let bounds = bounds.intersection(&piece);
        if self.filled == bounds {
            return;
        }

        self.empty();

        let Some(bounds) = bounds else {
            return;
        };

        let path = {
            let mut builder = tiny_skia::PathBuilder::new();
            builder.push_rect(
                tiny_skia::Rect::from_xywh(
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                )
                .unwrap(),
            );

            builder.finish().unwrap()
        };

        self.mask.fill_path(
            &path,
            tiny_skia::FillRule::EvenOdd,
            false,
            tiny_skia::Transform::default(),
        );
        self.filled = Some(bounds);
    }

    /// Clears what is filled: whole pixels around it, none of it lies outside them.
    fn empty(&mut self) {
        let Some(filled) = self.filled.take().map(crate::whole_pixels) else {
            return;
        };
        let width = self.mask.width() as usize;
        // A place that begins before the window: `as` makes a number below zero zero.
        let [left, right] = [filled.x, filled.x + filled.width]
            .map(|x| (x as usize).min(width));
        let [top, bottom] =
            [filled.y, filled.y + filled.height].map(|y| y as usize);

        for row in self
            .mask
            .data_mut()
            .chunks_exact_mut(width)
            .take(bottom)
            .skip(top)
        {
            row[left..right].fill(0);
        }
    }
}

impl std::ops::Deref for ClipMask<'_> {
    type Target = tiny_skia::Mask;

    fn deref(&self) -> &tiny_skia::Mask {
        self.mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shadow_is_what_a_plain_count_gives() {
        let shadow = Shadow {
            color: Color::from_rgba(0.1, 0.4, 0.9, 0.7),
            offset: Vector::new(3.5, -6.25),
            blur_radius: 11.0,
        };

        for (bounds, radii, scale) in [
            ([40.0, 30.0, 120.0, 90.0], [8.0; 4], 1.0),
            ([40.3, 30.6, 120.5, 90.25], [0.0, 30.0, 4.0, 45.0], 1.25),
            ([41.0, 33.0, 9.0, 90.0], [4.5; 4], 1.5),
            ([41.0, 33.0, 0.4, 60.0], [0.2; 4], 1.0),
        ] {
            let [x, y, width, height] = bounds;
            let bounds = Rectangle {
                x,
                y,
                width,
                height,
            };
            let half = Size::new(width / 2.0, height / 2.0);
            let size =
                tiny_skia::Size::from_wh(half.width, half.height).unwrap();

            let plain: Vec<_> = (3..170)
                .flat_map(|y| (5..200).map(move |x| (x as f32, y as f32)))
                .map(|(x, y)| {
                    let distance = rounded_box_sdf(
                        Vector::new(
                            x - bounds.x
                                - (shadow.offset.x * scale)
                                - half.width,
                            y - bounds.y
                                - (shadow.offset.y * scale)
                                - half.height,
                        ),
                        size,
                        &radii,
                    )
                    .max(0.0);

                    let blur_radius = shadow.blur_radius * scale;
                    let mut color = into_color(shadow.color);
                    color.apply_opacity(
                        1.0 - smoothstep(-blur_radius, blur_radius, distance),
                    );
                    color.to_color_u8().premultiply()
                })
                .collect();

            let pixels =
                shadow_pixels((5..200, 3..170), bounds, shadow, scale, &radii);

            assert!(pixels == plain, "{bounds:?}, {radii:?} at {scale}");
        }
    }
}
