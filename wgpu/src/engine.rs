use crate::graphics::{Antialiasing, Shell};
use crate::group;
use crate::loss::Loss;
use crate::primitive;
use crate::quad;
use crate::text;
use crate::triangle;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// The graphics card a [`Renderer`](crate::Renderer) draws with.
#[derive(Debug, Clone)]
pub struct Card {
    id: u64,
    name: Arc<str>,
    is_software: bool,
}

impl Card {
    fn new(information: &wgpu::AdapterInfo) -> Self {
        static CARDS: AtomicU64 = AtomicU64::new(0);

        Self {
            id: CARDS.fetch_add(1, Ordering::Relaxed),
            name: information.name.as_str().into(),
            is_software: information.device_type == wgpu::DeviceType::Cpu,
        }
    }

    /// The number of the card in this program. Everything is made anew on a
    /// card that was lost and has come back, so it gets another number: this is
    /// how to find out that it was away.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The name its driver gives it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether it is a program, and the processor draws after all.
    pub fn is_software(&self) -> bool {
        self.is_software
    }
}

#[derive(Clone)]
pub struct Engine {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) format: wgpu::TextureFormat,
    /// Known only for a device of our own, see [`Loss::watch`].
    pub(crate) loss: Loss,
    pub(crate) card: Card,

    pub(crate) quad_pipeline: quad::Pipeline,
    pub(crate) text_pipeline: text::Pipeline,
    pub(crate) triangle_pipeline: triangle::Pipeline,
    pub(crate) group_pipeline: group::Pipeline,
    #[cfg(any(feature = "image", feature = "svg"))]
    pub(crate) image_pipeline: crate::image::Pipeline,
    pub(crate) primitive_storage: Arc<RwLock<primitive::Storage>>,
    _shell: Shell,
}

impl Engine {
    pub fn new(
        _adapter: &wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        antialiasing: Option<Antialiasing>, // TODO: Initialize AA pipelines lazily
        shell: Shell,
    ) -> Self {
        Self {
            format,
            loss: Loss::default(),
            card: Card::new(&_adapter.get_info()),

            quad_pipeline: quad::Pipeline::new(&device, format),
            text_pipeline: text::Pipeline::new(&device, &queue, format),
            triangle_pipeline: triangle::Pipeline::new(
                &device,
                format,
                antialiasing,
            ),
            group_pipeline: group::Pipeline::new(format),

            #[cfg(any(feature = "image", feature = "svg"))]
            image_pipeline: {
                let backend = _adapter.get_info().backend;

                crate::image::Pipeline::new(&device, format, backend)
            },

            primitive_storage: Arc::new(RwLock::new(
                primitive::Storage::default(),
            )),

            device,
            queue,
            _shell: shell,
        }
    }

    #[cfg(any(feature = "image", feature = "svg"))]
    pub fn create_image_cache(&self) -> crate::image::Cache {
        self.image_pipeline.create_cache(
            &self.device,
            &self.queue,
            &self._shell,
            &self.loss,
        )
    }

    pub fn trim(&mut self) {
        self.text_pipeline.trim();

        self.primitive_storage
            .write()
            .expect("primitive storage should be writable")
            .trim();
    }
}
