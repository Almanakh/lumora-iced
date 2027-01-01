//! The place of the mouse in a window.
//!
//! Windows does not always say it. A window that comes back from the taskbar
//! hears of the mouse only when it moves: until then a press comes with no
//! place, and nobody takes it. Such a press is given the place Windows keeps
//! for it, and the widgets are told of it as of any other move.
//!
//! `winit` 0.31 will give every press a place of its own. This can go then.
use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, Touch, WindowEvent};
use winit::window::Window;

/// Where the mouse is in a window, as far as the window has been told.
#[derive(Debug, Clone, Copy, Default)]
pub struct Place(Option<PhysicalPosition<f64>>);

impl Place {
    /// Returns the place, or nothing while the mouse is out of the window.
    pub fn get(self) -> Option<PhysicalPosition<f64>> {
        self.0
    }

    /// Takes the place from an event that has one.
    pub fn update(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::CursorMoved { position, .. }
            | WindowEvent::Touch(Touch {
                location: position, ..
            }) => self.0 = Some(*position),
            WindowEvent::CursorLeft { .. } => self.0 = None,
            _ => {}
        }
    }

    /// Returns the event, and a move of the mouse beside it when the event
    /// needs a place and there is none yet: `ask` is asked for it.
    ///
    /// The last known place is of no use here. While the window was away the
    /// mouse could go anywhere, and the press would be given to another
    /// widget.
    pub fn complete(
        self,
        event: WindowEvent,
        ask: impl FnOnce() -> Option<PhysicalPosition<f64>>,
    ) -> [Option<WindowEvent>; 2] {
        let is_entering = matches!(event, WindowEvent::CursorEntered { .. });

        if self.0.is_some()
            || !(is_entering
                || matches!(
                    event,
                    WindowEvent::MouseInput { .. }
                        | WindowEvent::MouseWheel { .. }
                ))
        {
            return [Some(event), None];
        }

        let moved = ask().map(|position| WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position,
        });

        if is_entering {
            [Some(event), moved]
        } else {
            [moved, Some(event)]
        }
    }
}

/// Asks the system where the mouse was at the event that is being handled.
///
/// Returns nothing when it was out of the window or over another one that
/// stands in front: Windows can give the wheel to a window that is not under
/// the mouse.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn ask(window: &Window) -> Option<PhysicalPosition<f64>> {
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetMessagePos, WindowFromPoint,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw()
    else {
        return None;
    };

    let handle = handle.hwnd.get() as HWND;

    // The place of the message and not of the mouse now: a busy window hears
    // of a press late, and the mouse may be elsewhere by then.
    //
    // SAFETY: it takes nothing and returns a number.
    let packed = unsafe { GetMessagePos() };

    // Both halves have a sign: a screen can stand to the left of the first.
    let mut place = POINT {
        x: i32::from(packed as i16),
        y: i32::from((packed >> 16) as i16),
    };

    let mut area = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };

    // SAFETY: the window is borrowed, so its handle is alive; both pointers
    // are to our own locals and are not kept.
    let is_answered = unsafe {
        WindowFromPoint(place) == handle
            && ScreenToClient(handle, &mut place) != 0
            && GetClientRect(handle, &mut area) != 0
    };

    let is_inside = (area.left..area.right).contains(&place.x)
        && (area.top..area.bottom).contains(&place.y);

    (is_answered && is_inside)
        .then(|| PhysicalPosition::new(place.x.into(), place.y.into()))
}

/// The other systems tell it by themselves.
#[cfg(not(target_os = "windows"))]
pub fn ask(_window: &Window) -> Option<PhysicalPosition<f64>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    use winit::event::{
        ElementState, MouseButton, MouseScrollDelta, TouchPhase,
    };

    fn moved(x: f64, y: f64) -> WindowEvent {
        WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        }
    }

    fn entered() -> WindowEvent {
        WindowEvent::CursorEntered {
            device_id: DeviceId::dummy(),
        }
    }

    fn left() -> WindowEvent {
        WindowEvent::CursorLeft {
            device_id: DeviceId::dummy(),
        }
    }

    fn press() -> WindowEvent {
        WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        }
    }

    /// What the widgets hear, each event with the place they are given, as
    /// the window does it. The mouse really is at `real`.
    fn heard(
        events: impl IntoIterator<Item = WindowEvent>,
        real: Option<(f64, f64)>,
    ) -> Vec<(WindowEvent, Option<(f64, f64)>)> {
        let mut place = Place::default();
        let mut heard = vec![];

        for event in events {
            let ask = || real.map(|(x, y)| PhysicalPosition::new(x, y));

            for event in place.complete(event, ask).into_iter().flatten() {
                place.update(&event);
                heard.push((event, place.get().map(|at| (at.x, at.y))));
            }
        }

        heard
    }

    /// What Windows sends when a window comes back from the taskbar and is
    /// pressed with the mouse where it was: no move, and the mouse enters
    /// after the press as often as before it.
    #[test]
    fn a_press_after_the_window_is_back_has_a_place() {
        for events in [
            [moved(12.0, 7.0), left(), entered(), press()],
            [moved(12.0, 7.0), left(), press(), entered()],
        ] {
            let heard = heard(events, Some((12.0, 7.0)));

            assert!(heard.contains(&(press(), Some((12.0, 7.0)))), "{heard:?}");
        }
    }

    /// While the window was away the mouse went elsewhere: the old place
    /// would press another button.
    #[test]
    fn a_press_is_where_the_mouse_is_and_not_where_it_was() {
        let heard =
            heard([moved(12.0, 7.0), left(), press()], Some((30.0, 9.0)));

        assert_eq!(
            heard[2..],
            [
                (moved(30.0, 9.0), Some((30.0, 9.0))),
                (press(), Some((30.0, 9.0)))
            ]
        );
    }

    /// What is under the mouse lights up at once, not with the first move.
    #[test]
    fn a_mouse_that_enters_has_a_place() {
        assert_eq!(
            heard([left(), entered()], Some((12.0, 7.0)))[1..],
            [(entered(), None), (moved(12.0, 7.0), Some((12.0, 7.0)))]
        );
    }

    #[test]
    fn a_wheel_after_the_window_is_back_has_a_place() {
        let wheel = WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(0.0, 1.0),
            phase: TouchPhase::Moved,
        };
        let heard = heard([left(), wheel.clone()], Some((12.0, 7.0)));

        assert_eq!(heard.last(), Some(&(wheel, Some((12.0, 7.0)))));
    }

    #[test]
    fn a_place_that_is_known_is_not_asked_for() {
        let events = [moved(12.0, 7.0), press(), entered(), press()];
        let heard = heard(events.clone(), Some((30.0, 9.0)));

        assert_eq!(heard, events.map(|event| (event, Some((12.0, 7.0)))));
    }

    #[test]
    fn without_an_answer_nothing_is_made_up() {
        let events = [entered(), press(), left()];
        let heard = heard(events.clone(), None);

        assert_eq!(heard, events.map(|event| (event, None)));
    }
}
