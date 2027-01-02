use crate::Primitive;
use crate::core::alignment::Vertical;
use crate::core::renderer::Quad;
use crate::core::text::Alignment;
use crate::core::{
    self, Background, Color, Point, Rectangle, Size, Svg, Transformation,
};
use crate::graphics::damage;
use crate::graphics::layer;
use crate::graphics::text::cache::{self, Cache};
use crate::graphics::text::{Editor, Held, Paragraph, Text, font_system};
use crate::graphics::{self, Image};

use std::sync::Arc;

pub type Stack = layer::Stack<Layer>;

#[derive(Debug, Clone)]
pub struct Layer {
    pub bounds: Rectangle,
    pub quads: Vec<(Quad, Background)>,
    pub primitives: Vec<Item<Primitive>>,
    pub images: Vec<Image>,
    pub text: Vec<Item<Text>>,
    /// The paragraphs of `text`, kept alive to be compared with those of the
    /// next frame. `text` does not hold them, and iced makes a paragraph anew when its width changes:
    /// a list laid out twice, without its bar and with it, was repainted in every frame.
    paragraphs: Vec<Paragraph>,
    held: Held,
}

impl Layer {
    pub fn draw_quad(
        &mut self,
        mut quad: Quad,
        background: Background,
        transformation: Transformation,
    ) {
        quad.bounds = quad.bounds * transformation;
        self.quads.push((quad, background));
    }

    pub fn draw_paragraph(
        &mut self,
        paragraph: &Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.paragraphs.push(paragraph.clone());

        let paragraph = Text::Paragraph {
            paragraph: paragraph.downgrade(),
            position,
            color,
            clip_bounds,
            transformation,
        };

        self.text.push(Item::Live(paragraph));
    }

    pub fn draw_editor(
        &mut self,
        editor: &Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let editor = Text::Editor {
            editor: editor.downgrade(),
            position,
            color,
            clip_bounds,
            transformation,
        };

        self.text.push(Item::Live(editor));
    }

    pub fn draw_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let text = Text::Cached {
            content: text.content,
            bounds: Rectangle::new(position, text.bounds) * transformation,
            color,
            size: text.size * transformation.scale_factor(),
            line_height: text.line_height.to_absolute(text.size)
                * transformation.scale_factor(),
            font: text.font,
            align_x: text.align_x,
            align_y: text.align_y,
            shaping: text.shaping,
            clip_bounds: clip_bounds * transformation,
        };

        self.text.push(Item::Live(text));
    }

    pub fn draw_text_raw(
        &mut self,
        raw: graphics::text::Raw,
        transformation: Transformation,
    ) {
        let raw = Text::Raw {
            raw,
            transformation,
        };

        self.text.push(Item::Live(raw));
    }

    pub fn draw_text_group(
        &mut self,
        text: Vec<Text>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.text
            .push(Item::Group(text, clip_bounds, transformation));
    }

    pub fn draw_text_cache(
        &mut self,
        text: Arc<[Text]>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.text
            .push(Item::Cached(text, clip_bounds, transformation));
    }

    pub fn draw_image(&mut self, image: Image, transformation: Transformation) {
        match image {
            Image::Raster {
                image,
                bounds,
                clip_bounds,
            } => {
                self.draw_raster(image, bounds, clip_bounds, transformation);
            }
            Image::Vector {
                svg,
                bounds,
                clip_bounds,
            } => {
                self.draw_svg(svg, bounds, clip_bounds, transformation);
            }
        }
    }

    pub fn draw_raster(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let image = Image::Raster {
            image: core::Image {
                border_radius: image.border_radius
                    * transformation.scale_factor(),
                ..image
            },
            bounds: bounds * transformation,
            clip_bounds: clip_bounds * transformation,
        };

        self.images.push(image);
    }

    pub fn draw_svg(
        &mut self,
        svg: Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let svg = Image::Vector {
            svg,
            bounds: bounds * transformation,
            clip_bounds: clip_bounds * transformation,
        };

        self.images.push(svg);
    }

    pub fn draw_primitive_group(
        &mut self,
        primitives: Vec<Primitive>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.primitives.push(Item::Group(
            primitives,
            clip_bounds * transformation,
            transformation,
        ));
    }

    pub fn draw_primitive_cache(
        &mut self,
        primitives: Arc<[Primitive]>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.primitives.push(Item::Cached(
            primitives,
            clip_bounds * transformation,
            transformation,
        ));
    }

    pub fn damage(previous: &Self, current: &Self) -> Vec<Rectangle> {
        if previous.bounds != current.bounds {
            return vec![previous.bounds, current.bounds];
        }

        let mut damage = damage::list(
            &previous.quads,
            &current.quads,
            |(quad, _)| {
                // Lumora: with its shadow.
                painted_bounds(quad)
                    .expand(1.0)
                    .intersection(&current.bounds)
                    .into_iter()
                    .collect()
            },
            |(quad_a, background_a), (quad_b, background_b)| {
                quad_a == quad_b && background_a == background_b
            },
        );

        let text = damage::diff(
            &previous.text,
            &current.text,
            |item| {
                item.as_slice()
                    .iter()
                    .filter_map(|text| {
                        text_bounds(text, item.transformation(), current.bounds)
                    })
                    .collect()
            },
            |text_a, text_b| {
                // Lumora: the same words moved or cut in another place are
                // repainted too (upstream compared the words alone).
                if text_a.transformation() != text_b.transformation()
                    || text_a.clip_bounds() != text_b.clip_bounds()
                {
                    return [text_a, text_b]
                        .into_iter()
                        .flat_map(|item| {
                            item.as_slice().iter().filter_map(|text| {
                                text_bounds(
                                    text,
                                    item.transformation(),
                                    current.bounds,
                                )
                            })
                        })
                        .collect();
                }
                damage::list(
                    text_a.as_slice(),
                    text_b.as_slice(),
                    |text| {
                        text_bounds(
                            text,
                            text_a.transformation(),
                            current.bounds,
                        )
                        .into_iter()
                        .collect()
                    },
                    same_text,
                )
            },
        );

        let primitives = damage::list(
            &previous.primitives,
            &current.primitives,
            |item| match item {
                Item::Live(primitive) => vec![primitive.visible_bounds()],
                Item::Group(primitives, group_bounds, transformation) => {
                    primitives
                        .as_slice()
                        .iter()
                        .map(Primitive::visible_bounds)
                        .map(|bounds| bounds * *transformation)
                        .filter_map(|bounds| bounds.intersection(group_bounds))
                        .collect()
                }
                Item::Cached(_primitives, bounds, _transformation) => {
                    vec![*bounds]
                }
            },
            |primitive_a, primitive_b| match (primitive_a, primitive_b) {
                (
                    Item::Cached(cache_a, bounds_a, transformation_a),
                    Item::Cached(cache_b, bounds_b, transformation_b),
                ) => {
                    Arc::ptr_eq(cache_a, cache_b)
                        && bounds_a == bounds_b
                        && transformation_a == transformation_b
                }
                // Lumora: a canvas drawn anew every frame (icons, knobs, bars —
                // no cache) with the same shapes in the same place is not a change. Upstream
                // took every such canvas for changed, and a window at rest was repainted by
                // a hundred pieces on every message.
                (
                    Item::Group(shapes_a, bounds_a, transformation_a),
                    Item::Group(shapes_b, bounds_b, transformation_b),
                ) => {
                    bounds_a == bounds_b
                        && transformation_a == transformation_b
                        && shapes_a == shapes_b
                }
                _ => false,
            },
        );

        let images = damage::list(
            &previous.images,
            &current.images,
            |image| vec![image.bounds().expand(1.0)],
            Image::eq,
        );

        damage.extend(text);
        damage.extend(primitives);
        damage.extend(images);
        damage
    }
}

/// Where a text puts its letters, inside the layer `layer`. A text of a
/// canvas has no size of its own, only a point: upstream repainted everything to the right of it
/// and below, and nothing to the left — the half of a centred word stayed on the screen. It is
/// measured here as it is drawn (`text::Pipeline::draw_cached`), and only when it has changed.
fn text_bounds(
    text: &Text,
    transformation: Transformation,
    layer: Rectangle,
) -> Option<Rectangle> {
    let bounds = match text {
        Text::Cached {
            content,
            bounds,
            size,
            line_height,
            font,
            align_x,
            align_y,
            shaping,
            clip_bounds,
            ..
        } => {
            let mut font_system =
                font_system().write().expect("Write font system");
            let mut cache = Cache::new();
            let (_, entry) = cache.allocate(
                font_system.raw(),
                cache::Key {
                    content,
                    size: f32::from(*size),
                    line_height: f32::from(*line_height),
                    font: *font,
                    bounds: bounds.size(),
                    shaping: *shaping,
                    align_x: *align_x,
                },
            );
            let Size { width, height } = entry.min_bounds;
            let x = match align_x {
                Alignment::Default | Alignment::Left | Alignment::Justified => {
                    bounds.x
                }
                Alignment::Center => bounds.x - width / 2.0,
                Alignment::Right => bounds.x - width,
            };
            let y = match align_y {
                Vertical::Top => bounds.y,
                Vertical::Center => bounds.y - height / 2.0,
                Vertical::Bottom => bounds.y - height,
            };
            Rectangle {
                x,
                y,
                width,
                height,
            }
            .intersection(clip_bounds)?
        }
        _ => text.visible_bounds()?,
    };
    // A letter may lean out of the box of its line.
    (bounds * transformation).expand(2.0).intersection(&layer)
}

/// The same letters in the same place. iced tells two living paragraphs
/// apart by their font and size alone: a row that came to the place of another row with words of
/// the same width («6.1» — «6.2») was taken for it, and the old number stayed on the screen.
fn same_text(a: &Text, b: &Text) -> bool {
    if a != b {
        return false;
    }
    let (
        Text::Paragraph { paragraph: a, .. },
        Text::Paragraph { paragraph: b, .. },
    ) = (a, b)
    else {
        return true;
    };
    let (Some(a), Some(b)) = (a.upgrade(), b.upgrade()) else {
        return false;
    };
    let (a, b) = (a.buffer(), b.buffer());
    std::ptr::eq(a, b)
        || (a.lines.len() == b.lines.len()
            && a.lines.iter().zip(&b.lines).all(|(a, b)| {
                a.text() == b.text() && a.attrs_list() == b.attrs_list()
            }))
}

/// Where a quad puts its paint — its box and its shadow.
pub(crate) fn painted_bounds(quad: &Quad) -> Rectangle {
    let shadow = quad.shadow;
    if shadow.color.a > 0.0 {
        quad.bounds
            .union(&(quad.bounds + shadow.offset).expand(shadow.blur_radius))
    } else {
        quad.bounds
    }
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            bounds: Rectangle::INFINITE,
            quads: Vec::new(),
            primitives: Vec::new(),
            text: Vec::new(),
            images: Vec::new(),
            paragraphs: Vec::new(),
            held: Held::default(),
        }
    }
}

impl graphics::Layer for Layer {
    fn with_bounds(bounds: Rectangle) -> Self {
        Self {
            bounds,
            ..Self::default()
        }
    }

    fn bounds(&self) -> Rectangle {
        self.bounds
    }

    fn flush(&mut self) {}

    fn resize(&mut self, bounds: Rectangle) {
        self.bounds = bounds;
    }

    fn reset(&mut self) {
        self.bounds = Rectangle::INFINITE;

        self.quads.clear();
        self.primitives.clear();
        self.text.clear();
        self.images.clear();
        self.paragraphs.clear();
        self.held.clear();
    }

    fn start(&self) -> usize {
        if !self.quads.is_empty() {
            return 1;
        }

        if !self.primitives.is_empty() {
            return 2;
        }

        if !self.images.is_empty() {
            return 3;
        }

        if !self.text.is_empty() {
            return 4;
        }

        usize::MAX
    }

    fn end(&self) -> usize {
        if !self.text.is_empty() {
            return 4;
        }

        if !self.images.is_empty() {
            return 3;
        }

        if !self.primitives.is_empty() {
            return 2;
        }

        if !self.quads.is_empty() {
            return 1;
        }

        0
    }

    fn merge(&mut self, layer: &mut Self) {
        self.quads.append(&mut layer.quads);
        self.primitives.append(&mut layer.primitives);
        self.text.append(&mut layer.text);
        self.images.append(&mut layer.images);
        self.paragraphs.append(&mut layer.paragraphs);
        self.held.append(&mut layer.held);
    }

    fn hold(&mut self) {
        self.held.hold(self.text.iter().flat_map(Item::as_slice));
    }

    fn is_whole(&self) -> bool {
        self.held.is_whole()
    }

    fn ink(&self) -> Option<Rectangle> {
        let quads = self.quads.iter().map(|(quad, _)| painted_bounds(quad));
        let primitives = self.primitives.iter().map(|item| match item {
            Item::Live(primitive) => primitive.visible_bounds(),
            Item::Group(_, bounds, _) | Item::Cached(_, bounds, _) => *bounds,
        });
        let images = self.images.iter().map(|image| image.bounds().expand(1.0));
        let text = self.text.iter().flat_map(|item| {
            item.as_slice()
                .iter()
                .filter_map(Text::ink)
                .map(|ink| ink * item.transformation())
        });

        quads
            .chain(primitives)
            .chain(images)
            .chain(text)
            .reduce(|all, one| all.union(&one))?
            .intersection(&self.bounds)
    }
}

#[derive(Debug, Clone)]
pub enum Item<T> {
    Live(T),
    Group(Vec<T>, Rectangle, Transformation),
    Cached(Arc<[T]>, Rectangle, Transformation),
}

impl<T> Item<T> {
    pub fn transformation(&self) -> Transformation {
        match self {
            Item::Live(_) => Transformation::IDENTITY,
            Item::Group(_, _, transformation)
            | Item::Cached(_, _, transformation) => *transformation,
        }
    }

    pub fn clip_bounds(&self) -> Rectangle {
        match self {
            Item::Live(_) => Rectangle::INFINITE,
            Item::Group(_, clip_bounds, _)
            | Item::Cached(_, clip_bounds, _) => *clip_bounds,
        }
    }

    pub fn as_slice(&self) -> &[T] {
        match self {
            Item::Live(item) => std::slice::from_ref(item),
            Item::Group(group, _, _) => group.as_slice(),
            Item::Cached(cache, _, _) => cache,
        }
    }
}
