mod gradient;
mod solid;

use gradient::Gradient;
use solid::Solid;

use crate::core::{Background, Rectangle, Transformation};
use crate::graphics;
use crate::graphics::color;
use crate::graphics::cover::{Fill, Plate, Seen};

use bytemuck::{Pod, Zeroable};

use std::mem;
use std::ops::Range;

// A small window needs no more, and a buffer doubles when it is full.
const INITIAL_INSTANCES: usize = 32;

/// The properties of a quad.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Quad {
    /// The position of the [`Quad`].
    pub position: [f32; 2],

    /// The size of the [`Quad`].
    pub size: [f32; 2],

    /// The border color of the [`Quad`], in __linear RGB__.
    pub border_color: color::Packed,

    /// The border radii of the [`Quad`].
    pub border_radius: [f32; 4],

    /// The border width of the [`Quad`].
    pub border_width: f32,

    /// The shadow color of the [`Quad`].
    pub shadow_color: color::Packed,

    /// The shadow offset of the [`Quad`].
    pub shadow_offset: [f32; 2],

    /// The shadow blur radius of the [`Quad`].
    pub shadow_blur_radius: f32,

    /// Whether the [`Quad`] should be snapped to the pixel grid.
    pub snap: u32,
}

impl Quad {
    fn bounds(&self) -> Rectangle {
        Rectangle::new(self.position.into(), self.size.into())
    }

    fn shadow(&self) -> Option<Rectangle> {
        let [x, y] = self.shadow_offset;

        (self.shadow_color.components()[3] > 0.0).then(|| {
            (self.bounds() + crate::core::Vector::new(x, y))
                .expand(self.shadow_blur_radius)
        })
    }

    fn plate(&self, fill: Fill) -> Plate {
        Plate {
            bounds: self.bounds(),
            shadow: self.shadow(),
            radius: self.border_radius.into_iter().fold(0.0, f32::max),
            border: self.border_width,
            fill,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    solid: solid::Pipeline,
    gradient: gradient::Pipeline,
    constant_layout: wgpu::BindGroupLayout,
}

/// A quad paints only inside of its `clip`: the left, top, right and bottom
/// pixels of the screen. This one is the whole screen.
const UNCUT: [u16; 4] = [0, 0, u16::MAX, u16::MAX];

/// The quads of all the layers of a frame go to the graphics card at once, in one
/// buffer of a kind. Every layer used to have its own buffers, and to send them on its own.
#[derive(Default)]
pub struct State {
    solids: Vec<Solid>,
    gradients: Vec<Gradient>,
    runs: Vec<Run>,
    /// The runs of every prepared layer.
    layers: Vec<Range<usize>>,
    buffers: Option<Buffers>,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the quads of the next layer. `seen` tells what is seen of the quad with a number.
    pub fn prepare<'a>(
        &mut self,
        quads: &Batch,
        seen: impl Fn(usize) -> Seen<'a>,
    ) {
        let start = self.runs.len();
        let mut number = 0;

        for Run { kind, range } in &quads.runs {
            let first = self.count(*kind);

            for quad in range.clone() {
                match seen(number) {
                    Seen::Whole => self.add(quads, *kind, quad, UNCUT),
                    Seen::Nothing => {}
                    Seen::Pieces(pieces) => {
                        for piece in pieces {
                            self.add(quads, *kind, quad, pixels(piece));
                        }
                    }
                }
                number += 1;
            }

            let last = self.count(*kind);
            if first < last {
                self.runs.push(Run {
                    kind: *kind,
                    range: first..last,
                });
            }
        }

        self.layers.push(start..self.runs.len());
    }

    fn count(&self, kind: Kind) -> usize {
        match kind {
            Kind::Solid => self.solids.len(),
            Kind::Gradient => self.gradients.len(),
        }
    }

    fn add(&mut self, quads: &Batch, kind: Kind, quad: usize, clip: [u16; 4]) {
        match kind {
            Kind::Solid => self.solids.push(Solid {
                clip,
                ..quads.solids[quad]
            }),
            Kind::Gradient => self.gradients.push(Gradient {
                clip,
                ..quads.gradients[quad]
            }),
        }
    }

    /// Sends the quads of the prepared layers to the graphics card.
    pub fn upload(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
        transformation: Transformation,
        scale: f32,
    ) {
        if self.runs.is_empty() {
            return;
        }

        self.buffers
            .get_or_insert_with(|| {
                Buffers::new(device, &pipeline.constant_layout)
            })
            .write(
                device,
                encoder,
                belt,
                &self.solids,
                &self.gradients,
                transformation,
                scale,
            );
    }

    pub fn render<'a>(
        &'a self,
        pipeline: &'a Pipeline,
        layer: usize,
        bounds: Rectangle<u32>,
        render_pass: &mut wgpu::RenderPass<'a>,
    ) {
        let Some((buffers, layer)) =
            self.buffers.as_ref().zip(self.layers.get(layer))
        else {
            return;
        };

        if layer.is_empty() {
            return;
        }

        render_pass.set_scissor_rect(
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
        );

        for Run { kind, range } in &self.runs[layer.clone()] {
            match kind {
                Kind::Solid => pipeline.solid.render(
                    render_pass,
                    &buffers.constants,
                    &buffers.solid,
                    range.clone(),
                ),
                Kind::Gradient => pipeline.gradient.render(
                    render_pass,
                    &buffers.constants,
                    &buffers.gradient,
                    range.clone(),
                ),
            }
        }
    }

    pub fn trim(&mut self) {
        self.solids.clear();
        self.gradients.clear();
        self.runs.clear();
        self.layers.clear();
    }
}

/// A piece of a quad as its clip. No screen is as wide as 65 535 pixels.
fn pixels(piece: &Rectangle) -> [u16; 4] {
    [
        piece.x as u16,
        piece.y as u16,
        (piece.x + piece.width) as u16,
        (piece.y + piece.height) as u16,
    ]
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Pipeline {
        let constant_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("iced_wgpu::quad uniforms layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            mem::size_of::<Uniforms>() as wgpu::BufferAddress,
                        ),
                    },
                    count: None,
                }],
            });

        Self {
            solid: solid::Pipeline::new(device, format, &constant_layout),
            gradient: gradient::Pipeline::new(device, format, &constant_layout),
            constant_layout,
        }
    }
}

#[derive(Debug)]
struct Buffers {
    constants: wgpu::BindGroup,
    constants_buffer: wgpu::Buffer,
    solid: solid::Layer,
    gradient: gradient::Layer,
}

impl Buffers {
    fn new(
        device: &wgpu::Device,
        constant_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let constants_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("iced_wgpu::quad uniforms buffer"),
            size: mem::size_of::<Uniforms>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let constants = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu::quad uniforms bind group"),
            layout: constant_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: constants_buffer.as_entire_binding(),
            }],
        });

        Self {
            constants,
            constants_buffer,
            solid: solid::Layer::new(device),
            gradient: gradient::Layer::new(device),
        }
    }

    fn write(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        solids: &[Solid],
        gradients: &[Gradient],
        transformation: Transformation,
        scale: f32,
    ) {
        let uniforms = Uniforms::new(transformation, scale);
        let bytes = bytemuck::bytes_of(&uniforms);

        belt.write_buffer(
            encoder,
            &self.constants_buffer,
            0,
            (bytes.len() as u64).try_into().expect("Sized uniforms"),
            device,
        )
        .copy_from_slice(bytes);

        if !solids.is_empty() {
            self.solid.prepare(device, encoder, belt, solids);
        }

        if !gradients.is_empty() {
            self.gradient.prepare(device, encoder, belt, gradients);
        }
    }
}

/// A group of [`Quad`]s rendered together.
#[derive(Default, Debug)]
pub struct Batch {
    /// The solid quads of the [`Layer`].
    solids: Vec<Solid>,

    /// The gradient quads of the [`Layer`].
    gradients: Vec<Gradient>,

    /// The quad order of the [`Layer`].
    runs: Vec<Run>,
}

/// Quads of one kind drawn one after another.
#[derive(Debug, Clone)]
struct Run {
    kind: Kind,
    range: Range<usize>,
}

impl Batch {
    /// Returns true if there are no quads of any type in [`Quads`].
    pub fn is_empty(&self) -> bool {
        self.solids.is_empty() && self.gradients.is_empty()
    }

    /// Adds a [`Quad`] with the provided `Background` type to the quad [`Layer`].
    pub fn add(&mut self, quad: Quad, background: &Background) {
        let kind = match background {
            Background::Color(color) => {
                self.solids.push(Solid {
                    color: color::pack(*color),
                    quad,
                    clip: UNCUT,
                });

                Kind::Solid
            }
            Background::Gradient(gradient) => {
                self.gradients.push(Gradient {
                    gradient: graphics::gradient::pack(
                        gradient,
                        Rectangle::new(quad.position.into(), quad.size.into()),
                    ),
                    quad,
                    clip: UNCUT,
                });

                Kind::Gradient
            }
        };

        let last = match kind {
            Kind::Solid => self.solids.len(),
            Kind::Gradient => self.gradients.len(),
        };

        match self.runs.last_mut() {
            Some(run) if run.kind == kind => {
                run.range.end = last;
            }
            _ => {
                self.runs.push(Run {
                    kind,
                    range: last - 1..last,
                });
            }
        }
    }

    /// The quads as plates, in the order they are painted. The shader adds noise to
    /// a gradient, to its opacity too, so a gradient is never quite opaque nor quite clear.
    pub fn plates(&self) -> impl DoubleEndedIterator<Item = Plate> {
        self.runs.iter().flat_map(move |Run { kind, range }| {
            range.clone().map(move |quad| match kind {
                Kind::Solid => {
                    let Solid { quad, color, .. } = &self.solids[quad];
                    quad.plate(Fill::of(color.components()[3]))
                }
                Kind::Gradient => {
                    self.gradients[quad].quad.plate(Fill::Through)
                }
            })
        })
    }

    /// Where the quads put their paint, their shadows included.
    pub fn ink(&self) -> impl Iterator<Item = Rectangle> {
        self.solids
            .iter()
            .map(|solid| &solid.quad)
            .chain(self.gradients.iter().map(|gradient| &gradient.quad))
            .map(|quad| {
                let bounds = quad.bounds();

                quad.shadow().map_or(bounds, |shadow| bounds.union(&shadow))
            })
    }

    pub fn clear(&mut self) {
        self.solids.clear();
        self.gradients.clear();
        self.runs.clear();
    }

    pub fn append(&mut self, batch: &mut Batch) {
        for Run { kind, range } in batch.runs.drain(..) {
            let before = match kind {
                Kind::Solid => self.solids.len(),
                Kind::Gradient => self.gradients.len(),
            };

            self.runs.push(Run {
                kind,
                range: before + range.start..before + range.end,
            });
        }

        self.solids.append(&mut batch.solids);
        self.gradients.append(&mut batch.gradients);
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
/// The kind of a quad.
enum Kind {
    /// A solid quad
    Solid,
    /// A gradient quad
    Gradient,
}

fn color_target_state(
    format: wgpu::TextureFormat,
) -> [Option<wgpu::ColorTargetState>; 1] {
    [Some(wgpu::ColorTargetState {
        format,
        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        write_mask: wgpu::ColorWrites::ALL,
    })]
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct Uniforms {
    transform: [f32; 16],
    scale: f32,
    // Uniforms must be aligned to their largest member,
    // this uses a mat4x4<f32> which aligns to 16, so align to that
    _padding: [f32; 3],
}

impl Uniforms {
    fn new(transformation: Transformation, scale: f32) -> Uniforms {
        Self {
            transform: *transformation.as_ref(),
            scale,
            _padding: [0.0; 3],
        }
    }
}

impl Default for Uniforms {
    fn default() -> Self {
        Self {
            transform: *Transformation::IDENTITY.as_ref(),
            scale: 1.0,
            _padding: [0.0; 3],
        }
    }
}
