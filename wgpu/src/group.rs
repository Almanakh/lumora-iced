//! A part of the window drawn to a texture of its own and laid as one picture:
//! paler, blurred, recolored, cut by round corners, turned. `iced_tiny_skia` does the same with the
//! same numbers, in `tiny_skia/src/group.rs`: a change here is a change there.
//!
//! All the passes of a frame are counted in [`State::prepare`]; [`State::lay`] only runs them.
use crate::core::renderer::{self, Blend, Filter};
use crate::core::{Rectangle, Size, Transformation};
use crate::graphics::blur::Plan;
use crate::graphics::layer::{self, Group};
use crate::layer::Layer;

use std::borrow::Cow;
use std::mem;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

/// Frames without a group after which its textures are given back.
const PATIENCE: usize = 120;

/// The room a step takes in the buffer: every card can start a uniform there.
const STRIDE: u64 = 512;

/// The pipelines, made when a group is first drawn: a program without groups does not pay for them.
#[derive(Debug, Clone)]
pub struct Pipeline {
    format: wgpu::TextureFormat,
    made: Arc<OnceLock<Made>>,
}

#[derive(Debug)]
struct Made {
    sampler: wgpu::Sampler,
    steps: wgpu::BindGroupLayout,
    pictures: wgpu::BindGroupLayout,
    /// In the place of what is there.
    copy: wgpu::RenderPipeline,
    /// Over what is there.
    copy_over: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    lay: wgpu::RenderPipeline,
    /// Only takes away from what is there.
    mask: wgpu::RenderPipeline,
    /// Added to what is there.
    add: wgpu::RenderPipeline,
}

impl Pipeline {
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            made: Arc::default(),
        }
    }

    fn made(&self, device: &wgpu::Device) -> &Made {
        self.made.get_or_init(|| Made::new(device, self.format))
    }
}

impl Made {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let steps =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("iced_wgpu::group steps layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: wgpu::BufferSize::new(
                                mem::size_of::<Uniforms>() as u64,
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(
                            wgpu::SamplerBindingType::Filtering,
                        ),
                        count: None,
                    },
                ],
            });

        let picture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float {
                    filterable: true,
                },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        // Both in one group: iced asks a card for two groups, and no more.
        let pictures =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("iced_wgpu::group pictures layout"),
                entries: &[picture(0), picture(1)],
            });

        let shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("iced_wgpu::group shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                    "shader/group.wgsl"
                ))),
            });

        let layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("iced_wgpu::group pipeline layout"),
                bind_group_layouts: &[&steps, &pictures],
                push_constant_ranges: &[],
            });

        let pipeline = |entry: &str, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("iced_wgpu::group pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options:
                        wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options:
                        wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };

        let replace = wgpu::BlendState::REPLACE;
        let over = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;
        let share = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::SrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let mask = wgpu::BlendState {
            color: share,
            alpha: share,
        };
        let sum = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let add = wgpu::BlendState {
            color: sum,
            alpha: sum,
        };

        Self {
            copy: pipeline("fs_copy", replace),
            copy_over: pipeline("fs_copy", over),
            blur: pipeline("fs_blur", replace),
            lay: pipeline("fs_lay", over),
            mask: pipeline("fs_lay", mask),
            add: pipeline("fs_lay", add),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("iced_wgpu::group sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..wgpu::SamplerDescriptor::default()
            }),
            steps,
            pictures,
        }
    }
}

/// Where a picture is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The window.
    Window,
    /// The picture of a group that is in so many others.
    Group(usize),
    /// One of the textures pictures are blurred on.
    Scratch(usize),
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Copy,
    Blur,
    Lay,
    Mask,
    Add,
}

/// A pass: a rectangle of `to` painted with `from`.
#[derive(Debug, Clone, Copy)]
struct Step {
    kind: Kind,
    from: Place,
    under: Place,
    to: Place,
    uniforms: Uniforms,
    /// Where it may paint; `None` — all of its rectangle.
    cut: Option<Rectangle<u32>>,
}

/// A group of the frame.
#[derive(Debug)]
struct Plate {
    layers: Range<usize>,
    depth: usize,
    /// The passes that lay it. None — there is nothing to see.
    steps: Range<usize>,
}

#[derive(Debug)]
struct Texture {
    view: wgpu::TextureView,
    size: Size<u32>,
}

/// The groups of a window.
#[derive(Debug, Default)]
pub struct State {
    plates: Vec<Plate>,
    steps: Vec<Step>,
    /// The window drawn to a texture first: a frame cannot be read, and glass reads what is under it.
    window: Option<Texture>,
    read: bool,
    groups: Vec<Texture>,
    scratch: Vec<Texture>,
    uniforms: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    /// What every step reads.
    pictures: Vec<wgpu::BindGroup>,
    idle: usize,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts the passes of the frame and makes what they need.
    pub fn prepare(
        &mut self,
        pipeline: &Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layers: &[Layer],
        groups: &[Group],
        size: Size<u32>,
        scale: f32,
    ) {
        self.plates.clear();
        self.steps.clear();
        self.read = false;

        if groups.is_empty() {
            return;
        }

        let screen = Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ));

        for (number, group) in groups.iter().enumerate() {
            let depth = std::iter::successors(group.parent, |parent| {
                groups[*parent].parent
            })
            .count();
            let start = self.steps.len();
            let area = layer::area(layers, groups, number);

            self.plan(group, depth, area, screen, scale);
            self.plates.push(Plate {
                layers: group.layers.clone(),
                depth,
                steps: start..self.steps.len(),
            });
        }

        if self.steps.is_empty() {
            return;
        }

        self.read = self
            .steps
            .iter()
            .any(|step| [step.from, step.under].contains(&Place::Window));
        if self.read {
            self.steps
                .push(Step::copy(Place::Window, Place::Window, screen));
        }

        self.make(pipeline.made(device), pipeline.format, device, size);

        let mut bytes = vec![0; self.steps.len() * STRIDE as usize];
        for at in 0..self.steps.len() {
            let Step {
                from, under, to, ..
            } = self.steps[at];
            let dimensions = |place| {
                let size = match place {
                    Place::Window => size,
                    Place::Group(depth) => self.groups[depth].size,
                    Place::Scratch(number) => self.scratch[number].size,
                };
                [size.width as f32, size.height as f32]
            };
            let ([w, h], [from_w, from_h], [under_w, under_h]) =
                (dimensions(to), dimensions(from), dimensions(under));
            let uniforms = &mut self.steps[at].uniforms;

            uniforms.sizes = [w, h, from_w, from_h];
            uniforms.under_size = [under_w, under_h, 0.0, 0.0];

            let start = at * STRIDE as usize;
            bytes[start..start + mem::size_of::<Uniforms>()]
                .copy_from_slice(bytemuck::bytes_of(uniforms));
        }

        let (buffer, _) = self.uniforms.as_ref().expect("Uniforms of groups");
        queue.write_buffer(buffer, 0, &bytes);

        let made = pipeline.made(device);
        self.pictures = self
            .steps
            .iter()
            .map(|step| {
                let entry = |binding, place| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(
                        self.picture(place),
                    ),
                };
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("iced_wgpu::group pictures"),
                    layout: &made.pictures,
                    entries: &[entry(0, step.from), entry(1, step.under)],
                })
            })
            .collect();
    }

    /// The passes that lay one group.
    fn plan(
        &mut self,
        group: &Group,
        depth: usize,
        area: layer::Area,
        screen: Rectangle,
        scale: f32,
    ) {
        let scaling = Transformation::scale(scale);
        let effect = group.on_screen(scaling);
        let Some(back) = effect.transform.inverse() else {
            return;
        };
        let Some(place) = outwards(area.painted * scale)
            .intersection(&nearest(group.clip * scale))
            .and_then(|place| place.intersection(&screen))
            .and_then(Rectangle::snap)
        else {
            return;
        };

        let to = match depth {
            0 => Place::Window,
            _ => Place::Group(depth - 1),
        };
        let mut scratch = 0;

        let seen = back
            .around_bounds(place.into())
            .expand(effect.filter.reach() + 1.0);
        let content = area
            .content
            .and_then(|content| {
                outwards(content * scale).intersection(&outwards(seen))
            })
            .and_then(|content| content.intersection(&screen))
            .map(|content| {
                let picture = Picture::whole(Place::Group(depth), content);

                self.blurred(picture, &effect.filter, false, &mut scratch)
            });

        // Lumora: a picture that is mixed with what is there reads it too, where it is laid and
        // as it is. Glass is never mixed: `with_group` lays it first.
        let mixed = mode(effect.blend) > 0;
        let backdrop = if mixed {
            let under = Picture::whole(to, place.into());

            Some(self.blurred(under, &Filter::NONE, true, &mut scratch))
        } else if effect.backdrop.is_none() {
            None
        } else {
            outwards(effect.transform.around_bounds(effect.bounds))
                .intersection(&screen)
                .map(|under| {
                    let picture = Picture::whole(to, under);

                    self.blurred(picture, &effect.backdrop, true, &mut scratch)
                })
        };

        let mask = effect.blend == Blend::Mask;
        if content.is_none() && (backdrop.is_none() || mixed) && !mask {
            return;
        }

        let turn = effect.transform;
        let mut uniforms = Uniforms::painting(place.into());
        uniforms.back_x = [back.a, back.c, back.x, 0.0];
        uniforms.back_y = [back.b, back.d, back.y, 0.0];
        uniforms.bounds = corners(effect.bounds);
        uniforms.radius = effect.radius.into();
        uniforms.color = effect.filter.color;
        uniforms.under_color = effect.backdrop.color;
        uniforms.fine[0] = (turn.a * turn.d - turn.b * turn.c).abs().sqrt();
        uniforms.fine[1] = f32::from(mode(effect.blend));
        uniforms.flags = [
            effect.opacity.clamp(0.0, 1.0),
            f32::from(u8::from(effect.clip)),
            f32::from(u8::from(content.is_some())),
            f32::from(u8::from(backdrop.is_some())),
        ];

        // Both have to be something for the card: what is not there is not read. An empty mask has neither.
        let from = content.or(backdrop).unwrap_or_else(|| {
            let any = Rectangle::with_size(Size::new(1.0, 1.0));
            let any = Picture::whole(to, any);
            self.blurred(any, &Filter::NONE, true, &mut scratch)
        });
        let under = backdrop.unwrap_or(from);
        uniforms.source = from.reading();
        uniforms.edge = EVERYWHERE;
        uniforms.under = under.reading();
        uniforms.under_edge = under.edge();

        self.steps.push(Step {
            kind: match effect.blend {
                Blend::Mask => Kind::Mask,
                Blend::PlusLighter => Kind::Add,
                _ => Kind::Lay,
            },
            from: from.place,
            under: under.place,
            to,
            uniforms,
            cut: Some(place),
        });
    }

    /// The passes that blur a picture, and where the result is. Glass (`held`) is always taken off
    /// what it lies on: a picture cannot be read while it is painted.
    fn blurred(
        &mut self,
        mut picture: Picture,
        filter: &Filter,
        held: bool,
        scratch: &mut usize,
    ) -> Picture {
        let plan = Plan::new(filter.blur);
        if plan.is_none() && !held {
            return picture;
        }

        let first = *scratch;
        *scratch += 2;
        let mut next = first;
        let mut turn = || {
            let place = Place::Scratch(next);
            next = first + (next - first + 1) % 2;
            place
        };

        let Some(plan) = plan else {
            return self.pass(picture, turn(), 1.0, held, Kind::Copy, [0.0; 4]);
        };

        if !held {
            // Room for what the blur spreads, and one more pixel, clear, for the edge to fade to.
            let step = plan.step() as f32;
            let room = (plan.radius() + 1) as f32 * step;
            picture.area = Rectangle {
                x: picture.area.x - room,
                y: picture.area.y - room,
                width: (picture.area.width / step).ceil() * step + room * 2.0,
                height: (picture.area.height / step).ceil() * step + room * 2.0,
            };
        }

        for _ in 0..plan.halvings {
            picture =
                self.pass(picture, turn(), 2.0, held, Kind::Copy, [0.0; 4]);
        }

        let radius = plan.radius() as f32;
        for [x, y] in [[1.0, 0.0], [0.0, 1.0]] {
            let blur = [x, y, plan.deviation, radius];
            picture = self.pass(picture, turn(), 1.0, held, Kind::Blur, blur);
        }

        picture
    }

    /// One pass from a picture to a scratch texture, `smaller` times smaller.
    fn pass(
        &mut self,
        picture: Picture,
        to: Place,
        smaller: f32,
        held: bool,
        kind: Kind,
        blur: [f32; 4],
    ) -> Picture {
        let step = picture.step * smaller;
        let size = Size::new(
            (picture.area.width / step).ceil(),
            (picture.area.height / step).ceil(),
        );
        let mut uniforms = Uniforms::painting(Rectangle::with_size(size));

        uniforms.source = [
            smaller,
            (picture.area.x - picture.corner.0) / picture.step,
            (picture.area.y - picture.corner.1) / picture.step,
            0.0,
        ];
        uniforms.edge = if held { picture.edge() } else { EVERYWHERE };
        uniforms.blur = blur;

        self.steps.push(Step {
            kind,
            from: picture.place,
            under: picture.place,
            to,
            uniforms,
            cut: None,
        });

        Picture {
            place: to,
            area: picture.area,
            corner: (picture.area.x, picture.area.y),
            step,
        }
    }

    /// The textures and the buffer for the steps.
    fn make(
        &mut self,
        made: &Made,
        format: wgpu::TextureFormat,
        device: &wgpu::Device,
        size: Size<u32>,
    ) {
        let texture = |size: Size<u32>| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu::group picture"),
                size: wgpu::Extent3d {
                    width: size.width,
                    height: size.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });

            Texture {
                view: texture
                    .create_view(&wgpu::TextureViewDescriptor::default()),
                size,
            }
        };

        // The pictures of groups are drawn like the window, so they are as large as it.
        let depth = self
            .plates
            .iter()
            .map(|plate| plate.depth + 1)
            .max()
            .unwrap_or(0);
        self.groups.retain(|texture| texture.size == size);
        self.groups.truncate(depth);
        while self.groups.len() < depth {
            self.groups.push(texture(size));
        }

        if self.window.as_ref().is_some_and(|it| it.size != size) {
            self.window = None;
        }
        if self.read && self.window.is_none() {
            self.window = Some(texture(size));
        }

        let needed = self
            .steps
            .iter()
            .filter_map(|step| match step.to {
                Place::Scratch(number) => {
                    let [_, _, w, h] = step.uniforms.area;
                    Some((number, Size::new(w as u32, h as u32)))
                }
                _ => None,
            })
            .fold(Vec::new(), |mut sizes: Vec<Size<u32>>, (number, size)| {
                if sizes.len() <= number {
                    sizes.resize(number + 1, Size::new(1, 1));
                }
                let most = &mut sizes[number];
                most.width = most.width.max(size.width);
                most.height = most.height.max(size.height);
                sizes
            });
        self.scratch.truncate(needed.len());
        for (number, needed) in needed.into_iter().enumerate() {
            match self.scratch.get(number) {
                Some(it)
                    if it.size.width >= needed.width
                        && it.size.height >= needed.height => {}
                // A moving glass asks for another size in every frame: it grows by large steps.
                it => {
                    let had = it.map_or(Size::new(1, 1), |it| it.size);
                    let side = |had: u32, needed: u32| {
                        had.max(needed).next_multiple_of(256)
                    };
                    let grown = texture(Size::new(
                        side(had.width, needed.width),
                        side(had.height, needed.height),
                    ));
                    if number < self.scratch.len() {
                        self.scratch[number] = grown;
                    } else {
                        self.scratch.push(grown);
                    }
                }
            }
        }

        let bytes = self.steps.len() as u64 * STRIDE;
        if self
            .uniforms
            .as_ref()
            .is_none_or(|(buffer, _)| buffer.size() < bytes)
        {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("iced_wgpu::group steps"),
                size: bytes.next_power_of_two(),
                usage: wgpu::BufferUsages::UNIFORM
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group =
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("iced_wgpu::group steps"),
                    layout: &made.steps,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(
                                wgpu::BufferBinding {
                                    buffer: &buffer,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(
                                        mem::size_of::<Uniforms>() as u64,
                                    ),
                                },
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(
                                &made.sampler,
                            ),
                        },
                    ],
                });
            self.uniforms = Some((buffer, bind_group));
        }
    }

    /// Whether the layer is in a group nobody sees: it is neither prepared nor drawn.
    pub fn hides(&self, layer: usize) -> bool {
        self.plates.iter().any(|plate| {
            plate.steps.is_empty() && plate.layers.contains(&layer)
        })
    }

    /// The seen groups that start at the layer, the outer ones first.
    pub fn starting(&self, layer: usize) -> impl Iterator<Item = usize> {
        self.plates
            .iter()
            .enumerate()
            .filter(move |(_, plate)| {
                plate.layers.start == layer && !plate.steps.is_empty()
            })
            .map(|(number, _)| number)
    }

    /// Whether the group has no layers from `layer` on.
    pub fn is_over(&self, group: usize, layer: usize) -> bool {
        self.plates[group].layers.end <= layer
    }

    /// Where what is drawn goes: into the last of the groups that are `open`, or into the window.
    pub fn target<'a>(
        &'a self,
        open: &[usize],
        frame: &'a wgpu::TextureView,
    ) -> &'a wgpu::TextureView {
        match open.last() {
            Some(group) => &self.groups[self.plates[*group].depth].view,
            None => self.view(Place::Window, frame),
        }
    }

    fn view<'a>(
        &'a self,
        place: Place,
        frame: &'a wgpu::TextureView,
    ) -> &'a wgpu::TextureView {
        match place {
            Place::Window => self
                .window
                .as_ref()
                .filter(|_| self.read)
                .map_or(frame, |window| &window.view),
            Place::Group(depth) => &self.groups[depth].view,
            Place::Scratch(number) => &self.scratch[number].view,
        }
    }

    fn picture(&self, place: Place) -> &wgpu::TextureView {
        &match place {
            Place::Window => self.window.as_ref().expect("Picture of window"),
            Place::Group(depth) => &self.groups[depth],
            Place::Scratch(number) => &self.scratch[number],
        }
        .view
    }

    /// Lays a finished group on what is under it.
    pub fn lay(
        &self,
        pipeline: &Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::TextureView,
        group: usize,
    ) {
        let Some(made) = pipeline.made.get() else {
            return;
        };

        for at in self.plates[group].steps.clone() {
            let step = &self.steps[at];
            let pipeline = match step.kind {
                Kind::Copy => &made.copy,
                Kind::Blur => &made.blur,
                Kind::Lay => &made.lay,
                Kind::Mask => &made.mask,
                Kind::Add => &made.add,
            };
            self.run(at, pipeline, encoder, self.view(step.to, frame));
        }
    }

    /// Puts the window on the frame, if it was drawn beside it. `over` keeps what is there.
    pub fn finish(
        &self,
        pipeline: &Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::TextureView,
        over: bool,
    ) {
        if !self.read {
            return;
        }
        let Some(made) = pipeline.made.get() else {
            return;
        };
        let pipeline = if over { &made.copy_over } else { &made.copy };

        self.run(self.steps.len() - 1, pipeline, encoder, frame);
    }

    fn run(
        &self,
        at: usize,
        pipeline: &wgpu::RenderPipeline,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
    ) {
        let step = &self.steps[at];
        let (_, uniforms) = self.uniforms.as_ref().expect("Uniforms of groups");
        let load = match step.to {
            // What was blurred there before does not stay around the new picture.
            Place::Scratch(_) => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            _ => wgpu::LoadOp::Load,
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu::group step"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, uniforms, &[(at as u64 * STRIDE) as u32]);
        pass.set_bind_group(1, &self.pictures[at], &[]);
        if let Some(cut) = step.cut {
            pass.set_scissor_rect(cut.x, cut.y, cut.width, cut.height);
        }
        pass.draw(0..6, 0..1);
    }

    pub fn trim(&mut self) {
        if !self.plates.is_empty() {
            self.idle = 0;
            return;
        }

        self.idle += 1;
        if self.idle == PATIENCE {
            self.window = None;
            self.groups = Vec::new();
            self.scratch = Vec::new();
            self.pictures = Vec::new();
        }
    }
}

impl Step {
    fn copy(from: Place, to: Place, area: Rectangle) -> Self {
        let mut uniforms = Uniforms::painting(area);
        uniforms.source = [1.0, 0.0, 0.0, 0.0];
        uniforms.edge = EVERYWHERE;

        Self {
            kind: Kind::Copy,
            from,
            under: from,
            to,
            uniforms,
            cut: None,
        }
    }
}

/// A picture on the way to the screen.
#[derive(Debug, Clone, Copy)]
struct Picture {
    place: Place,
    /// The part of the screen it is of.
    area: Rectangle,
    /// The point of the screen in the corner of its texture.
    corner: (f32, f32),
    /// The side of its pixel on the screen.
    step: f32,
}

impl Picture {
    /// A part of a texture that is as large as the window.
    fn whole(place: Place, area: Rectangle) -> Self {
        Self {
            place,
            area,
            corner: (0.0, 0.0),
            step: 1.0,
        }
    }

    /// From a point of the screen to a pixel of the texture.
    fn reading(&self) -> [f32; 4] {
        [
            1.0 / self.step,
            -self.corner.0 / self.step,
            -self.corner.1 / self.step,
            0.0,
        ]
    }

    /// The middles of its last pixels, in pixels of the texture.
    fn edge(&self) -> [f32; 4] {
        let x = (self.area.x - self.corner.0) / self.step;
        let y = (self.area.y - self.corner.1) / self.step;

        [
            x + 0.5,
            y + 0.5,
            x + (self.area.width / self.step).ceil() - 0.5,
            y + (self.area.height / self.step).ceil() - 0.5,
        ]
    }
}

/// An edge of a picture that may be read anywhere.
const EVERYWHERE: [f32; 4] = [-1.0e6, -1.0e6, 1.0e6, 1.0e6];

#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Uniforms {
    area: [f32; 4],
    sizes: [f32; 4],
    source: [f32; 4],
    edge: [f32; 4],
    under: [f32; 4],
    under_edge: [f32; 4],
    under_size: [f32; 4],
    blur: [f32; 4],
    back_x: [f32; 4],
    back_y: [f32; 4],
    bounds: [f32; 4],
    radius: [f32; 4],
    color: [[f32; 4]; 3],
    under_color: [[f32; 4]; 3],
    flags: [f32; 4],
    fine: [f32; 4],
}

impl Uniforms {
    fn painting(area: Rectangle) -> Self {
        Self {
            area: corners(area),
            color: renderer::Filter::NONE.color,
            under_color: renderer::Filter::NONE.color,
            ..bytemuck::Zeroable::zeroed()
        }
    }
}

/// The number of a mode in `shader/group.wgsl`, or nothing for one that does not read
/// what is under the picture.
fn mode(blend: Blend) -> u8 {
    match blend {
        Blend::Multiply => 1,
        Blend::Screen => 2,
        Blend::Overlay => 3,
        Blend::Darken => 4,
        Blend::Lighten => 5,
        Blend::ColorDodge => 6,
        Blend::ColorBurn => 7,
        Blend::HardLight => 8,
        Blend::SoftLight => 9,
        Blend::Difference => 10,
        Blend::Exclusion => 11,
        Blend::Hue => 12,
        Blend::Saturation => 13,
        Blend::Color => 14,
        Blend::Luminosity => 15,
        _ => 0,
    }
}

fn corners(area: Rectangle) -> [f32; 4] {
    [area.x, area.y, area.width, area.height]
}

/// The whole pixels around `bounds`.
fn outwards(bounds: Rectangle) -> Rectangle {
    let (left, top) = (bounds.x.floor(), bounds.y.floor());

    Rectangle {
        x: left,
        y: top,
        width: (bounds.x + bounds.width).ceil() - left,
        height: (bounds.y + bounds.height).ceil() - top,
    }
}

/// The whole pixels a layer is cut by.
fn nearest(bounds: Rectangle) -> Rectangle {
    let (left, top) = (bounds.x.round(), bounds.y.round());

    Rectangle {
        x: left,
        y: top,
        width: (bounds.x + bounds.width).round() - left,
        height: (bounds.y + bounds.height).round() - top,
    }
}
