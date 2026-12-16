use super::ax::{Reader, Selection};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use piplo_perception::{Guidance, Guide, MAX_LABEL_BYTES, Observation, Rect};
use std::time::Duration;

const MAX_AGE: Duration = Duration::from_millis(850);

pub(super) struct Session {
    reader: Reader,
    app: objc2::rc::Retained<NSRunningApplication>,
    query: String,
    matcher: Option<Guide>,
    latest: Option<Observation>,
    choices: Vec<(String, Rect)>,
    pub(super) outline: Option<Rect>,
    pub(super) status: String,
}

impl Session {
    pub(super) fn start(generation: u64) -> Result<Self, &'static str> {
        let app = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .filter(|app| {
                app.processIdentifier()
                    != NSRunningApplication::currentApplication().processIdentifier()
            })
            .ok_or("Focus a target window before starting Guide")?;
        let start = app
            .launchDate()
            .ok_or("Target process identity unavailable")?;
        let reader = Reader::start(Selection {
            pid: app.processIdentifier(),
            started: start.timeIntervalSince1970().to_bits(),
            generation,
        })
        .map_err(|_| "Accessibility reader busy; try again shortly")?;
        Ok(Self {
            reader,
            app,
            query: String::new(),
            matcher: None,
            latest: None,
            choices: Vec::new(),
            outline: None,
            status: "Guide · Type “Show me the December report”".into(),
        })
    }

    pub(super) fn submit(&mut self, entered: &str) {
        if let Some(index) = entered
            .trim()
            .strip_prefix("choose ")
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            && let Some((label, bounds)) = self.choices.get(index)
            && self
                .latest
                .as_ref()
                .is_some_and(|snapshot| snapshot.sampled.elapsed() <= MAX_AGE)
        {
            self.outline = Some(*bounds);
            self.status = format!("Guide · {label} (current snapshot)");
            return;
        }
        self.query.clear();
        self.outline = None;
        self.choices.clear();
        if entered.trim().is_empty() || entered.len() > MAX_LABEL_BYTES {
            self.status = "Guide · Enter a short, exact label".into();
            self.matcher = None;
            return;
        }
        self.query.push_str(entered);
        self.matcher = self
            .latest
            .as_ref()
            .and_then(|snapshot| Guide::new(snapshot.scope, entered));
        self.status = "Guide · Waiting for window observation".into();
        self.resolve();
    }

    pub(super) fn poll(&mut self) -> Result<bool, &'static str> {
        let active = NSWorkspace::sharedWorkspace().frontmostApplication();
        if self.app.isTerminated()
            || active.is_none_or(|app| {
                let pid = app.processIdentifier();
                pid != self.app.processIdentifier()
                    && pid != NSRunningApplication::currentApplication().processIdentifier()
            })
        {
            return Err("Guide stopped: focused app changed");
        }
        if let Some(reply) = self.reader.take() {
            self.latest = Some(reply?);
            if self.matcher.is_none() {
                self.matcher = Guide::new(self.latest.as_ref().unwrap().scope, &self.query);
            }
            self.resolve();
            return Ok(true);
        }
        if self
            .latest
            .as_ref()
            .is_some_and(|snapshot| snapshot.sampled.elapsed() > MAX_AGE)
        {
            self.latest = None;
            self.outline = None;
            self.choices.clear();
            self.status = "Guide · Waiting for a fresh observation".into();
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn diagnostics(&self) -> String {
        self.latest.as_ref().map_or_else(
            || "Guide: no current observation".into(),
            |snapshot| {
                format!(
                    "Guide: {} elements · {} ms old",
                    snapshot.elements.len(),
                    snapshot.sampled.elapsed().as_millis()
                )
            },
        )
    }

    fn resolve(&mut self) {
        let Some(snapshot) = self
            .latest
            .as_ref()
            .filter(|snapshot| snapshot.sampled.elapsed() <= MAX_AGE)
        else {
            return;
        };
        let Some(guidance) = self
            .matcher
            .as_mut()
            .and_then(|guide| guide.update(snapshot))
        else {
            return;
        };
        self.outline = None;
        self.choices.clear();
        match guidance {
            Guidance::Missing => {
                self.status = "Guide · No exact label in the selected window".into()
            }
            Guidance::Outline(bounds) => {
                self.outline = Some(bounds);
                self.status = "Guide · One match outlined (read only)".into();
            }
            Guidance::Choices(choices) => {
                self.status = format!(
                    "Guide · {} matches, top to bottom. Type choose 1, choose 2, …",
                    choices.len()
                );
                self.choices = choices;
            }
        }
    }
}
