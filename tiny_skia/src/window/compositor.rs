use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::layer::{self, Group};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

/// What a frame was drawn from, to be compared with the next one.
#[derive(Debug, Clone)]
struct Frame {
    layers: Vec<Layer>,
    groups: Vec<Group>,
}

impl Frame {
    fn of(renderer: &mut Renderer) -> Self {
        Self {
            layers: renderer.layers().to_vec(),
            groups: renderer.groups().to_vec(),
        }
    }
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    layer_stack: VecDeque<Frame>,
    background_color: Color,
    max_age: u8,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                Ok(new(settings.into(), display))
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            layer_stack: VecDeque::new(),
            background_color: Color::BLACK,
            max_age: 0,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.layer_stack.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    #[allow(unsafe_code)]
    let context = softbuffer::Context::new(Box::new(display) as _)
        .expect("Create softbuffer context");

    Compositor { context, settings }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    let last_layers = {
        let age = buffer.age();

        surface.max_age = surface.max_age.max(age);
        surface.layer_stack.truncate(surface.max_age as usize);

        if age > 0 {
            surface.layer_stack.get(age as usize - 1)
        } else {
            None
        }
    };

    let same_ground = surface.background_color == background_color;
    let damage = repaint(
        renderer,
        &mut buffer,
        &mut surface.clip_mask,
        last_layers.filter(|_| same_ground),
        viewport,
        background_color,
    );

    if damage.is_empty() {
        if let Some(last_layers) = last_layers {
            surface.layer_stack.push_front(last_layers.clone());
        }
    } else {
        surface.layer_stack.push_front(Frame::of(renderer));
        surface.background_color = background_color;
    }

    on_pre_present();
    buffer.present().map_err(|_| compositor::SurfaceError::Lost)
}

/// Brings the pixels of the last frame to the current one — only what
/// differs from `last_layers` is drawn; without them, everything. The repainted pieces are
/// returned. Taken out of [`present`] unchanged, so that a test repaints like the window.
fn repaint(
    renderer: &mut Renderer,
    buffer: &mut [u32],
    clip_mask: &mut tiny_skia::Mask,
    last_layers: Option<&Frame>,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<Rectangle> {
    let physical_size = viewport.physical_size();
    let whole = Rectangle::with_size(viewport.logical_size());

    let damage = match last_layers {
        Some(last) => {
            let _ = renderer.layers();
            let (layers, groups) = renderer.recorded();
            changed(
                &Item::all(&last.layers, &last.groups),
                &Item::all(layers, groups),
            )
        }
        None => vec![whole],
    };

    if damage.is_empty() {
        return damage;
    }

    // Lumora: whole points, outwards, the edge of the window too. `damage::group` drops
    // what is thinner than one, and a line of the last frame stayed where a thin layer had been.
    let damage = damage
        .into_iter()
        .filter_map(|piece| piece.intersection(&whole))
        .map(crate::whole_pixels)
        .collect();
    let edge = crate::whole_pixels(whole);
    let damage = join(damage::group(damage, edge), whole.area() * PIECE);
    let damage = or_whole(damage, edge);
    let damage = with_glass(damage, renderer, edge);

    let mut pixels = tiny_skia::PixmapMut::from_bytes(
        bytemuck::cast_slice_mut(buffer),
        physical_size.width,
        physical_size.height,
    )
    .expect("Create pixel map");

    renderer.draw(&mut pixels, clip_mask, viewport, &damage, background_color);

    damage
}

/// What is laid on the window itself: a layer, or a whole group. A group is one
/// picture: whatever changed inside of it, a blur or a turn may carry it anywhere in the group, so
/// all of it is repainted.
#[derive(Clone, Copy)]
struct Item<'a> {
    layers: &'a [Layer],
    groups: &'a [Group],
    /// The number of the layer, or of the group.
    at: Result<usize, usize>,
}

impl<'a> Item<'a> {
    /// All that is laid on the window, in its order.
    fn all(layers: &'a [Layer], groups: &'a [Group]) -> Vec<Self> {
        let item = |at| Self { layers, groups, at };
        let mut items = Vec::with_capacity(layers.len());
        let mut next = 0;

        for (number, group) in groups.iter().enumerate() {
            if group.parent.is_none() {
                items.extend((next..group.layers.start).map(Ok).map(item));
                items.push(item(Err(number)));
                next = group.layers.end;
            }
        }
        items.extend((next..layers.len()).map(Ok).map(item));

        items
    }

    fn place(&self) -> Rectangle {
        match self.at {
            Ok(layer) => self.layers[layer].bounds,
            Err(group) => layer::area(self.layers, self.groups, group).painted,
        }
    }

    /// Whether the two are one thing in two frames.
    fn is(&self, other: &Self) -> bool {
        match (self.at, other.at) {
            (Ok(a), Ok(b)) => self.layers[a].bounds == other.layers[b].bounds,
            (Err(a), Err(b)) => {
                let (a, b) = (&self.groups[a], &other.groups[b]);
                a.effect == b.effect && a.clip == b.clip
            }
            _ => false,
        }
    }

    fn damage(&self, other: &Self) -> Vec<Rectangle> {
        match (self.at, other.at) {
            (Ok(a), Ok(b)) => {
                Layer::damage(&self.layers[a], &other.layers[b])
            }
            (Err(a), Err(b))
                if same_group(
                    (self.layers, self.groups, a),
                    (other.layers, other.groups, b),
                ) =>
            {
                Vec::new()
            }
            _ => vec![self.place(), other.place()],
        }
    }
}

/// Whether the two groups, with all that is in them, are one picture in one place.
fn same_group(
    (previous, previous_groups, a): (&[Layer], &[Group], usize),
    (current, current_groups, b): (&[Layer], &[Group], usize),
) -> bool {
    let inside = |groups: &[Group], group: usize| {
        let layers = groups[group].layers.clone();
        // The layers are numbered from the first one of the group: something may have come under it.
        groups[group..]
            .iter()
            .take_while(|inner| inner.layers.start < layers.end)
            .map(|inner| {
                (
                    inner.layers.start - layers.start,
                    inner.layers.end - layers.start,
                    inner.clip,
                    inner.effect,
                )
            })
            .collect::<Vec<_>>()
    };

    inside(previous_groups, a) == inside(current_groups, b)
        && previous[previous_groups[a].layers.clone()]
            .iter()
            .zip(&current[current_groups[b].layers.clone()])
            .all(|(a, b)| Layer::damage(a, b).is_empty())
}

/// Glass shows what is under it, so it is repainted whole or not at all: a piece
/// that touches it grows to hold it. Otherwise the glass would blur its own last picture.
fn with_glass(
    mut pieces: Vec<Rectangle>,
    renderer: &mut Renderer,
    edge: Rectangle,
) -> Vec<Rectangle> {
    let (layers, groups) = renderer.recorded();
    let glass: Vec<_> = groups
        .iter()
        .enumerate()
        .filter(|(_, group)| !group.effect.backdrop.is_none())
        .map(|(mut group, _)| {
            while let Some(parent) = groups[group].parent {
                group = parent;
            }
            layer::area(layers, groups, group).painted
        })
        .filter_map(|glass| crate::whole_pixels(glass).intersection(&edge))
        .collect();

    for piece in &mut pieces {
        // A piece that has grown may touch the next one.
        while let Some(glass) = glass.iter().find(|glass| {
            piece.intersects(glass) && !glass.is_within(piece)
        }) {
            *piece = piece.union(glass);
        }
    }

    pieces
}

/// What differs between two frames, their layers told apart by their place on
/// the screen. In iced 0.14.1 `damage::diff` compares them by their numbers: one layer came or went
/// — the last row of a list, cut by its edge — and every layer over it was compared with another
/// one, so the whole window was repainted. A layer that is in one frame alone is repainted whole.
fn changed(previous: &[Item<'_>], current: &[Item<'_>]) -> Vec<Rectangle> {
    let same = Item::is;
    // In most frames no layer moves, and there is nothing to look for.
    let start = previous
        .iter()
        .zip(current)
        .take_while(|(a, b)| same(a, b))
        .count();
    let mut damage: Vec<_> = previous[..start]
        .iter()
        .zip(current)
        .flat_map(|(a, b)| a.damage(b))
        .collect();

    // The longest run of layers that are in both frames in one order.
    let (previous, current) = (&previous[start..], &current[start..]);
    let width = current.len() + 1;
    let mut run = vec![0u32; (previous.len() + 1) * width];
    for a in (0..previous.len()).rev() {
        for b in (0..current.len()).rev() {
            run[a * width + b] = if same(&previous[a], &current[b]) {
                run[(a + 1) * width + b + 1] + 1
            } else {
                run[(a + 1) * width + b].max(run[a * width + b + 1])
            };
        }
    }
    let (mut a, mut b) = (0, 0);
    while a < previous.len() && b < current.len() {
        if same(&previous[a], &current[b]) {
            damage.extend(previous[a].damage(&current[b]));
            (a, b) = (a + 1, b + 1);
        } else if run[(a + 1) * width + b] >= run[a * width + b + 1] {
            damage.push(previous[a].place());
            a += 1;
        } else {
            damage.push(current[b].place());
            b += 1;
        }
    }
    let rest = previous[a..].iter().chain(&current[b..]);
    damage.extend(rest.map(Item::place));
    damage
}

/// What one more piece costs, as a share of the window that could be painted
/// instead: for a piece, however small, all the layers over it are gone through, each with a mask of
/// the window.
const PIECE: f32 = 0.2;

/// The pieces, joined where that paints at most `worth` points more. In iced
/// 0.14.1 `damage::group` compares a piece only with the one before it, and pieces lay inside one
/// another: the same place of a scrolled song was painted two and three times.
fn join(mut pieces: Vec<Rectangle>, worth: f32) -> Vec<Rectangle> {
    let mut at = 0;
    while at < pieces.len() {
        let piece = pieces[at];
        let other = (at + 1..pieces.len()).find(|&other| {
            let other = pieces[other];
            piece.union(&other).area() <= piece.area() + other.area() + worth
        });
        match other {
            // The joined piece may reach those that were too far from both.
            Some(other) => {
                pieces[at] = piece.union(&pieces.swap_remove(other));
                at = 0;
            }
            None => at += 1,
        }
    }
    pieces
}

/// The share of the window from which it is painted whole. A piece is painted
/// through a mask as big as the window, the whole window through none, so most of the window costs
/// more than all of it.
pub const WHOLE: f32 = 0.6;

/// `pieces`, or the window `edge` in their place where they are most of it.
fn or_whole(pieces: Vec<Rectangle>, edge: Rectangle) -> Vec<Rectangle> {
    let painted: f32 = pieces.iter().map(Rectangle::area).sum();
    if painted > edge.area() * WHOLE {
        vec![edge]
    } else {
        pieces
    }
}

/// A window without a window, for tests: it keeps the pixels between the
/// frames and repaints them like [`present`].
#[derive(Debug)]
pub struct Canvas {
    pixels: Vec<u32>,
    clip_mask: tiny_skia::Mask,
    layers: Option<Frame>,
    background_color: Color,
}

impl Canvas {
    pub fn new(size: Size<u32>) -> Self {
        Self {
            pixels: vec![0; size.width as usize * size.height as usize],
            clip_mask: tiny_skia::Mask::new(size.width, size.height)
                .expect("Create clip mask"),
            layers: None,
            background_color: Color::BLACK,
        }
    }

    /// The next frame; the repainted pieces are returned.
    pub fn present(
        &mut self,
        renderer: &mut Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<Rectangle> {
        let same_ground = self.background_color == background_color;
        let damage = repaint(
            renderer,
            &mut self.pixels,
            &mut self.clip_mask,
            self.layers.as_ref().filter(|_| same_ground),
            viewport,
            background_color,
        );
        self.layers = Some(Frame::of(renderer));
        self.background_color = background_color;
        damage
    }

    /// The layers of the last frame.
    pub fn layers(&self) -> &[Layer] {
        self.layers
            .as_ref()
            .map_or(&[], |frame| frame.layers.as_slice())
    }

    /// The pixels on the screen, `0xAARRGGBB`.
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}
