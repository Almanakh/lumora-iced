//! Go on when the graphics card goes away.
use crate::core::time::{Duration, Instant};
use crate::futures::Runtime;
use crate::graphics::{self, Compositor, Shell, compositor};
use crate::program::Program;
use crate::window::WindowManager;
use crate::{Action, Proxy, theme};

use std::thread;

/// How long the same card is waited for: a driver starts again in a second or
/// two, and until then a system may offer a slow substitute.
const PATIENCE: Duration = Duration::from_secs(3);

/// How long it is left alone between two tries.
const PAUSE: Duration = Duration::from_millis(200);

/// This many losses...
const OFTEN: usize = 3;

/// ...in this time, and the card is not to be trusted anymore.
const LATELY: Duration = Duration::from_secs(60);

/// What draws without a card.
///
/// Windows never again shows what is drawn by other means in a window that
/// `DirectX` 12 has drawn into, so there it is the software card of Windows.
const SOFTWARE: &str = if cfg!(windows) {
    "wgpu-software,tiny-skia"
} else {
    "tiny-skia"
};

/// Makes the graphics of all the windows anew when the card is lost.
#[derive(Debug, Default)]
pub struct Recovery {
    losses: Vec<Instant>,
}

impl Recovery {
    /// Checks that the card is there, and finds another one if it is not. The
    /// windows and all that is in them stay.
    ///
    /// Without a card the windows are drawn by the processor, if the program
    /// can do that. So they are until it starts again, even if the card comes
    /// back later.
    ///
    /// Returns whether the renderers are new, and have nothing drawn yet.
    pub fn check<P, C>(
        &mut self,
        compositor: &mut Option<C>,
        window_manager: &mut WindowManager<P, C>,
        runtime: &mut Runtime<
            P::Executor,
            Proxy<P::Message>,
            Action<P::Message>,
        >,
        settings: graphics::Settings,
        display: &winit::event_loop::OwnedDisplayHandle,
        proxy: &Proxy<P::Message>,
    ) -> Result<bool, graphics::Error>
    where
        P: Program + 'static,
        C: Compositor<Renderer = P::Renderer>,
        P::Theme: theme::Base,
    {
        let Some(lost) = compositor.take_if(|compositor| compositor.is_lost())
        else {
            return Ok(false);
        };

        // No window is open: the next one brings a compositor of its own
        let Some(window) =
            window_manager.first().map(|window| window.raw.clone())
        else {
            return Ok(false);
        };

        let was = lost.information();
        log::warn!(
            "Lost {} ({}), looking for a card",
            was.adapter,
            was.backend
        );

        let is_often = self.is_often(Instant::now());

        let next = window_manager.change_compositor(lost, || {
            let mut create = |backend| {
                runtime.block_on(C::with_backend(
                    settings,
                    display.clone(),
                    window.clone(),
                    Shell::new(proxy.clone()),
                    backend,
                ))
            };

            if is_often {
                log::warn!("It is lost again and again, going on without it");

                if let Ok(next) = create(Some(SOFTWARE)) {
                    return Ok(next);
                }
            }

            let started = Instant::now();

            loop {
                let next = create(None);
                let is_late = started.elapsed() >= PATIENCE;

                match next {
                    Ok(next)
                        if is_late || is_same(&next.information(), &was) =>
                    {
                        return Ok(next);
                    }
                    Err(error) if is_late => {
                        return create(Some(SOFTWARE)).map_err(|_| error);
                    }
                    // Another card, while this one may still come back
                    other => {
                        drop(other);
                        thread::sleep(PAUSE);
                    }
                }
            }
        })?;

        let is = next.information();
        log::warn!("Going on with {} ({})", is.adapter, is.backend);

        *compositor = Some(next);

        Ok(true)
    }

    /// Notes a loss that is seen `now`, and returns whether there were many of
    /// late.
    fn is_often(&mut self, now: Instant) -> bool {
        self.losses
            .retain(|at| now.saturating_duration_since(*at) < LATELY);
        self.losses.push(now);

        self.losses.len() >= OFTEN
    }
}

fn is_same(a: &compositor::Information, b: &compositor::Information) -> bool {
    a.adapter == b.adapter && a.backend == b.backend
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_lost_three_times_in_a_minute_is_not_trusted() {
        let start = Instant::now();
        let mut recovery = Recovery::default();

        let answers = [0, 50, 100, 120, 125]
            .map(|at| recovery.is_often(start + Duration::from_secs(at)));

        assert_eq!(answers, [false, false, false, false, true]);
    }
}
