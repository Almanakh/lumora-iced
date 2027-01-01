//! Connect a window with a renderer.
use crate::core::Color;
use crate::core::time::Duration;
use crate::graphics::color;
use crate::graphics::compositor;
use crate::graphics::error;
use crate::graphics::{self, Shell, Viewport};
use crate::loss::Loss;
use crate::settings::{self, Settings};
use crate::window::screen;
use crate::{Engine, Renderer};

use std::mem::ManuallyDrop;
use std::ptr;

/// A window graphics backend for iced powered by `wgpu`.
pub struct Compositor {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    engine: Engine,
    settings: Settings,
}

/// A compositor error.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The surface creation failed.
    #[error("the surface creation failed: {0}")]
    SurfaceCreationFailed(#[from] wgpu::CreateSurfaceError),
    /// The surface is not compatible.
    #[error("the surface is not compatible")]
    IncompatibleSurface,
    /// No adapter was found for the options requested.
    #[error("no adapter was found for the options requested: {0:?}")]
    NoAdapterFound(String),
    /// No device request succeeded.
    #[error("no device request succeeded: {0:?}")]
    RequestDeviceFailed(Vec<(wgpu::Limits, wgpu::RequestDeviceError)>),
}

impl From<Error> for graphics::Error {
    fn from(error: Error) -> Self {
        Self::GraphicsAdapterNotFound {
            backend: "wgpu",
            reason: error::Reason::RequestFailed(error.to_string()),
        }
    }
}

/// The name of a backend: `wgpu` on a card that is drawn by the processor.
const SOFTWARE: &str = "wgpu-software";

impl Compositor {
    /// Requests a new [`Compositor`] with the given [`Settings`].
    ///
    /// Returns `None` if no compatible graphics adapter could be found.
    pub async fn request<W: compositor::Window>(
        settings: Settings,
        compatible_window: Option<W>,
        shell: Shell,
    ) -> Result<Self, Error> {
        Self::find(settings, compatible_window, shell, false).await
    }

    async fn find<W: compositor::Window>(
        settings: Settings,
        compatible_window: Option<W>,
        shell: Shell,
        is_software: bool,
    ) -> Result<Self, Error> {
        let instance = wgpu::util::new_instance_with_webgpu_detection(
            &wgpu::InstanceDescriptor {
                backends: settings.backends,
                flags: if cfg!(feature = "strict-assertions") {
                    wgpu::InstanceFlags::debugging()
                } else {
                    wgpu::InstanceFlags::empty()
                },
                // Lumora: the wait for a frame is ours, see `screen`.
                backend_options: wgpu::BackendOptions {
                    dx12: wgpu::Dx12BackendOptions {
                        latency_waitable_object:
                            wgpu_types::Dx12UseFrameLatencyWaitableObject::DontWait,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await;

        log::info!("{settings:#?}");

        #[cfg(not(target_arch = "wasm32"))]
        if log::max_level() >= log::LevelFilter::Info {
            let available_adapters: Vec<_> = instance
                .enumerate_adapters(settings.backends)
                .iter()
                .map(wgpu::Adapter::get_info)
                .collect();
            log::info!("Available adapters: {available_adapters:#?}");
        }

        #[allow(unsafe_code)]
        let compatible_surface = compatible_window
            .and_then(|window| instance.create_surface(window).ok());

        let adapter_options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::from_env()
                .unwrap_or(wgpu::PowerPreference::HighPerformance),
            compatible_surface: compatible_surface.as_ref(),
            force_fallback_adapter: is_software,
        };

        let adapter =
            instance.request_adapter(&adapter_options).await.map_err(
                |_error| Error::NoAdapterFound(format!("{adapter_options:?}")),
            )?;

        log::info!("Selected: {:#?}", adapter.get_info());

        let (format, alpha_mode) = compatible_surface
            .as_ref()
            .and_then(|surface| {
                let capabilities = surface.get_capabilities(&adapter);

                let formats = capabilities.formats.iter().copied();

                log::info!("Available formats: {formats:#?}");

                let mut formats = formats.filter(|format| {
                    format.required_features() == wgpu::Features::empty()
                });

                let format = if color::GAMMA_CORRECTION {
                    formats.find(wgpu::TextureFormat::is_srgb)
                } else {
                    formats.find(|format| !wgpu::TextureFormat::is_srgb(format))
                };

                let format = format.or_else(|| {
                    log::warn!("No format found!");

                    capabilities.formats.first().copied()
                });

                let alpha_modes = capabilities.alpha_modes;

                log::info!("Available alpha modes: {alpha_modes:#?}");

                // All that is drawn is premultiplied, the clear color too
                let preferred_alpha = if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                {
                    wgpu::CompositeAlphaMode::PreMultiplied
                } else if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
                {
                    wgpu::CompositeAlphaMode::PostMultiplied
                } else {
                    wgpu::CompositeAlphaMode::Auto
                };

                format.zip(Some(preferred_alpha))
            })
            .ok_or(Error::IncompatibleSurface)?;

        log::info!(
            "Selected format: {format:?} with alpha mode: {alpha_mode:?}"
        );

        #[cfg(target_arch = "wasm32")]
        let limits = [wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter.limits())];

        #[cfg(not(target_arch = "wasm32"))]
        let limits = [
            wgpu::Limits::default().using_resolution(adapter.limits()),
            wgpu::Limits::downlevel_defaults()
                .using_resolution(adapter.limits()),
        ];

        let limits = limits.into_iter().map(|limits| wgpu::Limits {
            max_bind_groups: 2,
            max_non_sampler_bindings: 2048,
            ..limits
        });

        let mut errors = Vec::new();

        for required_limits in limits {
            let result = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some(
                        "iced_wgpu::window::compositor device descriptor",
                    ),
                    required_features: wgpu::Features::empty(),
                    required_limits: required_limits.clone(),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(
                    ),
                })
                .await;

            match result {
                Ok((device, queue)) => {
                    let loss = Loss::watch(&device, shell.clone());

                    let engine = loss.guard(&device.clone(), || {
                        Engine::new(
                            &adapter,
                            device,
                            queue,
                            format,
                            settings.antialiasing,
                            shell,
                        )
                    });

                    let Some(mut engine) = engine else {
                        // Lost before it was of any use
                        return Err(Error::RequestDeviceFailed(errors));
                    };

                    engine.loss = loss;

                    return Ok(Compositor {
                        instance,
                        adapter,
                        format,
                        alpha_mode,
                        engine,
                        settings,
                    });
                }
                Err(error) => {
                    errors.push((required_limits, error));
                }
            }
        }

        Err(Error::RequestDeviceFailed(errors))
    }
}

/// Creates a [`Compositor`] with the given [`Settings`] and window.
pub async fn new<W: compositor::Window>(
    settings: Settings,
    compatible_window: W,
    shell: Shell,
) -> Result<Compositor, Error> {
    Compositor::request(settings, Some(compatible_window), shell).await
}

/// Presents the given primitives with the given [`Compositor`].
pub fn present(
    renderer: &mut Renderer,
    surface: &mut wgpu::Surface<'static>,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let device = renderer.engine.device.clone();
    let loss = renderer.engine.loss.clone();

    // Before the wait: a lost card does not say when it is over
    if loss.has_happened(&device) {
        return Err(compositor::SurfaceError::Lost);
    }

    // Lumora: if it was not waited for before the frame
    if !renderer.screen.wait(|| screen::gate(surface)) {
        return Err(compositor::SurfaceError::Timeout);
    }

    // And after it: this is where most of the time of a frame goes
    if loss.has_happened(&device) {
        return Err(compositor::SurfaceError::Lost);
    }

    let result = loss
        .guard(&device, || {
            present_frame(
                renderer,
                surface,
                viewport,
                background_color,
                on_pre_present,
            )
        })
        .unwrap_or(Err(compositor::SurfaceError::Lost));

    match result {
        Ok(()) => renderer.screen.show(),
        Err(
            compositor::SurfaceError::Lost | compositor::SurfaceError::Other,
        ) => renderer.screen.forget(),
        Err(_) => {}
    }

    result
}

fn present_frame(
    renderer: &mut Renderer,
    surface: &mut wgpu::Surface<'static>,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let is_lost = |renderer: &Renderer| {
        renderer.engine.loss.has_happened(&renderer.engine.device)
    };

    match surface.get_current_texture() {
        Ok(frame) => {
            let frame = Frame::new(frame);

            let view = &frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            let _submission = renderer.present(
                Some(background_color),
                frame.texture.format(),
                view,
                viewport,
            );

            if is_lost(renderer) {
                return Err(compositor::SurfaceError::Lost);
            }

            // Present the frame
            on_pre_present();
            frame.show();

            Ok(())
        }
        Err(_error) if is_lost(renderer) => Err(compositor::SurfaceError::Lost),
        Err(error) => match error {
            wgpu::SurfaceError::Timeout => {
                Err(compositor::SurfaceError::Timeout)
            }
            wgpu::SurfaceError::Outdated => {
                Err(compositor::SurfaceError::Outdated)
            }
            wgpu::SurfaceError::Lost => Err(compositor::SurfaceError::Lost),
            wgpu::SurfaceError::OutOfMemory => {
                Err(compositor::SurfaceError::OutOfMemory)
            }
            wgpu::SurfaceError::Other => Err(compositor::SurfaceError::Other),
        },
    }
}

/// A frame that is drawn into and shown.
///
/// `wgpu` gives back to the surface a frame that is not shown, and panics when
/// it cannot, on a lost card. This one frees what it holds of the card and
/// asks nothing: otherwise the surface would hold it, and the device with it.
/// The instance of `wgpu` is kept by what is left, once for each card lost.
struct Frame {
    texture: wgpu::Texture,
    surface: Option<wgpu::SurfaceTexture>,
    is_shown: bool,
}

impl Frame {
    fn new(surface: wgpu::SurfaceTexture) -> Self {
        Self {
            texture: surface.texture.clone(),
            surface: Some(surface),
            is_shown: false,
        }
    }

    fn show(mut self) {
        if let Some(surface) = self.surface.take() {
            surface.present();
        }

        self.is_shown = true;
    }
}

impl Drop for Frame {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.is_shown {
            return;
        }

        self.texture.destroy();

        if let Some(surface) = self.surface.take() {
            let surface = ManuallyDrop::new(surface);

            // SAFETY: the surface texture is never looked at again, and its
            // own drop does not run: the texture is dropped once.
            drop(unsafe { ptr::read(&raw const surface.texture) });
        }
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = wgpu::Surface<'static>;

    async fn with_backend(
        settings: graphics::Settings,
        _display: impl compositor::Display,
        compatible_window: impl compositor::Window,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        match backend {
            None | Some("wgpu" | SOFTWARE) => {
                let mut settings = Settings::from(settings);

                if let Some(backends) = wgpu::Backends::from_env() {
                    settings.backends = backends;
                }

                if let Some(present_mode) = settings::present_mode_from_env() {
                    settings.present_mode = present_mode;
                }

                Ok(Compositor::find(
                    settings,
                    Some(compatible_window),
                    shell,
                    backend == Some(SOFTWARE),
                )
                .await?)
            }
            Some(backend) => Err(graphics::Error::GraphicsAdapterNotFound {
                backend: "wgpu",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.engine.clone(),
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let mut surface = self
            .instance
            .create_surface(window)
            .expect("Create surface");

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
        surface.configure(
            &self.engine.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                present_mode: self.settings.present_mode,
                width,
                height,
                alpha_mode: self.alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 1,
            },
        );
    }

    fn information(&self) -> compositor::Information {
        let information = self.adapter.get_info();

        compositor::Information {
            adapter: information.name,
            backend: format!("{:?}", information.backend),
        }
    }

    fn is_screen_ready(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &Self::Surface,
        refresh: impl FnOnce() -> Option<Duration>,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        renderer
            .screen
            .is_ready(|| screen::gate(surface), refresh, wake)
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
        let device = renderer.engine.device.clone();
        let loss = renderer.engine.loss.clone();

        (!loss.has_happened(&device))
            .then(|| {
                loss.guard(&device, || {
                    renderer.screenshot(viewport, background_color)
                })
            })
            .flatten()
            .unwrap_or_else(|| {
                // The card is lost, there is nothing to look at
                let size = viewport.physical_size();

                vec![0; size.width as usize * size.height as usize * 4]
            })
    }

    fn is_lost(&self) -> bool {
        self.engine.loss.has_happened(&self.engine.device)
    }
}
