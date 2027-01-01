//! What to do when the graphics card goes away.
//!
//! Its driver is updated or has crashed, the card has hung and Windows has
//! restarted it, the laptop has switched to another one. Everything that was
//! made on the device is gone then, and nothing new can be made on it. `wgpu`
//! tells about it by a callback, and panics in the few calls that have nothing
//! to answer: a buffer to write into, a frame to show.
use crate::graphics::Shell;
use crate::graphics::text::font_system;

use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether a device is lost.
#[derive(Clone, Default)]
pub struct Loss {
    has_happened: Arc<AtomicBool>,
    shell: Option<Shell>,
}

impl Loss {
    /// Watches over the `device`, which must be our own: it has one place for
    /// each of the two callbacks.
    ///
    /// When it is lost the `shell` is asked for a frame, and the loss is found
    /// and mended on the way to it.
    pub fn watch(device: &wgpu::Device, shell: Shell) -> Self {
        let loss = Self {
            shell: Some(shell),
            ..Self::default()
        };

        device.set_device_lost_callback({
            let loss = loss.clone();

            // It is called with locks of `wgpu` held: nothing of it may be
            // asked here
            move |reason, message| {
                if reason != wgpu::DeviceLostReason::Destroyed {
                    loss.note(&message);
                }
            }
        });

        device.on_uncaptured_error({
            let loss = loss.clone();

            Arc::new(move |error| {
                // What was not made on a lost device is not valid later on
                if loss.is_noted() {
                    log::warn!("After the graphics card was lost: {error}");
                } else {
                    // This is what `wgpu` does when it is not told otherwise
                    panic!("wgpu error: {error}\n");
                }
            })
        });

        loss
    }

    /// Returns whether the `device` is lost.
    ///
    /// The callback comes with the first call that fails, which may be one of
    /// those that panic. DirectX 12 can be asked before that.
    pub fn has_happened(&self, device: &wgpu::Device) -> bool {
        if !self.is_noted() && is_removed(device) {
            self.note("it is removed");
        }

        self.is_noted()
    }

    /// Returns whether somebody has found the device lost already.
    pub fn is_noted(&self) -> bool {
        self.has_happened.load(Ordering::Acquire)
    }

    fn note(&self, message: &str) {
        // First of all: the other threads fail at once on a lost device, and
        // must know why
        if self.has_happened.swap(true, Ordering::AcqRel) {
            return;
        }

        log::warn!("The graphics card is lost: {message}");

        if let Some(shell) = &self.shell {
            shell.request_redraw();
        }
    }

    /// Does some `work` on the `device`. Returns `None` if the device was lost
    /// on the way.
    ///
    /// A panic that has another reason goes on. In a program that aborts on
    /// every panic a loss in the middle of a frame ends it, as it always did.
    pub fn guard<T>(
        &self,
        device: &wgpu::Device,
        work: impl FnOnce() -> T,
    ) -> Option<T> {
        // Whatever is left half done here is thrown away with the device
        match panic::catch_unwind(AssertUnwindSafe(work)) {
            Ok(result) => Some(result),
            Err(_panic) if self.has_happened(device) => {
                // Except for this: it is one for the whole program, and is held
                // while the letters are prepared. Only the buffer for them has
                // failed, the fonts are as they were.
                font_system().clear_poison();

                None
            }
            Err(panic) => panic::resume_unwind(panic),
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn is_removed(device: &wgpu::Device) -> bool {
    // SAFETY: the device is only asked how it is, nothing of it is destroyed.
    unsafe {
        device
            .as_hal::<wgpu::hal::api::Dx12>()
            .is_some_and(|device| {
                device.raw_device().GetDeviceRemovedReason().is_err()
            })
    }
}

#[cfg(not(windows))]
fn is_removed(_device: &wgpu::Device) -> bool {
    false
}
