//! Core automation engine shared by the `am` CLI and the desktop app.
//!
//! The engine is split in two so that front-ends can control *where* input is
//! injected (macOS requires some of it to happen on the main thread):
//!
//! * [`Actor`] performs a single mouse/keyboard action.
//! * [`run_job`] handles the timing loop, cancellation and progress events, and
//!   calls back into the front-end to perform each action. For
//!   [`Action::KeepAwake`] it holds an OS power assertion instead and never
//!   calls back.

mod awake;
mod keys;
pub mod safeguards;

pub use awake::AwakeGuard;
pub use keys::KeyCombo;
pub use safeguards::Battery;
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use std::fmt;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Default for [`JobConfig::move_range`]: the largest nudge, in pixels per axis.
pub const MOVE_RANGE: u32 = 250;
/// Largest allowed [`JobConfig::move_range`].
pub const MAX_MOVE_RANGE: u32 = 2000;
/// Largest allowed [`JobConfig::jitter_pct`].
pub const MAX_JITTER_PCT: u8 = 90;
/// Safeguards read the system state at most this often.
const PROBE_EVERY: Duration = Duration::from_secs(1);
/// While paused, how often an input job checks whether the screen unlocked.
const PAUSED_POLL: Duration = Duration::from_secs(2);

/// Default for [`JobConfig::hold_ms`]: long enough for games that poll input
/// once per frame to notice the press.
pub const DEFAULT_HOLD_MS: u64 = 100;
/// Shortest allowed interval. Faster than this, Move/Click can make the
/// computer hard to take back control of.
pub const MIN_INTERVAL_MS: u64 = 50;
const MAX_HOLD_MS: u64 = 10 * 60 * 1000;

/// The kind of input to generate on every iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum Action {
    /// Nudge the cursor by a random offset.
    Move,
    /// Click the left mouse button where the cursor currently is.
    Click,
    /// Press a random lowercase letter, or one of [`JobConfig::keys`].
    Type,
    /// Stop the system going to sleep (and optionally the display) using the
    /// OS power-management API. Generates no input and needs no permissions.
    KeepAwake,
}

impl Action {
    /// Whether this action injects mouse/keyboard input (and so needs an
    /// [`Actor`] and, on macOS, Accessibility permission).
    pub fn needs_input_access(self) -> bool {
        self != Action::KeepAwake
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Action::Move => "move",
            Action::Click => "click",
            Action::Type => "type",
            Action::KeepAwake => "keep-awake",
        })
    }
}

/// What to do, how often, and how many times.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct JobConfig {
    pub action: Action,
    /// Milliseconds to wait before each action (at least [`MIN_INTERVAL_MS`]).
    /// For `KeepAwake` this is just how often progress is reported.
    pub interval_ms: u64,
    /// Number of actions to perform, or `None` to run until stopped.
    pub count: Option<u32>,
    /// `KeepAwake` only: also keep the display from turning off.
    #[cfg_attr(feature = "serde", serde(default))]
    pub keep_display_on: bool,
    /// `Type` only: key combos to press instead of a random letter. With more
    /// than one, each iteration presses the next, starting over after the last.
    #[cfg_attr(feature = "serde", serde(default))]
    pub keys: Vec<KeyCombo>,
    /// `Type` with `keys` only: how long to hold the combo down.
    #[cfg_attr(feature = "serde", serde(default = "default_hold_ms"))]
    pub hold_ms: u64,
    /// Vary each wait by up to this many percent either way, so actions don't
    /// land on an exact beat. 0 keeps the interval exact. Ignored by `KeepAwake`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub jitter_pct: u8,
    /// `Move` only: the largest nudge, in pixels per axis.
    #[cfg_attr(feature = "serde", serde(default = "default_move_range"))]
    pub move_range: u32,
    /// Safeguard: do nothing while the screen is locked. `KeepAwake` lets the
    /// computer sleep while locked.
    #[cfg_attr(feature = "serde", serde(default))]
    pub pause_when_locked: bool,
    /// Safeguard: stop once running on battery below this percentage (1-99).
    #[cfg_attr(feature = "serde", serde(default))]
    pub min_battery_pct: Option<u8>,
}

#[cfg(feature = "serde")]
fn default_hold_ms() -> u64 {
    DEFAULT_HOLD_MS
}

#[cfg(feature = "serde")]
fn default_move_range() -> u32 {
    MOVE_RANGE
}

impl JobConfig {
    pub fn validate(&self) -> Result<(), Error> {
        if self.interval_ms < MIN_INTERVAL_MS {
            return Err(Error::new(format!("interval must be at least {MIN_INTERVAL_MS} ms")));
        }
        if self.count == Some(0) {
            return Err(Error::new("count must be at least 1"));
        }
        if !self.keys.is_empty() && self.action != Action::Type {
            return Err(Error::new("keys can only be used with the type action"));
        }
        if self.hold_ms > MAX_HOLD_MS {
            return Err(Error::new("hold must be at most 10 minutes"));
        }
        if self.jitter_pct > MAX_JITTER_PCT {
            return Err(Error::new(format!("timing variation must be at most {MAX_JITTER_PCT}%")));
        }
        if !(1..=MAX_MOVE_RANGE).contains(&self.move_range) {
            return Err(Error::new(format!("move distance must be 1 to {MAX_MOVE_RANGE} pixels")));
        }
        if self.min_battery_pct.is_some_and(|pct| !(1..=99).contains(&pct)) {
            return Err(Error::new("battery level must be 1 to 99%"));
        }
        Ok(())
    }

    /// Whether any safeguard is on.
    pub fn has_safeguards(&self) -> bool {
        self.pause_when_locked || self.min_battery_pct.is_some()
    }

    /// The wait before the next action: the interval, varied by up to
    /// `jitter_pct` either way, but never below [`MIN_INTERVAL_MS`] (unless the
    /// interval itself is lower, which validation rejects).
    fn next_wait(&self, rng: &mut fastrand::Rng) -> Duration {
        let pct = if self.action == Action::KeepAwake { 0 } else { self.jitter_pct };
        if pct == 0 {
            return Duration::from_millis(self.interval_ms);
        }
        let spread = self.interval_ms as f64 * f64::from(pct) / 100.0;
        let ms = self.interval_ms as f64 + spread * (rng.f64() * 2.0 - 1.0);
        Duration::from_millis((ms.round() as u64).max(MIN_INTERVAL_MS.min(self.interval_ms)))
    }

    /// How long the job runs, or `None` if it runs until stopped. With
    /// [`JobConfig::jitter_pct`] this is the average.
    pub fn total_duration(&self) -> Option<Duration> {
        self.count
            .map(|count| Duration::from_millis(self.interval_ms.saturating_mul(u64::from(count))))
    }
}

/// Progress notifications emitted by [`run_job`].
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(
    feature = "serde",
    serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")
)]
pub enum Event {
    /// `next_ms` is the wait before the first action. It differs from
    /// `interval_ms` when [`JobConfig::jitter_pct`] varies the timing.
    Started {
        action: Action,
        interval_ms: u64,
        count: Option<u32>,
        next_ms: Option<u64>,
    },
    /// `next_ms` is the wait before the next action, or `None` after the last.
    Performed {
        iteration: u32,
        count: Option<u32>,
        detail: String,
        next_ms: Option<u64>,
    },
    Failed {
        iteration: u32,
        count: Option<u32>,
        error: String,
        next_ms: Option<u64>,
    },
    /// A safeguard paused the job (see [`JobConfig::pause_when_locked`]).
    Paused { reason: String },
    /// The job carries on. `next_ms` is the wait before the next action, if
    /// a fresh interval starts now.
    Resumed { next_ms: Option<u64> },
    /// All iterations ran.
    Finished { completed: u32 },
    /// The job was cancelled before all iterations ran.
    Stopped { completed: u32 },
    /// The battery fell below [`JobConfig::min_battery_pct`].
    LowBattery { completed: u32, percent: u8 },
}

impl Event {
    /// Whether this is the last event a job will emit.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Event::Finished { .. } | Event::Stopped { .. } | Event::LowBattery { .. })
    }
}

/// The system state the safeguards act on, read once per check.
#[derive(Debug, Clone, Copy, Default)]
pub struct Probe {
    pub locked: bool,
    pub battery: Option<Battery>,
}

impl Probe {
    /// Reads the real system state: only what `config`'s safeguards need.
    pub fn read(config: &JobConfig) -> Self {
        Self {
            locked: config.pause_when_locked && safeguards::screen_locked().unwrap_or(false),
            battery: config.min_battery_pct.and_then(|_| safeguards::battery()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Error(String);

impl Error {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<enigo::NewConError> for Error {
    fn from(e: enigo::NewConError) -> Self {
        Self(format!("could not access input devices: {e}"))
    }
}

impl From<enigo::InputError> for Error {
    fn from(e: enigo::InputError) -> Self {
        Self(format!("input failed: {e}"))
    }
}

/// One step of input for a front-end to carry out via [`Actor::apply`].
///
/// Holding a combo is split into `Press` and `Release` so the wait in between
/// happens in [`run_job`], not on whichever thread performs the input.
#[derive(Debug, Clone)]
pub enum Input {
    Action(Action),
    /// Nudge the cursor by a random offset of up to this many pixels per axis.
    Move(u32),
    Press(KeyCombo),
    Release(KeyCombo),
}

/// Performs individual input actions.
///
/// Not `Send`: create and use it on a single thread. On macOS that should be
/// the main thread.
pub struct Actor {
    enigo: Enigo,
    rng: fastrand::Rng,
}

impl Actor {
    /// Connects to the OS input system. On macOS this fails (and shows the
    /// system prompt) until the app is granted Accessibility permission.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            enigo: Enigo::new(&Settings::default())?,
            rng: fastrand::Rng::new(),
        })
    }

    /// Carries out one input step and returns a short description.
    pub fn apply(&mut self, input: &Input) -> Result<String, Error> {
        match input {
            Input::Action(action) => self.perform(*action),
            Input::Move(range) => self.nudge(*range),
            Input::Press(combo) => {
                for &key in combo.keys() {
                    self.enigo.key(key, Direction::Press)?;
                }
                Ok(format!("Pressed {combo}"))
            }
            Input::Release(combo) => {
                // Release everything even if one key fails, so nothing sticks.
                let mut result = Ok(());
                for &key in combo.keys().iter().rev() {
                    if let Err(e) = self.enigo.key(key, Direction::Release) {
                        result = result.and(Err(e));
                    }
                }
                result?;
                Ok(format!("Released {combo}"))
            }
        }
    }

    /// Performs one action and returns a short human-readable description.
    pub fn perform(&mut self, action: Action) -> Result<String, Error> {
        match action {
            Action::Move => self.nudge(MOVE_RANGE),
            Action::Click => {
                self.enigo.button(Button::Left, Direction::Click)?;
                Ok("Clicked left button".to_string())
            }
            Action::Type => {
                let c = self.rng.lowercase();
                self.enigo.key(Key::Unicode(c), Direction::Click)?;
                Ok(format!("Typed '{c}'"))
            }
            Action::KeepAwake => Ok(AWAKE_DETAIL.to_string()),
        }
    }
}

impl Actor {
    /// Moves the cursor by a random offset of up to `range` pixels per axis.
    fn nudge(&mut self, range: u32) -> Result<String, Error> {
        let range = i32::try_from(range).unwrap_or(i32::MAX);
        let x = self.rng.i32(-range..=range);
        let y = self.rng.i32(-range..=range);
        self.enigo.move_mouse(x, y, Coordinate::Rel)?;
        Ok(format!("Moved cursor by ({x}, {y})"))
    }
}

/// The `detail` reported on each progress tick of a `KeepAwake` job.
pub const AWAKE_DETAIL: &str = "Keeping awake";

/// Runs a job to completion or until `stop` receives a message (or its sender
/// is dropped). Blocks the calling thread for the whole job.
///
/// Waits one interval *before* each action, so the first action does not land
/// on whatever was just used to start the job. A failed action is reported via
/// [`Event::Failed`] and the job carries on.
///
/// `KeepAwake` jobs hold an [`AwakeGuard`] for their whole duration and never
/// call `perform`. `Type` jobs with [`JobConfig::keys`] call it twice per
/// iteration, to press and then release a combo; if stopped while holding,
/// the combo is released before the job ends.
///
/// Returns `Err` without emitting any events if the job can't start;
/// otherwise returns the terminal event, which is also passed to `on_event`.
pub fn run_job(
    config: &JobConfig,
    stop: &Receiver<()>,
    perform: impl FnMut(Input) -> Result<String, Error>,
    on_event: impl FnMut(Event),
) -> Result<Event, Error> {
    let mut cache: Option<(Instant, Probe)> = None;
    let probe = move |config: &JobConfig| match cache {
        Some((at, probe)) if at.elapsed() < PROBE_EVERY => probe,
        _ => {
            let probe = Probe::read(config);
            cache = Some((Instant::now(), probe));
            probe
        }
    };
    run_job_with(config, stop, perform, on_event, probe)
}

/// [`run_job`] with the safeguards' view of the system passed in.
fn run_job_with(
    config: &JobConfig,
    stop: &Receiver<()>,
    mut perform: impl FnMut(Input) -> Result<String, Error>,
    mut on_event: impl FnMut(Event),
    mut probe: impl FnMut(&JobConfig) -> Probe,
) -> Result<Event, Error> {
    config.validate()?;
    let keep_awake = config.action == Action::KeepAwake;
    let mut awake = match keep_awake {
        true => Some(AwakeGuard::new(config.keep_display_on)?),
        false => None,
    };

    let hold = Duration::from_millis(config.hold_ms);
    let mut rng = fastrand::Rng::new();
    let mut wait = config.next_wait(&mut rng);
    let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);

    on_event(Event::Started {
        action: config.action,
        interval_ms: config.interval_ms,
        count: config.count,
        next_ms: Some(ms(wait)),
    });

    let mut completed: u32 = 0;
    let mut paused = false;
    while config.count.is_none_or(|count| completed < count) {
        match stop.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                let event = Event::Stopped { completed };
                on_event(event.clone());
                return Ok(event);
            }
        }

        if config.has_safeguards() {
            let state = probe(config);
            if let (Some(min), Some(battery)) = (config.min_battery_pct, state.battery) {
                if battery.discharging && battery.percent < min {
                    let event = Event::LowBattery {
                        completed,
                        percent: battery.percent,
                    };
                    on_event(event.clone());
                    return Ok(event);
                }
            }
            if state.locked {
                if !paused {
                    paused = true;
                    // Let the computer sleep while nobody is at it.
                    awake = None;
                    on_event(Event::Paused {
                        reason: "Screen locked".into(),
                    });
                }
                if !keep_awake {
                    // Actions wait for the unlock and aren't counted.
                    wait = config.next_wait(&mut rng).min(PAUSED_POLL);
                    continue;
                }
                // Keep awake's duration is wall-clock time, so it counts on.
            } else if paused {
                paused = false;
                if !keep_awake {
                    // Start a fresh interval: nothing fires the moment the
                    // screen unlocks.
                    wait = config.next_wait(&mut rng);
                    on_event(Event::Resumed { next_ms: Some(ms(wait)) });
                    continue;
                }
                on_event(Event::Resumed { next_ms: None });
            }
        }

        completed = completed.saturating_add(1);
        let mut stopped = false;
        let result = match config.action {
            Action::KeepAwake if paused => Ok("Paused while the screen is locked".to_string()),
            Action::KeepAwake => match awake {
                Some(_) => Ok(AWAKE_DETAIL.to_string()),
                // Released while locked: take it again.
                None => AwakeGuard::new(config.keep_display_on).map(|guard| {
                    awake = Some(guard);
                    AWAKE_DETAIL.to_string()
                }),
            },
            Action::Type if !config.keys.is_empty() => {
                // In order, starting over after the last. `completed` already
                // counts this press, and locked pauses don't advance it.
                let combo = &config.keys[(completed - 1) as usize % config.keys.len()];
                let pressed = perform(Input::Press(combo.clone()));
                if pressed.is_ok() && !hold.is_zero() {
                    stopped = !matches!(stop.recv_timeout(hold), Err(RecvTimeoutError::Timeout));
                }
                // Release even after a failed press: some keys may be down.
                let released = perform(Input::Release(combo.clone()));
                pressed.and(released).map(|_| match config.hold_ms {
                    0 => format!("Pressed {combo}"),
                    ms => format!("Pressed {combo} for {ms} ms"),
                })
            }
            Action::Move => perform(Input::Move(config.move_range)),
            action => perform(Input::Action(action)),
        };
        let more = !stopped && config.count.is_none_or(|count| completed < count);
        wait = config.next_wait(&mut rng);
        let next_ms = more.then(|| ms(wait));
        on_event(match result {
            Ok(detail) => Event::Performed {
                iteration: completed,
                count: config.count,
                detail,
                next_ms,
            },
            Err(e) => Event::Failed {
                iteration: completed,
                count: config.count,
                error: e.to_string(),
                next_ms,
            },
        });
        if stopped {
            let event = Event::Stopped { completed };
            on_event(event.clone());
            return Ok(event);
        }
    }

    let event = Event::Finished { completed };
    on_event(event.clone());
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn config(count: u32) -> JobConfig {
        JobConfig {
            action: Action::Click,
            interval_ms: 1000,
            count: Some(count),
            keep_display_on: false,
            keys: Vec::new(),
            hold_ms: DEFAULT_HOLD_MS,
            jitter_pct: 0,
            move_range: MOVE_RANGE,
            pause_when_locked: false,
            min_battery_pct: None,
        }
    }

    fn keys_config(keys: &[&str], hold_ms: u64, count: u32) -> JobConfig {
        JobConfig {
            action: Action::Type,
            keys: keys.iter().map(|k| k.parse().unwrap()).collect(),
            hold_ms,
            ..config(count)
        }
    }

    /// Records the inputs a job asks for, as strings like "press w".
    fn recorder(log: &mut Vec<String>) -> impl FnMut(Input) -> Result<String, Error> + '_ {
        move |input| {
            log.push(match &input {
                Input::Action(a) => format!("action {a}"),
                Input::Move(range) => format!("move {range}"),
                Input::Press(c) => format!("press {c}"),
                Input::Release(c) => format!("release {c}"),
            });
            Ok(String::new())
        }
    }

    #[test]
    fn keys_are_pressed_then_released() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let mut details = Vec::new();
        let cfg = keys_config(&["ctrl+shift+a"], 0, 2);
        run_job(&cfg, &rx, recorder(&mut log), |e| {
            if let Event::Performed { detail, .. } = e {
                details.push(detail);
            }
        })
        .unwrap();
        assert_eq!(log, ["press ctrl+shift+a", "release ctrl+shift+a"].repeat(2));
        assert_eq!(details, ["Pressed ctrl+shift+a", "Pressed ctrl+shift+a"]);
    }

    #[test]
    fn multiple_combos_are_pressed_in_order_and_repeat() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        // A combo may appear more than once in the sequence.
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, ..keys_config(&["tab", "tab", "a"], 0, 5) };
        run_job(&cfg, &rx, recorder(&mut log), |_| {}).unwrap();
        let pressed: Vec<&str> = log.iter().filter_map(|l| l.strip_prefix("press ")).collect();
        assert_eq!(pressed, ["tab", "tab", "a", "tab", "tab"]);
    }

    #[test]
    fn locked_screen_keeps_the_place_in_the_sequence() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let cfg = JobConfig {
            interval_ms: MIN_INTERVAL_MS,
            pause_when_locked: true,
            ..keys_config(&["a", "b", "c"], 0, 3)
        };
        let probe = scripted(&[(false, None), (true, None), (true, None), (false, None)]);
        run_job_with(&cfg, &rx, recorder(&mut log), |_| {}, probe).unwrap();
        let pressed: Vec<&str> = log.iter().filter_map(|l| l.strip_prefix("press ")).collect();
        assert_eq!(pressed, ["a", "b", "c"]);
    }

    #[test]
    fn stop_while_holding_releases_and_stops() {
        let (tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        // Hold far longer than the test waits; the stop arrives mid-hold.
        let cfg = keys_config(&["space"], 60_000, 5);
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1300));
            tx.send(()).unwrap();
        });
        let started = std::time::Instant::now();
        let end = run_job(&cfg, &rx, recorder(&mut log), |_| {}).unwrap();
        stopper.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(log, ["press space", "release space"]);
        assert!(matches!(end, Event::Stopped { completed: 1 }));
    }

    #[test]
    fn keys_require_type_action() {
        let cfg = JobConfig { action: Action::Click, ..keys_config(&["w"], 0, 1) };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn stop_before_first_action() {
        let (tx, rx) = mpsc::channel();
        tx.send(()).unwrap();
        let mut performed = 0;
        let end = run_job(&config(5), &rx, |_| { performed += 1; Ok(String::new()) }, |_| {}).unwrap();
        assert!(matches!(end, Event::Stopped { completed: 0 }));
        assert_eq!(performed, 0);
    }

    #[test]
    fn dropped_sender_stops() {
        let (tx, rx) = mpsc::channel::<()>();
        drop(tx);
        let end = run_job(&config(5), &rx, |_| Ok(String::new()), |_| {}).unwrap();
        assert!(matches!(end, Event::Stopped { completed: 0 }));
    }

    #[test]
    fn failures_are_reported_and_job_continues() {
        let (_tx, rx) = mpsc::channel();
        let mut events = Vec::new();
        let end = run_job(&config(2), &rx, |_| Err(Error::new("nope")), |e| events.push(e)).unwrap();
        assert!(matches!(end, Event::Finished { completed: 2 }));
        let failures = events.iter().filter(|e| matches!(e, Event::Failed { .. })).count();
        assert_eq!(failures, 2);
    }

    #[test]
    fn invalid_config_errors_without_events() {
        let (_tx, rx) = mpsc::channel();
        let mut events = 0;
        assert!(run_job(&config(0), &rx, |_| Ok(String::new()), |_| events += 1).is_err());
        assert_eq!(events, 0);
    }

    #[test]
    fn until_stopped_runs_past_any_count() {
        // Stop it from another thread after a few iterations.
        let (tx, rx) = mpsc::channel();
        let cfg = JobConfig { count: None, ..config(1) };
        let mut performed = 0;
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2500));
            tx.send(()).unwrap();
        });
        let end = run_job(&cfg, &rx, |_| { performed += 1; Ok(String::new()) }, |_| {}).unwrap();
        handle.join().unwrap();
        assert!(matches!(end, Event::Stopped { completed: 2 }));
        assert_eq!(performed, 2);
    }

    #[test]
    fn keep_awake_never_calls_perform() {
        let (tx, rx) = mpsc::channel();
        tx.send(()).unwrap(); // stop at the first wait
        let cfg = JobConfig { action: Action::KeepAwake, ..config(3) };
        // Taking the power assertion can legitimately fail in a headless test
        // environment (e.g. no D-Bus session on Linux); only check the flow.
        if let Ok(end) = run_job(&cfg, &rx, |_| panic!("perform called"), |_| {}) {
            assert!(matches!(end, Event::Stopped { completed: 0 }));
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn config_json_shape() {
        let cfg: JobConfig =
            serde_json::from_str(r#"{"action":"keepAwake","intervalMs":60000,"count":null}"#).unwrap();
        assert_eq!(cfg.action, Action::KeepAwake);
        assert_eq!(cfg.count, None);
        assert!(!cfg.keep_display_on);
    }

    #[test]
    fn validation() {
        assert!(config(0).validate().is_err());
        assert!(JobConfig { interval_ms: 0, ..config(1) }.validate().is_err());
        assert!(JobConfig { interval_ms: MIN_INTERVAL_MS - 1, ..config(1) }.validate().is_err());
        assert!(JobConfig { interval_ms: MIN_INTERVAL_MS, ..config(1) }.validate().is_ok());
        assert!(config(1).validate().is_ok());
        assert!(JobConfig { jitter_pct: MAX_JITTER_PCT, ..config(1) }.validate().is_ok());
        assert!(JobConfig { jitter_pct: MAX_JITTER_PCT + 1, ..config(1) }.validate().is_err());
        assert!(JobConfig { move_range: 0, ..config(1) }.validate().is_err());
        assert!(JobConfig { move_range: MAX_MOVE_RANGE + 1, ..config(1) }.validate().is_err());
        assert!(JobConfig { min_battery_pct: Some(0), ..config(1) }.validate().is_err());
        assert!(JobConfig { min_battery_pct: Some(100), ..config(1) }.validate().is_err());
        assert!(JobConfig { min_battery_pct: Some(20), ..config(1) }.validate().is_ok());
    }

    /// A probe that plays back `states` (locked?, battery%) and then repeats
    /// the last one.
    fn scripted(states: &[(bool, Option<(u8, bool)>)]) -> impl FnMut(&JobConfig) -> Probe + '_ {
        let mut i = 0;
        move |_| {
            let (locked, battery) = states[i.min(states.len() - 1)];
            i += 1;
            Probe {
                locked,
                battery: battery.map(|(percent, discharging)| Battery { percent, discharging }),
            }
        }
    }

    fn kinds(events: &[Event]) -> Vec<&'static str> {
        events
            .iter()
            .map(|e| match e {
                Event::Started { .. } => "started",
                Event::Performed { .. } => "performed",
                Event::Failed { .. } => "failed",
                Event::Paused { .. } => "paused",
                Event::Resumed { .. } => "resumed",
                Event::Finished { .. } => "finished",
                Event::Stopped { .. } => "stopped",
                Event::LowBattery { .. } => "low battery",
            })
            .collect()
    }

    #[test]
    fn low_battery_stops_the_job() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, min_battery_pct: Some(20), ..config(5) };
        let probe = scripted(&[(false, Some((50, true))), (false, Some((19, true)))]);
        let end = run_job_with(&cfg, &rx, recorder(&mut log), |_| {}, probe).unwrap();
        assert!(matches!(end, Event::LowBattery { completed: 1, percent: 19 }), "{end:?}");
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn low_battery_while_charging_carries_on() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, min_battery_pct: Some(20), ..config(2) };
        let end = run_job_with(&cfg, &rx, recorder(&mut log), |_| {}, scripted(&[(false, Some((5, false)))])).unwrap();
        assert!(matches!(end, Event::Finished { completed: 2 }));
    }

    #[test]
    fn no_battery_never_stops() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, min_battery_pct: Some(99), ..config(2) };
        let end = run_job_with(&cfg, &rx, recorder(&mut log), |_| {}, scripted(&[(false, None)])).unwrap();
        assert!(matches!(end, Event::Finished { completed: 2 }));
    }

    #[test]
    fn locked_screen_pauses_without_counting() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let mut events = Vec::new();
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, pause_when_locked: true, ..config(2) };
        let probe = scripted(&[(false, None), (true, None), (true, None), (false, None)]);
        let end = run_job_with(&cfg, &rx, recorder(&mut log), |e| events.push(e), probe).unwrap();
        assert!(matches!(end, Event::Finished { completed: 2 }));
        assert_eq!(log.len(), 2);
        assert_eq!(kinds(&events), ["started", "performed", "paused", "resumed", "performed", "finished"]);
    }

    #[test]
    fn safeguards_are_ignored_when_off() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, ..config(2) };
        let end = run_job_with(&cfg, &rx, recorder(&mut log), |_| {}, |_| panic!("probed")).unwrap();
        assert!(matches!(end, Event::Finished { completed: 2 }));
    }

    #[test]
    fn jitter_varies_waits_within_bounds() {
        let cfg = JobConfig { jitter_pct: 30, ..config(1) };
        let mut rng = fastrand::Rng::with_seed(7);
        let waits: Vec<u128> = (0..200).map(|_| cfg.next_wait(&mut rng).as_millis()).collect();
        assert!(waits.iter().all(|&w| (700..=1300).contains(&w)), "{waits:?}");
        assert!(waits.iter().any(|&w| w != waits[0]), "waits never varied");
    }

    #[test]
    fn jitter_never_goes_below_minimum() {
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, jitter_pct: MAX_JITTER_PCT, ..config(1) };
        let mut rng = fastrand::Rng::with_seed(1);
        assert!((0..200).all(|_| cfg.next_wait(&mut rng).as_millis() >= u128::from(MIN_INTERVAL_MS)));
    }

    #[test]
    fn no_jitter_keeps_the_exact_interval() {
        let mut rng = fastrand::Rng::with_seed(3);
        assert!((0..20).all(|_| config(1).next_wait(&mut rng) == Duration::from_millis(1000)));
        let awake = JobConfig { action: Action::KeepAwake, jitter_pct: 50, ..config(1) };
        assert_eq!(awake.next_wait(&mut rng), Duration::from_millis(1000));
    }

    #[test]
    fn move_uses_the_configured_range() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let cfg = JobConfig { action: Action::Move, interval_ms: MIN_INTERVAL_MS, move_range: 25, ..config(1) };
        run_job(&cfg, &rx, recorder(&mut log), |_| {}).unwrap();
        assert_eq!(log, ["move 25"]);
    }

    #[test]
    fn next_ms_is_reported_until_the_last_action() {
        let (_tx, rx) = mpsc::channel();
        let mut log = Vec::new();
        let mut next = Vec::new();
        let cfg = JobConfig { interval_ms: MIN_INTERVAL_MS, ..config(2) };
        run_job(&cfg, &rx, recorder(&mut log), |e| match e {
            Event::Started { next_ms, .. } | Event::Performed { next_ms, .. } => next.push(next_ms),
            _ => {}
        })
        .unwrap();
        assert_eq!(next, [Some(MIN_INTERVAL_MS), Some(MIN_INTERVAL_MS), None]);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn event_json_shape() {
        let json = serde_json::to_value(Event::Performed {
            iteration: 1,
            count: Some(2),
            detail: "x".into(),
            next_ms: Some(1500),
        })
        .unwrap();
        assert_eq!(json["kind"], "performed");
        assert_eq!(json["iteration"], 1);
        assert_eq!(json["nextMs"], 1500);
    }
}
