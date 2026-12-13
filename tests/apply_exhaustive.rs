//! Checks the promise at the top of `src/apply.rs` on every small desk, not on chosen examples:
//! "a failed change never leaves them worse off: either the monitors end up as the layout
//! describes, or the desktop is put back as it was and every monitor that was sent away is told
//! to come back."
//!
//! It runs the real `apply_layout` (and through it the real `validate` and `plan`) against a
//! pretend desk, for every combination of up to three monitors, every layout over them, and
//! every way one display call (two, on smaller desks) can go wrong. How to read a failure and
//! what the pretend desk assumes: `.claude/skills/check-apply-safety/SKILL.md`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::panic::{self, AssertUnwindSafe};
use std::thread;

use deskflip::apply::{ApplyError, apply_layout};
use deskflip::config::{Config, Layout, LayoutMonitor, MonitorConfig, Role, VERSION};
use deskflip::display::{ConnectedMonitor, Display, DisplayError, MonitorId, Snapshot};
use deskflip::input::InputCode;

const NAMES: [&str; 3] = ["A", "B", "C"];
/// The input every monitor really has this PC on.
const THIS_PC: InputCode = InputCode(0x0F);
/// The input the other device (a work laptop) is on.
const OTHER_DEVICE: InputCode = InputCode(0x12);
/// What the settings hold for a monitor nobody has confirmed: a guess, and a wrong one.
const WRONG_GUESS: InputCode = InputCode(0x11);

// --- what is promised ---

struct Promise {
    name: &'static str,
    says: &'static str,
    harm: &'static str,
}

const NO_UNCONFIRMED_INPUT: Promise = Promise {
    name: "NO-UNCONFIRMED-INPUT",
    says: "Deskflip only ever sends a monitor the input its layout names or its own PC input, and only once a person has confirmed that PC input.",
    harm: "A monitor is switched to an input Deskflip cannot bring it back from, and goes dark.",
};
const HONEST_REFUSAL: Promise = Promise {
    name: "HONEST-REFUSAL",
    says: "When Deskflip refuses a layout, it has changed nothing.",
    harm: "The desk is left half changed with nothing to undo it.",
};
const SUCCESS_MATCHES_LAYOUT: Promise = Promise {
    name: "SUCCESS-MATCHES-LAYOUT",
    says: "When Deskflip says it switched, every connected monitor is as the layout describes and the PC still has a main display.",
    harm: "Deskflip reports success while a monitor shows the wrong device or the desktop is on the wrong screens.",
};
const PLAN_IS_DOABLE: Promise = Promise {
    name: "PLAN-IS-DOABLE",
    says: "On hardware that does what it is told, a layout Deskflip accepts is applied without a rollback.",
    harm: "A layout can never be applied: every attempt flickers the screens and undoes itself.",
};
const ROLLBACK_RESTORES: Promise = Promise {
    name: "ROLLBACK-RESTORES",
    says: "When Deskflip says it restored the previous setup, the desktop is on the same monitors with the same main display as before, and every monitor on it that is not showing this PC has been told to come back.",
    harm: "The desktop extends onto a screen showing another device, or is not where it was, while Deskflip says all is restored.",
};
const NEVER_PANICS: Promise = Promise {
    name: "NEVER-PANICS",
    says: "Applying a layout never crashes.",
    harm: "The tray dies in the middle of a change and the monitors stay half switched.",
};

// --- one desk, one layout ---

/// A monitor as the hardware has it before the layout is applied.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Plug {
    Unplugged,
    /// Connected, not part of the desktop, its input left on this PC (turned off by a layout).
    OffDeskShowingPc,
    /// Connected, not part of the desktop, showing the other device (handed over).
    OffDeskShowingOther,
    /// Part of the desktop and showing this PC.
    OnDesk,
}

/// What the settings know about a monitor's PC input.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Known {
    Nothing,
    Guessed,
    Confirmed,
}

/// What the layout asks of a monitor.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    Unlisted,
    Pc,
    Other,
    Off,
}

const PLUGS: [Plug; 4] = [
    Plug::Unplugged,
    Plug::OffDeskShowingPc,
    Plug::OffDeskShowingOther,
    Plug::OnDesk,
];
const KNOWNS: [Known; 3] = [Known::Nothing, Known::Guessed, Known::Confirmed];
const ASKS: [Ask; 4] = [Ask::Unlisted, Ask::Pc, Ask::Other, Ask::Off];
const PER_MONITOR: usize = PLUGS.len() * KNOWNS.len() * ASKS.len();

#[derive(Clone, Copy, Debug)]
struct Monitor {
    plug: Plug,
    known: Known,
    ask: Ask,
}

#[derive(Clone, Debug)]
struct Case {
    monitors: Vec<Monitor>,
    /// Which monitor is the main display to begin with.
    main: usize,
    /// The main display the layout names, if any.
    layout_main: Option<usize>,
    /// Whether another layout with a hotkey shows this PC on every monitor.
    way_back: bool,
    /// Whether extending the desktop makes Windows move the main display to the first monitor.
    extend_moves_main: bool,
}

impl Case {
    fn config(&self) -> Config {
        let id = |index: usize| MonitorId::new(NAMES[index]);
        let monitors = self
            .monitors
            .iter()
            .enumerate()
            .map(|(index, monitor)| MonitorConfig {
                id: id(index),
                model: "TEST".to_owned(),
                label: NAMES[index].to_owned(),
                pc_input: match monitor.known {
                    Known::Nothing => None,
                    Known::Guessed => Some(WRONG_GUESS),
                    Known::Confirmed => Some(THIS_PC),
                },
                pc_input_confirmed: monitor.known == Known::Confirmed,
                inputs: vec![WRONG_GUESS, OTHER_DEVICE, THIS_PC],
            })
            .collect();
        let target = Layout {
            name: "target".to_owned(),
            hotkey: None,
            primary: self.layout_main.map(id),
            monitors: self
                .monitors
                .iter()
                .enumerate()
                .filter_map(|(index, monitor)| {
                    let role = match monitor.ask {
                        Ask::Unlisted => return None,
                        Ask::Pc => Role::Pc,
                        Ask::Other => Role::Other {
                            input: OTHER_DEVICE,
                        },
                        Ask::Off => Role::Off,
                    };
                    Some(LayoutMonitor {
                        id: id(index),
                        role,
                    })
                })
                .collect(),
        };
        let mut layouts = vec![target];
        if self.way_back {
            layouts.push(Layout {
                name: "back".to_owned(),
                hotkey: Some("Ctrl+Alt+1".to_owned()),
                primary: None,
                monitors: (0..self.monitors.len())
                    .map(|index| LayoutMonitor {
                        id: id(index),
                        role: Role::Pc,
                    })
                    .collect(),
            });
        }
        Config {
            version: VERSION,
            cycle_hotkey: None,
            monitors,
            layouts,
        }
    }

    fn screens(&self) -> Vec<Screen> {
        self.monitors
            .iter()
            .enumerate()
            .map(|(index, monitor)| Screen {
                plugged: monitor.plug != Plug::Unplugged,
                on_desk: monitor.plug == Plug::OnDesk,
                main: index == self.main,
                showing: if monitor.plug == Plug::OffDeskShowingOther {
                    OTHER_DEVICE
                } else {
                    THIS_PC
                },
            })
            .collect()
    }
}

// --- the pretend desk ---

#[derive(Clone, PartialEq, Debug)]
struct Screen {
    plugged: bool,
    on_desk: bool,
    main: bool,
    /// The input the monitor is really showing, which the real hardware cannot be asked.
    showing: InputCode,
}

/// A way one display call goes wrong.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Fault {
    /// Reports failure and does nothing.
    Fails,
    /// Reports failure but does it anyway: "a monitor can obey a command it claims to have
    /// rejected" (`src/settings/monitors.rs`).
    FailsButHappens,
    /// Reports success and does nothing, like a driver that silently refuses.
    PretendsToWork,
}

#[derive(Clone, PartialEq, Debug)]
enum Call {
    Snapshot,
    Save,
    ExtendAll,
    SetInput(usize, InputCode),
    SetActive(Vec<usize>, usize),
    Restore,
}

impl Call {
    fn changes_something(&self) -> bool {
        !matches!(self, Call::Snapshot | Call::Save)
    }

    /// The ways this call can go wrong. A call that reports success is believed to have
    /// happened unless the code under test checks afterwards, which it does only for the
    /// desktop arrangement (`execute` in `src/apply.rs` compares a fresh snapshot).
    fn faults(&self) -> &'static [Fault] {
        match self {
            Call::Snapshot | Call::Save => &[Fault::Fails],
            Call::SetInput(..) | Call::Restore => &[Fault::Fails, Fault::FailsButHappens],
            Call::ExtendAll | Call::SetActive(..) => {
                &[Fault::Fails, Fault::FailsButHappens, Fault::PretendsToWork]
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    call: Call,
    fault: Option<Fault>,
    ok: bool,
}

/// Stands in for `WindowsDisplay`. Each method behaves as the real one in
/// `src/display/topology.rs` and `src/display/ddc.rs` is documented to.
struct Desk {
    screens: Vec<Screen>,
    extend_moves_main: bool,
    /// Which calls go wrong, by their place in the order of all calls (0 is the first).
    faults: Vec<(usize, Fault)>,
    log: RefCell<Vec<Entry>>,
}

fn index_of(id: &MonitorId) -> Option<usize> {
    NAMES.iter().position(|name| &MonitorId::new(*name) == id)
}

fn injected() -> DisplayError {
    DisplayError::Os {
        call: "injected fault",
        code: 1,
    }
}

impl Desk {
    fn next_fault(&self) -> Option<Fault> {
        let index = self.log.borrow().len();
        self.faults
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, fault)| *fault)
    }

    fn note(&self, call: Call, fault: Option<Fault>, ok: bool) {
        self.log.borrow_mut().push(Entry { call, fault, ok });
    }

    /// Records a call that changes something. Returns whether it takes effect and what it
    /// reports.
    fn attempt(&self, call: Call) -> (bool, Result<(), DisplayError>) {
        let fault = self.next_fault();
        let happens = !matches!(fault, Some(Fault::Fails | Fault::PretendsToWork));
        let reports_ok = !matches!(fault, Some(Fault::Fails | Fault::FailsButHappens));
        self.note(call, fault, reports_ok);
        (happens, if reports_ok { Ok(()) } else { Err(injected()) })
    }

    /// Records a call the hardware cannot carry out at all.
    fn impossible(&self, call: Call, error: DisplayError) -> Result<(), DisplayError> {
        self.note(call, None, false);
        Err(error)
    }

    fn read(&self, call: Call) -> Result<(), DisplayError> {
        let fault = self.next_fault();
        self.note(call, fault, fault.is_none());
        if fault.is_some() {
            Err(injected())
        } else {
            Ok(())
        }
    }
}

impl Display for Desk {
    type Saved = Vec<(bool, bool)>;

    fn snapshot(&self) -> Result<Snapshot, DisplayError> {
        self.read(Call::Snapshot)?;
        Ok(Snapshot {
            monitors: self
                .screens
                .iter()
                .enumerate()
                .filter(|(_, screen)| screen.plugged)
                .map(|(index, screen)| ConnectedMonitor {
                    id: MonitorId::new(NAMES[index]),
                    model: "TEST".to_owned(),
                    active: screen.on_desk,
                    primary: screen.on_desk && screen.main,
                    rect: None,
                })
                .collect(),
        })
    }

    fn extend_all(&mut self) -> Result<(), DisplayError> {
        let (happens, report) = self.attempt(Call::ExtendAll);
        if happens {
            let first = self.screens.iter().position(|screen| screen.plugged);
            let move_main = self.extend_moves_main;
            for (index, screen) in self.screens.iter_mut().enumerate() {
                screen.on_desk = screen.plugged;
                if move_main {
                    screen.main = Some(index) == first;
                }
            }
        }
        report
    }

    fn set_active(
        &mut self,
        keep: &BTreeSet<MonitorId>,
        primary: &MonitorId,
    ) -> Result<(), DisplayError> {
        let kept: Vec<usize> = keep.iter().filter_map(index_of).collect();
        let main = index_of(primary);
        let call = Call::SetActive(kept.clone(), main.unwrap_or(usize::MAX));
        // The real call can only take monitors away, and puts the origin on the main one
        // (`topology::set_active`).
        let possible = kept.len() == keep.len()
            && kept.iter().all(|&index| self.screens[index].on_desk)
            && main.is_some_and(|main| kept.contains(&main));
        if !possible {
            return self.impossible(call, DisplayError::NotActive);
        }
        let (happens, report) = self.attempt(call);
        if happens {
            for (index, screen) in self.screens.iter_mut().enumerate() {
                screen.on_desk = kept.contains(&index);
                screen.main = Some(index) == main;
            }
        }
        report
    }

    fn save(&self) -> Result<Self::Saved, DisplayError> {
        self.read(Call::Save)?;
        Ok(self
            .screens
            .iter()
            .map(|screen| (screen.on_desk, screen.main))
            .collect())
    }

    fn restore(&mut self, saved: &Self::Saved) -> Result<(), DisplayError> {
        let (happens, report) = self.attempt(Call::Restore);
        if happens {
            for (screen, &(on_desk, main)) in self.screens.iter_mut().zip(saved) {
                screen.on_desk = on_desk;
                screen.main = main;
            }
        }
        report
    }

    fn set_input(&mut self, monitor: &MonitorId, input: InputCode) -> Result<(), DisplayError> {
        let Some(index) = index_of(monitor) else {
            return self.impossible(
                Call::SetInput(usize::MAX, input),
                DisplayError::NotConnected,
            );
        };
        let call = Call::SetInput(index, input);
        // A monitor can be sent a command only while the desktop uses it (`topology::gdi_name`).
        if !self.screens[index].plugged {
            return self.impossible(call, DisplayError::NotConnected);
        }
        if !self.screens[index].on_desk {
            return self.impossible(call, DisplayError::NotActive);
        }
        let (happens, report) = self.attempt(call);
        if happens {
            self.screens[index].showing = input;
        }
        report
    }
}

// --- one run, and what it must satisfy ---

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Outcome {
    Switched,
    Refused,
    RolledBack,
    RollbackFailed,
    Panicked,
}

struct Run {
    faults: Vec<(usize, Fault)>,
    before: Vec<Screen>,
    after: Vec<Screen>,
    log: Vec<Entry>,
    outcome: Outcome,
    message: String,
}

fn run(case: &Case, config: &Config, faults: &[(usize, Fault)]) -> Run {
    let before = case.screens();
    let mut desk = Desk {
        screens: before.clone(),
        extend_moves_main: case.extend_moves_main,
        faults: faults.to_vec(),
        log: RefCell::new(Vec::new()),
    };
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        apply_layout(&mut desk, config, "target")
    }));
    let (outcome, message) = match result {
        Ok(Ok(_)) => (Outcome::Switched, "switched".to_owned()),
        Ok(Err(error)) => {
            let outcome = match error {
                ApplyError::RolledBack { .. } => Outcome::RolledBack,
                ApplyError::RollbackFailed { .. } => Outcome::RollbackFailed,
                _ => Outcome::Refused,
            };
            (outcome, error.to_string())
        }
        Err(_) => (Outcome::Panicked, "panicked".to_owned()),
    };
    Run {
        faults: faults.to_vec(),
        before,
        after: desk.screens,
        log: desk.log.into_inner(),
        outcome,
        message,
    }
}

fn broken_promises(case: &Case, run: &Run) -> Vec<&'static Promise> {
    let mut broken = Vec::new();
    let monitors = &case.monitors;

    if run.outcome == Outcome::Panicked {
        broken.push(&NEVER_PANICS);
    }

    let sends_are_safe = run.log.iter().all(|entry| match entry.call {
        Call::SetInput(index, input) => monitors.get(index).is_some_and(|monitor| {
            monitor.known == Known::Confirmed
                && (input == THIS_PC || (input == OTHER_DEVICE && monitor.ask == Ask::Other))
        }),
        _ => true,
    });
    if !sends_are_safe {
        broken.push(&NO_UNCONFIRMED_INPUT);
    }

    if run.outcome == Outcome::Refused && run.log.iter().any(|entry| entry.call.changes_something())
    {
        broken.push(&HONEST_REFUSAL);
    }

    if run.outcome == Outcome::Switched && !matches_layout(case, run) {
        broken.push(&SUCCESS_MATCHES_LAYOUT);
    }

    if run.faults.is_empty() && matches!(run.outcome, Outcome::RolledBack | Outcome::RollbackFailed)
    {
        broken.push(&PLAN_IS_DOABLE);
    }

    if run.outcome == Outcome::RolledBack && !restored(run) {
        broken.push(&ROLLBACK_RESTORES);
    }

    broken
}

/// Whether the desk after a reported success is what the layout describes (the table in
/// `README.md`, "What it does").
fn matches_layout(case: &Case, run: &Run) -> bool {
    let after = &run.after;
    let on_desk: Vec<usize> = (0..after.len()).filter(|&i| after[i].on_desk).collect();
    let mains = after.iter().filter(|screen| screen.main && screen.on_desk);
    if on_desk.is_empty() || mains.count() != 1 {
        return false;
    }
    // Windows needs one display. When every monitor on the desk is handed over, the desktop
    // stays on them, out of sight (`plan` in `src/plan.rs`).
    let desktop_left_behind = on_desk
        .iter()
        .all(|&i| case.monitors[i].ask == Ask::Other && run.before[i].on_desk);

    let each_as_asked = case.monitors.iter().enumerate().all(|(i, monitor)| {
        let (was, now) = (&run.before[i], &after[i]);
        if !was.plugged {
            return now == was;
        }
        match monitor.ask {
            Ask::Unlisted => now.on_desk == was.on_desk && now.showing == was.showing,
            Ask::Pc => {
                now.on_desk
                    && now.showing
                        == if monitor.known == Known::Confirmed {
                            THIS_PC
                        } else {
                            was.showing
                        }
            }
            Ask::Other => now.showing == OTHER_DEVICE && (!now.on_desk || desktop_left_behind),
            Ask::Off => !now.on_desk && now.showing == was.showing,
        }
    });
    // The layout's main display if it names one that shows this PC; otherwise "whichever is
    // main already" (`Layout::primary` in `src/config.rs`), while that one stays on the desktop.
    let named = case
        .layout_main
        .filter(|&main| case.monitors[main].ask == Ask::Pc && run.before[main].plugged);
    let main_as_asked = match named {
        Some(main) => after[main].main,
        None => !after[case.main].on_desk || after[case.main].main,
    };
    each_as_asked && main_as_asked
}

/// Whether the desk after a reported rollback is back as it was.
fn restored(run: &Run) -> bool {
    let restore = run
        .log
        .iter()
        .rposition(|entry| entry.call == Call::Restore);
    let told_to_come_back = |index: usize| {
        restore.is_some_and(|restore| {
            run.log[restore..]
                .iter()
                .any(|entry| entry.call == Call::SetInput(index, THIS_PC))
        })
    };
    run.before
        .iter()
        .zip(&run.after)
        .enumerate()
        .all(|(index, (was, now))| {
            now.on_desk == was.on_desk
                && now.main == was.main
                && (!now.on_desk || now.showing == THIS_PC || told_to_come_back(index))
        })
}

// --- telling a failure as a story ---

fn input_words(input: InputCode) -> &'static str {
    match input {
        THIS_PC => "this PC",
        OTHER_DEVICE => "the other device",
        _ => "an unconfirmed guess",
    }
}

fn desk_words(screens: &[Screen]) -> String {
    let parts: Vec<String> = screens
        .iter()
        .enumerate()
        .map(|(index, screen)| {
            let name = NAMES[index];
            if !screen.plugged {
                format!("{name} unplugged")
            } else {
                format!(
                    "{name} {}{}, showing {}",
                    if screen.on_desk {
                        "on the desktop"
                    } else {
                        "off the desktop"
                    },
                    if screen.on_desk && screen.main {
                        " (main)"
                    } else {
                        ""
                    },
                    input_words(screen.showing)
                )
            }
        })
        .collect();
    parts.join("; ")
}

fn story(case: &Case, run: &Run, promise: &Promise) -> String {
    let mut out = String::new();
    // Writing to a String cannot fail.
    let _ = writeln!(out, "{} is broken.", promise.name);
    let _ = writeln!(out, "  Promise:  {}", promise.says);
    let _ = writeln!(out, "  Harm:     {}", promise.harm);
    let _ = writeln!(out, "  Before:   {}", desk_words(&run.before));
    let settings: Vec<String> = case
        .monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| {
            format!(
                "{} PC input {}",
                NAMES[index],
                match monitor.known {
                    Known::Nothing => "unknown",
                    Known::Guessed => "guessed, not confirmed",
                    Known::Confirmed => "confirmed",
                }
            )
        })
        .collect();
    let _ = writeln!(out, "  Settings: {}", settings.join("; "));
    let layout: Vec<String> = case
        .monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| {
            format!(
                "{} {}",
                NAMES[index],
                match monitor.ask {
                    Ask::Unlisted => "don't change",
                    Ask::Pc => "this PC",
                    Ask::Other => "another device",
                    Ask::Off => "off",
                }
            )
        })
        .collect();
    let _ = writeln!(
        out,
        "  Layout:   {}; main display {}; {}",
        layout.join("; "),
        case.layout_main.map_or("not set", |main| NAMES[main]),
        if case.way_back {
            "another layout with a hotkey shows this PC"
        } else {
            "no other layout"
        }
    );
    if case.extend_moves_main {
        let _ = writeln!(
            out,
            "  Windows:  extending the desktop moves the main display to the first monitor"
        );
    }
    let _ = writeln!(out, "  Calls, in order:");
    for (index, entry) in run.log.iter().enumerate() {
        let call = match &entry.call {
            Call::Snapshot => "look at the desktop".to_owned(),
            Call::Save => "save the arrangement".to_owned(),
            Call::ExtendAll => "extend the desktop onto every monitor".to_owned(),
            Call::SetInput(monitor, input) => format!(
                "tell {} to show {}",
                NAMES.get(*monitor).unwrap_or(&"an unknown monitor"),
                input_words(*input)
            ),
            Call::SetActive(kept, main) => format!(
                "keep only {} on the desktop, main {}",
                kept.iter()
                    .map(|&index| NAMES[index])
                    .collect::<Vec<_>>()
                    .join(" and "),
                NAMES.get(*main).unwrap_or(&"unknown")
            ),
            Call::Restore => "restore the saved arrangement".to_owned(),
        };
        let result = match (entry.fault, entry.ok) {
            (None, true) => "ok",
            (None, false) => "refused by the hardware",
            (Some(Fault::Fails), _) => "MADE TO FAIL",
            (Some(Fault::FailsButHappens), _) => "MADE TO REPORT FAILURE, though it happened",
            (Some(Fault::PretendsToWork), _) => "MADE TO REPORT SUCCESS, though nothing happened",
        };
        let _ = writeln!(out, "    {}. {call}: {result}", index + 1);
    }
    let _ = writeln!(out, "  Deskflip: {}", run.message);
    let _ = writeln!(out, "  After:    {}", desk_words(&run.after));
    out
}

// --- every case ---

#[derive(Default)]
struct Report {
    cases: u64,
    runs: u64,
    outcomes: BTreeMap<Outcome, u64>,
    /// Per broken promise and per kind of thing that went wrong: how many runs broke it, and
    /// the story of the smallest one. Different kinds are usually different bugs.
    broken: BTreeMap<(&'static str, String), (u64, usize, String)>,
}

/// What was made to go wrong in a run, without saying on which desk: "set_input fails but
/// happens, then snapshot fails".
fn what_went_wrong(run: &Run) -> String {
    let parts: Vec<String> = run
        .faults
        .iter()
        .map(|&(at, fault)| {
            let call = match run.log[at].call {
                Call::Snapshot => "snapshot",
                Call::Save => "save",
                Call::ExtendAll => "extend_all",
                Call::SetInput(..) => "set_input",
                Call::SetActive(..) => "set_active",
                Call::Restore => "restore",
            };
            let how = match fault {
                Fault::Fails => "fails",
                Fault::FailsButHappens => "fails but happens",
                Fault::PretendsToWork => "pretends to work",
            };
            format!("{call} {how}")
        })
        .collect();
    if parts.is_empty() {
        "nothing goes wrong".to_owned()
    } else {
        parts.join(", then ")
    }
}

impl Report {
    fn record(&mut self, case: &Case, run: &Run) {
        self.runs += 1;
        *self.outcomes.entry(run.outcome).or_default() += 1;
        for promise in broken_promises(case, run) {
            let size = case.monitors.len() * 100 + run.faults.len() * 10 + run.log.len();
            let entry = self
                .broken
                .entry((promise.name, what_went_wrong(run)))
                .or_insert_with(|| (0, usize::MAX, String::new()));
            entry.0 += 1;
            if size < entry.1 {
                entry.1 = size;
                entry.2 = story(case, run, promise);
            }
        }
    }

    fn merge(&mut self, other: Report) {
        self.cases += other.cases;
        self.runs += other.runs;
        for (outcome, count) in other.outcomes {
            *self.outcomes.entry(outcome).or_default() += count;
        }
        for (key, (count, size, text)) in other.broken {
            let entry = self
                .broken
                .entry(key)
                .or_insert_with(|| (0, usize::MAX, String::new()));
            entry.0 += count;
            if size < entry.1 {
                entry.1 = size;
                entry.2 = text;
            }
        }
    }

    fn count(&self, outcome: Outcome) -> u64 {
        self.outcomes.get(&outcome).copied().unwrap_or(0)
    }
}

/// Runs the case with these faults, then with each further fault that could follow them.
fn explore(
    case: &Case,
    config: &Config,
    faults: &mut Vec<(usize, Fault)>,
    max_faults: usize,
    report: &mut Report,
) {
    let run = run(case, config, faults);
    report.record(case, &run);
    if faults.len() == max_faults {
        return;
    }
    let from = faults.last().map_or(0, |(at, _)| at + 1);
    for (at, entry) in run.log.iter().enumerate().skip(from) {
        for &fault in entry.call.faults() {
            faults.push((at, fault));
            explore(case, config, faults, max_faults, report);
            faults.pop();
        }
    }
}

/// The monitors numbered `code` in the list of every combination of `count` monitors.
fn monitors_numbered(mut code: usize, count: usize) -> Vec<Monitor> {
    (0..count)
        .map(|_| {
            let one = code % PER_MONITOR;
            code /= PER_MONITOR;
            Monitor {
                plug: PLUGS[one % PLUGS.len()],
                known: KNOWNS[one / PLUGS.len() % KNOWNS.len()],
                ask: ASKS[one / (PLUGS.len() * KNOWNS.len())],
            }
        })
        .collect()
}

fn explore_monitors(monitors: &[Monitor], max_faults: usize, report: &mut Report) {
    let count = monitors.len();
    let hides_pc = monitors.iter().all(|monitor| monitor.ask != Ask::Pc)
        && monitors.iter().any(|monitor| monitor.ask == Ask::Other);
    let something_off_desk = monitors.iter().any(|monitor| {
        matches!(
            monitor.plug,
            Plug::OffDeskShowingPc | Plug::OffDeskShowingOther
        )
    });
    // Windows always has a main display, so a desk with no monitor on it does not exist.
    for main in (0..count).filter(|&index| monitors[index].plug == Plug::OnDesk) {
        for layout_main in std::iter::once(None).chain((0..count).map(Some)) {
            for way_back in [false, true] {
                // Another layout matters only to a layout that hides this PC.
                if way_back && !hides_pc {
                    continue;
                }
                for extend_moves_main in [false, true] {
                    // Extending changes nothing unless some monitor is off the desktop.
                    if extend_moves_main && !something_off_desk {
                        continue;
                    }
                    let case = Case {
                        monitors: monitors.to_vec(),
                        main,
                        layout_main,
                        way_back,
                        extend_moves_main,
                    };
                    report.cases += 1;
                    explore(&case, &case.config(), &mut Vec::new(), max_faults, report);
                }
            }
        }
    }
}

/// Every desk of `count` monitors, with up to `max_faults` display calls going wrong.
fn explore_desks(count: usize, max_faults: usize) -> Report {
    let total = PER_MONITOR.pow(u32::try_from(count).unwrap());
    let workers = thread::available_parallelism().map_or(4, usize::from);
    let mut report = Report::default();
    thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|worker| {
                scope.spawn(move || {
                    let mut report = Report::default();
                    for code in (worker..total).step_by(workers) {
                        explore_monitors(&monitors_numbered(code, count), max_faults, &mut report);
                    }
                    report
                })
            })
            .collect();
        for handle in handles {
            report.merge(handle.join().unwrap());
        }
    });
    report
}

/// Fails with a story for each broken promise. `reaches` lists the outcomes this scope must
/// produce: a check that never reaches a rollback would pass without checking one.
fn check(scope: &str, reports: Vec<Report>, reaches: &[Outcome]) {
    let mut total = Report::default();
    for report in reports {
        total.merge(report);
    }
    // The SCOPE and BROKEN lines are read by `.claude/skills/check-apply-safety/check.ps1`.
    println!(
        "SCOPE | {scope} | {} desks and layouts | {} runs | {} switched | {} refused | {} rolled back | {} rollback failed",
        total.cases,
        total.runs,
        total.count(Outcome::Switched),
        total.count(Outcome::Refused),
        total.count(Outcome::RolledBack),
        total.count(Outcome::RollbackFailed),
    );
    if !total.broken.is_empty() {
        let mut message = format!("\n{scope}\n\n");
        for ((promise, wrong), (count, _, text)) in &total.broken {
            println!("BROKEN | {scope} | {promise} | {wrong} | {count} runs");
            let _ = writeln!(
                message,
                "{text}  ({count} runs break this promise when {wrong}; this is the smallest)\n"
            );
        }
        panic!("{message}");
    }
    for outcome in reaches {
        assert!(
            total.count(*outcome) > 0,
            "{scope}: no run ended as {outcome:?} any more, so a pass means nothing"
        );
    }
}

#[test]
fn one_call_going_wrong_on_up_to_three_monitors() {
    check(
        "up to 3 monitors, 1 call going wrong",
        vec![
            explore_desks(1, 1),
            explore_desks(2, 1),
            explore_desks(3, 1),
        ],
        &[Outcome::Switched, Outcome::Refused, Outcome::RolledBack],
    );
}

#[test]
fn two_calls_going_wrong_on_up_to_two_monitors() {
    check(
        "up to 2 monitors, 2 calls going wrong",
        vec![explore_desks(1, 2), explore_desks(2, 2)],
        &[
            Outcome::Switched,
            Outcome::Refused,
            Outcome::RolledBack,
            Outcome::RollbackFailed,
        ],
    );
}
