//! The graphics card goes away under a window, and the window stays.
//!
//! `cargo run --example lost_card --features canvas,image,advanced`
//!
//! On Windows the button takes the card from this program alone, as a crash or
//! an update of its driver does. It has to be drawn by DirectX 12 for that: set
//! `WGPU_BACKEND=dx12` if Vulkan is taken first. With `-- --check` the program presses it by
//! itself, compares the window before and after, and says in its exit code
//! whether they are the same on another card. On other systems something else
//! has to take the card meanwhile.
use iced::widget::{button, canvas, column, image, row, shader, text};
use iced::{
    Center, Color, Element, Point, Rectangle, Renderer, Task, Theme, mouse,
    wgpu, window,
};

use std::process;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

/// Whether the next frame takes the card away, in the midst of its making.
static LOSE: AtomicBool = AtomicBool::new(false);

/// How many cards there were: each one gets the shader anew.
static CARDS: AtomicUsize = AtomicUsize::new(0);

fn main() -> iced::Result {
    iced::application(Window::new, Window::update, Window::view)
        .title("lumora-iced: a lost card")
        .theme(Theme::Dark)
        .window_size((600.0, 380.0))
        .run()
}

struct Window {
    circles: canvas::Cache,
    picture: image::Handle,
    is_check: bool,
    is_long: bool,
    before: Option<window::Screenshot>,
}

#[derive(Debug, Clone)]
enum Message {
    Lose,
    Tick(usize),
    Seen(window::Screenshot),
}

impl Window {
    fn new() -> (Self, Task<Message>) {
        let pixels: Vec<u8> = (0..64 * 64)
            .flat_map(|i| [(i % 64 * 4) as u8, (i / 64 * 4) as u8, 120, 255])
            .collect();

        let is_check = std::env::args().any(|argument| argument == "--check");

        let window = Self {
            circles: canvas::Cache::new(),
            picture: image::Handle::from_rgba(64, 64, pixels),
            is_check,
            is_long: false,
            before: None,
        };

        (window, if is_check { tick(1) } else { Task::none() })
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Lose => {
                LOSE.store(true, Ordering::Relaxed);

                Task::none()
            }
            Message::Tick(n) => {
                if n == 10 {
                    LOSE.store(true, Ordering::Relaxed);
                }

                // Many new letters need a new place on the card, in the very
                // frame that has none
                self.is_long = (10..50).contains(&n);

                let look = if n == 5 || n == 100 {
                    window::latest()
                        .and_then(window::screenshot)
                        .map(Message::Seen)
                } else {
                    Task::none()
                };

                Task::batch([look, tick(n + 1)])
            }
            Message::Seen(now) => {
                let Some(before) = &self.before else {
                    self.before = Some(now);
                    return Task::none();
                };

                let different = before
                    .rgba
                    .iter()
                    .zip(now.rgba.iter())
                    .filter(|(a, b)| a != b)
                    .count();

                let cards = CARDS.load(Ordering::Relaxed);
                println!("{cards} cards, {different} different bytes");

                // For whoever looks at the screen itself
                thread::sleep(Duration::from_millis(500));

                process::exit(i32::from(cards < 2 || different > 0));
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let can_lose = cfg!(windows) && !self.is_check;

        column![
            text("The card goes, the window stays").size(24),
            text(if self.is_long { LONG } else { "" }).size(2),
            canvas(Circles(&self.circles)).width(560).height(90),
            row![
                image(&self.picture).width(64).height(64),
                shader(Red).width(100).height(64),
                button("Lose the card")
                    .on_press_maybe(can_lose.then_some(Message::Lose)),
            ]
            .spacing(20)
            .align_y(Center),
        ]
        .spacing(20)
        .padding(20)
        .into()
    }
}

/// The next of the ticks of a check, 20 in a second.
fn tick(n: usize) -> Task<Message> {
    let wait = async { thread::sleep(Duration::from_millis(50)) };

    Task::perform(wait, move |()| Message::Tick(n))
}

const LONG: &str = match str::from_utf8(&[b'o'; 4000]) {
    Ok(long) => long,
    Err(_) => "",
};

/// Shapes that are kept between frames, on the card too.
struct Circles<'a>(&'a canvas::Cache);

impl canvas::Program<Message> for Circles<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        vec![self.0.draw(renderer, bounds.size(), |frame| {
            for i in 0..20u8 {
                let center = Point::new(20.0 + f32::from(i) * 26.0, 20.0);
                let color = Color::from_rgb8(255, i * 12, 50);

                frame.fill(&canvas::Path::circle(center, 10.0), color);
            }

            frame.fill_text(canvas::Text {
                content: "Words of a canvas".to_owned(),
                position: Point::new(10.0, 50.0),
                color: Color::WHITE,
                ..canvas::Text::default()
            });
        })]
    }
}

/// A shader of the program: it must be made anew for the next card.
#[derive(Debug)]
struct Red;

struct Pipeline(wgpu::RenderPipeline);

impl shader::Program<Message> for Red {
    type State = ();
    type Primitive = Self;

    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Self {
        Self
    }
}

impl shader::Primitive for Red {
    type Pipeline = Pipeline;

    fn prepare(
        &self,
        _pipeline: &mut Pipeline,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &shader::Viewport,
    ) {
        if LOSE.swap(false, Ordering::Relaxed) {
            lose(device);
        }
    }

    fn draw(
        &self,
        pipeline: &Pipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
    ) -> bool {
        render_pass.set_pipeline(&pipeline.0);
        render_pass.draw(0..3, 0..1);

        true
    }
}

impl shader::Pipeline for Pipeline {
    fn new(
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let _ = CARDS.fetch_add(1, Ordering::Relaxed);

        let module =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });

        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview: None,
                cache: None,
            }),
        )
    }
}

const SHADER: &str = "
@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(i & 1u), f32(i >> 1u));

    return vec4<f32>(corner * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fragment() -> @location(0) vec4<f32> {
    return vec4<f32>(0.6, 0.0, 0.1, 1.0);
}
";

/// Tells the driver that the card has a fault, for this program alone.
#[cfg(windows)]
#[allow(unsafe_code)]
fn lose(device: &wgpu::Device) {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    use windows::core::Interface;

    // SAFETY: the device is not destroyed by hand. It is lost afterwards, and
    // that is what `wgpu` has to live with at any moment.
    unsafe {
        let Some(device) = device.as_hal::<wgpu::hal::api::Dx12>() else {
            println!("This is not DirectX 12: set WGPU_BACKEND=dx12");
            return;
        };

        match device.raw_device().cast::<ID3D12Device5>() {
            Ok(device) => device.RemoveDevice(),
            Err(error) => println!("Windows is too old: {error}"),
        }
    }
}

/// Asks the card many times whether it is ready. Whoever takes it away meanwhile
/// can count, and do it here.
#[cfg(not(windows))]
fn lose(device: &wgpu::Device) {
    use std::panic;

    // `wgpu` panics here on a lost card, and the frame has to go on without it
    let _ = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        for _ in 0..1000 {
            let _ = device.poll(wgpu::PollType::Poll);
        }
    }));
}
