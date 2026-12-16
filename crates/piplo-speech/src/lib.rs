//! Offline recognition and generation-scoped fixture voice controls.

mod call;
mod recognizer;
mod segment;
mod stop;
pub use call::{Call, OnsetEffect, Reply, handle_onset};
pub use recognizer::Moonshine;
pub use segment::{Segment, Segmenter};
pub use stop::StopDetector;

use piplo_perception::Scope;
use std::time::{Duration, Instant};

pub const REFERENCE_TTL: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Report {
    December,
    November,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Open(Report),
    Find(Report),
    Show(Report),
    Next,
    Previous,
    ScrollUp,
    ScrollDown,
    Cancel,
    Correction(Report),
    Choose,
    Dictation,
    Unknown,
}

fn report(words: &str) -> Option<Report> {
    match words {
        "december" | "december report" | "december one" => Some(Report::December),
        "november" | "november report" | "november one" => Some(Report::November),
        _ => None,
    }
}

pub fn parse(text: &str) -> Command {
    if text.len() > 256 {
        return Command::Unknown;
    }
    let lowered = text.to_ascii_lowercase();
    let normalized = lowered
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '"' && c != '\'')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let words = normalized.as_str();
    if words.contains('"')
        || ["quote ", "dictate ", "type "]
            .iter()
            .any(|prefix| words.starts_with(prefix))
    {
        return Command::Dictation;
    }
    match words {
        "stop" | "cancel" | "stop piplo" | "cancel that" => return Command::Cancel,
        "next" | "next report" => return Command::Next,
        "previous" | "previous report" => return Command::Previous,
        "scroll up" => return Command::ScrollUp,
        "scroll down" => return Command::ScrollDown,
        "wait" | "wait no" | "the other one" | "wait the other one" => return Command::Choose,
        _ => {}
    }
    for (prefix, command) in [
        ("open ", Command::Open as fn(Report) -> Command),
        ("find ", Command::Find),
        ("show me ", Command::Show),
        ("wait ", Command::Correction),
        ("actually ", Command::Correction),
        ("no ", Command::Correction),
    ] {
        if let Some(rest) = words.strip_prefix(prefix) {
            let rest = if prefix == "wait " {
                rest.strip_prefix("no ").unwrap_or(rest)
            } else {
                rest
            };
            let rest = rest.strip_prefix("the ").unwrap_or(rest);
            return report(rest).map_or(Command::Choose, command);
        }
    }
    Command::Unknown
}

pub fn complete_endpoint(text: &str) -> bool {
    !matches!(parse(text), Command::Choose | Command::Unknown)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanKind {
    Open(Report),
    Show(Report),
    Scroll(bool),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Plan {
    pub scope: Scope,
    pub generation: u64,
    pub kind: PlanKind,
    expires: Instant,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Idle,
    Paused,
    Choose,
    Stopped,
    Planned(Plan),
    Opened {
        current: Report,
        previously_opened: Option<Report>,
    },
    Shown(Report),
    Scrolled(bool),
}

pub struct Turn {
    scope: Scope,
    generation: u64,
    pending: Option<Plan>,
    selected: Option<(Report, Instant)>,
    opened: Option<Report>,
    paused: bool,
}

impl Turn {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            generation: 0,
            pending: None,
            selected: None,
            opened: None,
            paused: false,
        }
    }

    pub fn partial(&mut self, text: &str) -> Option<Report> {
        match parse(text) {
            Command::Open(report)
            | Command::Find(report)
            | Command::Show(report)
            | Command::Correction(report) => Some(report),
            _ => None,
        }
    }

    pub fn interrupt(&mut self) -> Outcome {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.paused = true;
        Outcome::Paused
    }

    pub fn stop(&mut self) -> Outcome {
        self.interrupt();
        self.selected = None;
        Outcome::Stopped
    }

    pub fn submit(&mut self, text: &str, now: Instant) -> Outcome {
        let command = parse(text);
        if command == Command::Cancel {
            return self.stop();
        }
        let recent = self
            .selected
            .filter(|(_, until)| now < *until)
            .map(|(report, _)| report);
        let kind = match command {
            Command::Open(report) | Command::Correction(report) => PlanKind::Open(report),
            Command::Find(report) | Command::Show(report) => PlanKind::Show(report),
            Command::Next | Command::Previous => match (command, recent) {
                (Command::Next, Some(Report::December)) => PlanKind::Show(Report::November),
                (Command::Previous, Some(Report::November)) => PlanKind::Show(Report::December),
                _ => {
                    self.interrupt();
                    return Outcome::Choose;
                }
            },
            Command::ScrollUp => PlanKind::Scroll(false),
            Command::ScrollDown => PlanKind::Scroll(true),
            Command::Choose => {
                self.interrupt();
                return Outcome::Choose;
            }
            Command::Dictation | Command::Unknown => return Outcome::Idle,
            Command::Cancel => unreachable!(),
        };
        self.interrupt();
        self.paused = false;
        let plan = Plan {
            scope: self.scope,
            generation: self.generation,
            kind,
            expires: now + REFERENCE_TTL,
        };
        self.pending = Some(plan);
        Outcome::Planned(plan)
    }

    pub fn dispatch(&mut self, plan: Plan, actual_scope: Scope, now: Instant) -> Outcome {
        if self.paused
            || actual_scope != self.scope
            || self.pending != Some(plan)
            || now >= plan.expires
        {
            return Outcome::Idle;
        }
        self.pending = None;
        match plan.kind {
            PlanKind::Open(current) => {
                self.selected = Some((current, now + REFERENCE_TTL));
                let previously_opened = self.opened.replace(current);
                Outcome::Opened {
                    current,
                    previously_opened,
                }
            }
            PlanKind::Show(report) => {
                self.selected = Some((report, now + REFERENCE_TTL));
                Outcome::Shown(report)
            }
            PlanKind::Scroll(down) => Outcome::Scrolled(down),
        }
    }
}
