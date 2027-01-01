//! A frame is built once the screen can take it.
//!
//! A screen takes frames at its own pace. A frame that is built first and then waits for its turn
//! shows where the mouse was before the wait: what is dragged trails behind the hand. So the wait
//! comes first, in a thread of its own, and the frame is built after it, from the newest events. The
//! thread of the window is free in the meantime.
//!
//! A frame that takes long to build would miss its turn that way. Such frames are built ahead and
//! wait, as they always did; [`Pace`] tells which way it is.
use crate::core::time::{Duration, Instant};

use std::collections::VecDeque;
use std::sync::mpsc;
use std::thread;

/// The longest wait for a frame, longer than a frame of a 24 Hz screen.
///
/// wgpu waits for a whole second. While a window travels over the screen Windows may take no frames
/// of the others, or of that very window, and the program stood for a second at every frame. Now such
/// a frame is left out and asked for again. It is not drawn all the same: frames nobody has taken
/// pile up, and the picture then lags behind once the window is let go.
const LIMIT: Duration = Duration::from_millis(50);

/// After so many frames left out, a second of them, one does go out: a signal lost for good must not
/// stop the picture for good.
const MOST_LEFT_OUT: u32 = 20;

/// What a screen lets frames through, one at a time.
pub trait Gate: Send {
    /// Waits for it to open and goes through. `false`: it has not opened in `limit`.
    fn pass(&self, limit: Duration) -> bool;
}

/// The screen a window is shown on.
#[derive(Default)]
pub struct Screen {
    turn: Turn,
    left_out: u32,
    watch: Option<Watch>,
    pace: Pace,
}

/// The turn of the next frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Turn {
    #[default]
    Unknown,
    /// The other thread waits for it.
    Awaited,
    /// It has come, and no frame has used it.
    Come,
}

impl Screen {
    /// Whether to build the next frame now. If not, `wake` is called from another thread when it is
    /// time to ask again. `refresh` tells how long the screen shows a frame, if it is known.
    pub fn is_ready(
        &mut self,
        gate: impl FnOnce() -> Option<Box<dyn Gate>>,
        refresh: impl FnOnce() -> Option<Duration>,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        if self.turn == Turn::Awaited {
            match self.watch.as_ref().map(|watch| watch.answers.try_recv()) {
                Some(Err(mpsc::TryRecvError::Empty)) => return false,
                Some(Ok(answer)) => self.take(answer),
                _ => self.forget(),
            }
        }

        if self.turn != Turn::Come
            && let Some(gate) = gate()
            && self.pace.is_calm(Instant::now(), refresh)
        {
            if gate.pass(Duration::ZERO) {
                self.come(Instant::now(), false);
            } else if self.watch(gate, wake) {
                self.turn = Turn::Awaited;
                return false;
            }
        }

        self.pace.begin(Instant::now());
        true
    }

    /// Waits for the turn of a frame that is built already. `false`: it has not come in time, and the
    /// frame is to be left out.
    pub fn wait(
        &mut self,
        gate: impl FnOnce() -> Option<Box<dyn Gate>>,
    ) -> bool {
        let start = Instant::now();

        match self.turn {
            Turn::Come => {}
            // Nobody asks for a frame then, but it can be made
            Turn::Awaited => {
                match self
                    .watch
                    .as_ref()
                    .map(|watch| watch.answers.recv_timeout(LIMIT * 2))
                {
                    Some(Ok(answer)) => self.take(answer),
                    _ => self.forget(),
                }
            }
            Turn::Unknown => {
                // Without a gate the graphics API waits by itself
                let Some(gate) = gate() else {
                    return true;
                };
                let is_open = gate.pass(Duration::ZERO);

                self.take(Answer {
                    has_opened: is_open || gate.pass(LIMIT),
                    is_awaited: !is_open,
                    at: Instant::now(),
                });
            }
        }

        self.pace.pause(start.elapsed());
        self.turn == Turn::Come
    }

    /// The frame has gone out.
    pub fn show(&mut self) {
        self.turn = Turn::Unknown;
        self.pace.end(Instant::now());
    }

    /// The surface is about to be made anew: the turn was that of the old one.
    pub fn forget(&mut self) {
        self.turn = Turn::Unknown;
        self.watch = None;
        self.pace.interrupt();
    }

    fn take(&mut self, answer: Answer) {
        if answer.has_opened {
            self.come(answer.at, answer.is_awaited);
            return;
        }

        self.pace.interrupt();
        self.turn = Turn::Unknown;
        self.left_out += 1;

        if self.left_out > MOST_LEFT_OUT {
            self.left_out = 0;
            self.turn = Turn::Come;
        }
    }

    fn come(&mut self, at: Instant, is_awaited: bool) {
        self.left_out = 0;
        self.turn = Turn::Come;
        self.pace.turn(at, is_awaited);
    }

    fn watch(
        &mut self,
        gate: Box<dyn Gate>,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        if self.watch.is_none() {
            self.watch = Watch::start();
        }

        self.watch.as_ref().is_some_and(|watch| {
            watch
                .asks
                .send(Ask {
                    gate,
                    wake: Box::new(wake),
                })
                .is_ok()
        })
    }
}

/// The thread that waits. It holds nothing of the graphics card, and ends with the [`Screen`].
struct Watch {
    asks: mpsc::Sender<Ask>,
    answers: mpsc::Receiver<Answer>,
}

struct Ask {
    gate: Box<dyn Gate>,
    wake: Box<dyn FnOnce() + Send>,
}

struct Answer {
    has_opened: bool,
    is_awaited: bool,
    at: Instant,
}

impl Watch {
    fn start() -> Option<Self> {
        let (asks, asked) = mpsc::channel::<Ask>();
        let (answer, answers) = mpsc::channel();

        let _ = thread::Builder::new()
            .name("iced-screen".to_owned())
            .spawn(move || {
                for Ask { gate, wake } in asked {
                    let has_opened = gate.pass(LIMIT);
                    drop(gate);

                    let is_heard = answer.send(Answer {
                        has_opened,
                        is_awaited: true,
                        at: Instant::now(),
                    });

                    if is_heard.is_ok() {
                        wake();
                    }
                }
            })
            .ok()?;

        Some(Self { asks, answers })
    }
}

/// How the frames keep up with the screen.
///
/// Frames that are light for it are built late, after their turn. They go back to being built ahead
/// for a while when one of them was heavy, or when the screen gave the next turn too late: it gives none
/// before it has taken the last frame, so the graphics card needed longer than there was.
#[derive(Debug, Default)]
struct Pace {
    /// How long the screen shows a frame, if that is known, and when it was looked up.
    refresh: Option<(Instant, Option<Duration>)>,
    last: Option<Last>,
    /// What the last frames took, without the waits.
    work: VecDeque<Duration>,
    begun: Option<Instant>,
    paused: Duration,
    /// Whether frames are built after their turn has come.
    is_late: bool,
    /// Frames are built ahead until then, and how long that is in all.
    ahead: Option<(Instant, Duration)>,
}

/// The last turn.
#[derive(Debug, Clone, Copy)]
struct Last {
    at: Instant,
    /// Whether it had to be waited for.
    is_awaited: bool,
    /// Whether its frame was built after it, and at once.
    is_late: bool,
}

impl Pace {
    /// So many frames are looked at.
    const FRAMES: usize = 8;

    /// How long frames are built ahead after one was too late. If the graphics card is the reason, it
    /// is twice as long every time that happens again soon.
    const SHORTEST: Duration = Duration::from_secs(2);
    const LONGEST: Duration = Duration::from_secs(60);
    const SOON: Duration = Duration::from_secs(10);

    /// Whether there is time to build a frame after its turn has come. `refresh` looks up how long the
    /// screen shows a frame: the window may be moved to another one.
    fn is_calm(
        &mut self,
        now: Instant,
        refresh: impl FnOnce() -> Option<Duration>,
    ) -> bool {
        const FRESH: Duration = Duration::from_secs(1);

        if self
            .refresh
            .is_none_or(|(at, _)| now.saturating_duration_since(at) > FRESH)
        {
            self.refresh = Some((now, refresh()));
        }

        // A frame may take half of the time to begin with, the rest is for the graphics card. Once it
        // goes well it may take more: to and fro all the time would be seen.
        let is_light = self.is_late
            || (self.work.len() == Self::FRAMES
                && self.period().is_some_and(|period| {
                    self.work.iter().all(|work| *work * 2 < period)
                }));

        self.is_late = is_light && self.period().is_some() && !self.rests(now);
        self.is_late
    }

    fn period(&self) -> Option<Duration> {
        self.refresh.and_then(|(_, period)| period)
    }

    fn rests(&self, now: Instant) -> bool {
        self.ahead.is_some_and(|(until, _)| now < until)
    }

    fn turn(&mut self, at: Instant, is_awaited: bool) {
        // A turn nobody waited for has come at some time before
        if let Some(last) = self.last
            && last.is_late
            && last.is_awaited
            && is_awaited
            && !self.rests(at)
            && self.period().is_some_and(|period| {
                at.saturating_duration_since(last.at) * 2 > period * 3
            })
        {
            let time = match self.ahead {
                Some((until, time)) if at < until + Self::SOON => {
                    (time * 2).min(Self::LONGEST)
                }
                _ => Self::SHORTEST,
            };

            self.ahead = Some((at + time, time));
        }

        self.last = Some(Last {
            at,
            is_awaited,
            is_late: self.is_late,
        });
    }

    /// The time to the next turn says nothing.
    fn interrupt(&mut self) {
        self.last = None;
    }

    fn begin(&mut self, now: Instant) {
        // The program was busy with something else when the turn came: if the next one is late, the
        // frame is not the reason
        let period = self.period();
        if let Some(last) = &mut self.last
            && period.is_none_or(|period| {
                now.saturating_duration_since(last.at) * 4 > period
            })
        {
            last.is_late = false;
        }

        self.begun = Some(now);
        self.paused = Duration::ZERO;
    }

    fn pause(&mut self, time: Duration) {
        self.paused += time;
    }

    fn end(&mut self, now: Instant) {
        let Some(begun) = self.begun.take() else {
            return;
        };
        let work = now
            .saturating_duration_since(begun)
            .saturating_sub(self.paused);

        if self.work.len() == Self::FRAMES {
            let _ = self.work.pop_front();
        }
        self.work.push_back(work);

        if self.is_late
            && self.period().is_some_and(|period| work * 4 > period * 3)
        {
            self.ahead = Some((now + Self::SHORTEST, Self::SHORTEST));
        }
    }
}

/// The [`Gate`] of a surface, if there is one: a swap chain of DirectX 12 signals that it can take the
/// next frame.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn gate(surface: &wgpu::Surface<'static>) -> Option<Box<dyn Gate>> {
    use std::ffi::c_void;
    use std::ptr;

    const DUPLICATE_SAME_ACCESS: u32 = 2;
    const WAIT_TIMEOUT: u32 = 258;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn DuplicateHandle(
            source_process: *mut c_void,
            source: *mut c_void,
            target_process: *mut c_void,
            target: *mut *mut c_void,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    /// A handle of our own: the one of the swap chain is closed whenever the window changes its size,
    /// and it must not be while a thread waits on it. The signal is the same, and it holds neither the
    /// swap chain nor the device.
    struct Signal(*mut c_void);

    // SAFETY: a handle of the kernel may be used and closed in any thread.
    unsafe impl Send for Signal {}

    impl Gate for Signal {
        fn pass(&self, limit: Duration) -> bool {
            // SAFETY: the handle is open until this is dropped.
            let waited = unsafe {
                WaitForSingleObject(self.0, limit.as_millis() as u32)
            };

            waited != WAIT_TIMEOUT
        }
    }

    impl Drop for Signal {
        fn drop(&mut self) {
            // SAFETY: the handle was made for this alone, and nobody waits on it anymore.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    // SAFETY: the swap chain is only asked for its handle, nothing of it is destroyed.
    let handle = unsafe {
        surface
            .as_hal::<wgpu::hal::api::Dx12>()
            .and_then(|surface| surface.waitable_handle())
    }?;

    let mut own = ptr::null_mut();
    // SAFETY: the handle of the swap chain lives as long as the swap chain is not configured anew, and
    // that happens only in this thread. `own` is a place for one handle.
    let is_made = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle.0,
            GetCurrentProcess(),
            &raw mut own,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;

    is_made.then(|| Box::new(Signal(own)) as Box<dyn Gate>)
}

/// The [`Gate`] of a surface: here the graphics API waits by itself.
#[cfg(not(windows))]
pub fn gate(_surface: &wgpu::Surface<'static>) -> Option<Box<dyn Gate>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex};

    /// A screen that takes a frame when the test says so.
    #[derive(Clone, Default)]
    struct Door(Arc<(Mutex<u32>, Condvar)>);

    impl Door {
        fn open(&self) {
            *self.0.0.lock().unwrap() += 1;
            self.0.1.notify_all();
        }

        fn gate(&self) -> impl FnOnce() -> Option<Box<dyn Gate>> {
            let door = self.clone();
            move || Some(Box::new(door) as Box<dyn Gate>)
        }
    }

    impl Gate for Door {
        fn pass(&self, limit: Duration) -> bool {
            let turns = self.0.0.lock().unwrap();
            let (mut turns, _) = self
                .0
                .1
                .wait_timeout_while(turns, limit, |turns| *turns == 0)
                .unwrap();
            let is_open = *turns > 0;
            *turns -= u32::from(is_open);
            is_open
        }
    }

    const FRAME: Duration = Duration::from_millis(16);

    /// A screen that has shown some frames, each of them made in no time.
    fn calm() -> Screen {
        let mut screen = Screen::default();
        let now = Instant::now();
        for _ in 0..Pace::FRAMES {
            screen.pace.begin(now);
            screen.pace.end(now);
        }
        screen
    }

    fn refresh() -> Option<Duration> {
        Some(FRAME)
    }

    #[test]
    fn a_frame_is_built_after_its_turn_has_come() {
        let (mut screen, door) = (calm(), Door::default());
        let (woken, wakes) = mpsc::channel();
        let wake = || {
            let woken = woken.clone();
            move || woken.send(()).unwrap()
        };

        door.open();
        assert!(
            screen.is_ready(door.gate(), refresh, wake()),
            "it takes the first"
        );
        assert!(screen.wait(|| panic!("the turn has come")));
        screen.show();

        assert!(!screen.is_ready(door.gate(), refresh, wake()), "it is busy");
        assert!(
            !screen.is_ready(door.gate(), refresh, wake()),
            "it is asked for once"
        );
        assert!(wakes.try_recv().is_err());

        door.open();
        wakes.recv_timeout(LIMIT * 2).expect("Woken");
        assert!(screen.is_ready(door.gate(), refresh, wake()));
        // A frame that could not be shown leaves its turn to the next one
        assert!(screen.is_ready(door.gate(), refresh, wake()));
        assert!(screen.wait(|| panic!("the turn has come")));
        assert_eq!(*door.0.0.lock().unwrap(), 0);
        assert!(wakes.try_recv().is_err());
    }

    #[test]
    fn a_screen_that_takes_nothing_stops_the_picture_for_a_second_only() {
        let (mut screen, door) = (calm(), Door::default());
        let (woken, wakes) = mpsc::channel();
        let mut asked = 0;

        loop {
            let woken = woken.clone();
            let wake = move || woken.send(()).unwrap();
            if screen.is_ready(door.gate(), refresh, wake) {
                break;
            }
            asked += 1;
            wakes.recv_timeout(LIMIT * 3).expect("Woken without a turn");
        }

        assert_eq!(asked, MOST_LEFT_OUT + 1);
        assert!(screen.wait(|| panic!("it goes out all the same")));
    }

    #[test]
    fn who_does_not_ask_waits_when_the_frame_is_shown() {
        let (mut screen, door) = (Screen::default(), Door::default());
        assert!(!screen.wait(door.gate()));
        door.open();
        assert!(screen.wait(door.gate()));
        screen.show();

        // And who asked, and shows a frame before the answer, waits for it
        let mut screen = calm();
        assert!(!screen.is_ready(door.gate(), refresh, || {}));
        door.open();
        assert!(screen.wait(|| panic!("another thread waits already")));
        assert_eq!(*door.0.0.lock().unwrap(), 0);

        // Where the graphics API waits, nothing is asked
        assert!(calm().is_ready(|| None, refresh, || panic!("nobody waits")));
        assert!(calm().wait(|| None));
    }

    #[test]
    fn a_new_surface_has_its_own_turns() {
        let (mut screen, old, new) = (calm(), Door::default(), Door::default());
        old.open();
        assert!(screen.is_ready(old.gate(), refresh, || {}));
        screen.forget();
        assert!(!screen.wait(new.gate()));

        assert!(!screen.is_ready(new.gate(), refresh, || {}));
        screen.forget();
        new.open();
        new.open();
        assert!(screen.is_ready(new.gate(), refresh, || {}));
    }

    /// A window and its screen, in a time of their own.
    struct Play {
        pace: Pace,
        now: Instant,
        /// How long the screen shows a frame.
        period: Duration,
        /// When it looks for a new one.
        tick: Instant,
        /// When the last frame is done.
        done: Instant,
    }

    /// What has become of some frames.
    #[derive(Debug, Default)]
    struct Shown {
        all: u32,
        /// Built after their turn.
        late: u32,
        /// How often it went from one way to the other.
        turns: u32,
        was_late: bool,
    }

    impl Play {
        fn new(period: Duration) -> Self {
            let now = Instant::now();
            Self {
                pace: Pace::default(),
                now,
                period,
                tick: now,
                done: now,
            }
        }

        /// The turn after the screen has taken the last frame.
        fn turn(&mut self) {
            while self.tick < self.done {
                self.tick += self.period;
            }
            let is_awaited = self.tick > self.now;
            self.now = self.now.max(self.tick);
            self.pace.turn(self.now, is_awaited);
        }

        /// The frames of `time`. `work` tells what the next one takes on the processor and on the
        /// graphics card, and how long the program is busy with something else before it, in tenths of
        /// a millisecond.
        fn frames(
            &mut self,
            time: Duration,
            mut work: impl FnMut() -> [u64; 3],
        ) -> Shown {
            let end = self.now + time;
            let mut shown = Shown::default();
            while self.now < end {
                let [work, card, busy] =
                    work().map(|tenths| Duration::from_micros(tenths * 100));
                let period = self.period;
                let is_late = self.pace.is_calm(self.now, || Some(period));
                if is_late {
                    self.turn();
                }
                self.now += busy;
                self.pace.begin(self.now);
                self.now += work;
                if !is_late {
                    let start = self.now;
                    self.turn();
                    self.pace.pause(self.now - start);
                }
                self.pace.end(self.now);
                self.done = self.now + card;
                shown.turns +=
                    u32::from(shown.all > 0 && shown.was_late != is_late);
                shown.all += 1;
                shown.late += u32::from(is_late);
                shown.was_late = is_late;
            }
            shown
        }
    }

    /// Frames of one kind.
    fn each(work: u64, card: u64) -> impl FnMut() -> [u64; 3] {
        move || [work, card, 0]
    }

    const SECOND: Duration = Duration::from_secs(1);
    const FAST: Duration = Duration::from_micros(8_333);

    #[test]
    fn light_frames_are_built_late_and_none_is_missed() {
        for (period, work, card) in
            [(FRAME, 50, 30), (FRAME, 79, 60), (FAST, 20, 30)]
        {
            let shown =
                Play::new(period).frames(period * 200, each(work, card));
            assert!(shown.all >= 199, "{shown:?}");
            assert!(shown.late >= shown.all - 9, "{shown:?}");
        }
    }

    #[test]
    fn heavy_frames_are_built_ahead() {
        // Half of the time of a frame and more: not tried at all
        let shown = Play::new(FRAME).frames(FRAME * 200, each(90, 10));
        assert!(shown.all >= 199, "{shown:?}");
        assert_eq!(shown.late, 0);

        // The graphics card is slow: tried now and then, and every time a turn or two are missed
        let mut play = Play::new(FRAME);
        let shown = play.frames(SECOND * 60, each(50, 130));
        assert!(shown.all >= 60 * 1000 / 16 - 12, "{shown:?}");
        assert!(shown.late <= 20, "{shown:?}");

        // And once it is quick again, late frames come back
        let shown = play.frames(Pace::LONGEST * 2, each(50, 30));
        assert!(shown.late * 3 > shown.all, "{shown:?}");
    }

    /// The window is moved to a faster screen, and what was light is too heavy for it.
    #[test]
    fn a_faster_screen_is_not_kept_at_half_its_pace() {
        let mut play = Play::new(FRAME);
        let _ = play.frames(SECOND, each(60, 30));
        play.period = FAST;
        let shown = play.frames(SECOND * 60, each(60, 30));
        assert!(shown.all >= 60 * 120 - 20, "{shown:?}");

        // And a heavy second on it leaves no trace
        let _ = play.frames(SECOND, each(50, 110));
        let shown = play.frames(SECOND * 10, each(60, 30));
        assert!(shown.all >= 10 * 120 - 5, "{shown:?}");
    }

    /// From one way to the other a movement is uneven for a moment. It must not be so all the time when
    /// the frames are about as long as what decides.
    #[test]
    fn frames_near_the_limit_do_not_go_to_and_fro() {
        for most in [90, 100, 130] {
            let mut number = 0_u64;
            let work = move || {
                number += 1;
                [60 + number * 7 % (most - 60), 20, 0]
            };
            let shown = Play::new(FRAME).frames(SECOND * 60, work);
            assert!(shown.all >= 60 * 1000 / 16 - 5, "{most}: {shown:?}");
            assert!(shown.turns <= 60, "{most}: {shown:?}");
        }
    }

    /// The program does something else for a while: that is not a frame that came too late.
    #[test]
    fn a_rest_is_not_a_missed_turn() {
        let mut play = Play::new(FRAME);
        let _ = play.frames(FRAME * 30, each(50, 30));
        for _ in 0..20 {
            // Before it asks for the frame
            play.now += Duration::from_millis(700);
            let shown = play.frames(FRAME * 10, each(50, 30));
            assert_eq!(shown.all, shown.late);

            // And between the turn and the frame
            let mut busy = 400;
            let work = move || [50, 30, std::mem::take(&mut busy)];
            let shown = play.frames(FRAME * 10, work);
            assert_eq!(shown.all, shown.late);
        }
    }

    #[test]
    fn a_screen_of_an_unknown_pace_gets_its_frames_ahead() {
        let mut screen = calm();
        assert!(screen.is_ready(Door::default().gate(), || None, || {}));
        assert_eq!(screen.turn, Turn::Unknown);
    }
}
