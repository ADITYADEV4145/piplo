//! Scoped read-only observations and Guide decisions.

pub mod capture;

pub const MAX_ELEMENTS: usize = 128;
pub const MAX_LABEL_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub pid: i32,
    pub process_started: u64,
    pub id: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope {
    pub window: Window,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn valid(self) -> bool {
        [
            self.x,
            self.y,
            self.width,
            self.height,
            self.x + self.width,
            self.y + self.height,
        ]
        .into_iter()
        .all(f64::is_finite)
            && self.width > 0.0
            && self.height > 0.0
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        if !self.valid() || !other.valid() {
            return None;
        }
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let rect = Self {
            x,
            y,
            width: (self.x + self.width).min(other.x + other.width) - x,
            height: (self.y + self.height).min(other.y + other.height) - y,
        };
        rect.valid().then_some(rect)
    }
}

/// Maps two explicitly related coordinate spaces; negative scale supports Y inversion.
#[derive(Clone, Copy, Debug)]
pub struct Transform {
    pub scale_x: f64,
    pub scale_y: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

impl Transform {
    pub fn map(self, rect: Rect) -> Option<Rect> {
        if !rect.valid() || self.scale_x == 0.0 || self.scale_y == 0.0 {
            return None;
        }
        let x = rect.x * self.scale_x + self.offset_x;
        let y = rect.y * self.scale_y + self.offset_y;
        let width = rect.width * self.scale_x;
        let height = rect.height * self.scale_y;
        let mapped = Rect {
            x: x + width.min(0.0),
            y: y + height.min(0.0),
            width: width.abs(),
            height: height.abs(),
        };
        mapped.valid().then_some(mapped)
    }

    pub fn inverse(self) -> Self {
        Self {
            scale_x: 1.0 / self.scale_x,
            scale_y: 1.0 / self.scale_y,
            offset_x: -self.offset_x / self.scale_x,
            offset_y: -self.offset_y / self.scale_y,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Row,
    Label,
    Button,
    Other,
    Secure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Accessibility,
    Fixture,
}

#[derive(Debug)]
pub struct Element {
    pub role: Role,
    pub label: String,
    pub enabled: Option<bool>,
    pub operations: Vec<String>,
    pub bounds: Rect,
    pub source: Source,
    pub confidence: f32,
}

#[derive(Debug)]
pub struct Observation {
    pub scope: Scope,
    pub revision: u64,
    pub sampled: std::time::Instant,
    pub window_bounds: Rect,
    pub elements: Vec<Element>,
}

#[derive(Debug, PartialEq)]
pub enum Guidance {
    Missing,
    Outline(Rect),
    Choices(Vec<(String, Rect)>),
}

pub struct Guide {
    scope: Scope,
    latest_revision: Option<u64>,
    query: String,
}

impl Guide {
    pub fn new(scope: Scope, query: &str) -> Option<Self> {
        let query = query.trim();
        if query.is_empty() || query.len() > MAX_LABEL_BYTES {
            return None;
        }
        let lowercase = query.to_lowercase();
        let query = ["show me the ", "show me ", "find the ", "find "]
            .into_iter()
            .find_map(|prefix| lowercase.strip_prefix(prefix))
            .unwrap_or(&lowercase)
            .trim_end_matches(['.', '?'])
            .trim();
        (!query.is_empty()).then(|| Self {
            scope,
            latest_revision: None,
            query: query.to_owned(),
        })
    }

    pub fn update(&mut self, snapshot: &Observation) -> Option<Guidance> {
        if snapshot.scope != self.scope
            || self.latest_revision.is_some_and(|r| r >= snapshot.revision)
        {
            return None;
        }
        self.latest_revision = Some(snapshot.revision);
        let mut candidates: Vec<_> = snapshot
            .elements
            .iter()
            .take(MAX_ELEMENTS)
            .filter(|element| matches!(element.role, Role::Row | Role::Label | Role::Button))
            .filter(|element| {
                element.label.len() <= MAX_LABEL_BYTES
                    && element.label.trim().to_lowercase() == self.query
            })
            .filter_map(|element| {
                Some((
                    element,
                    element.bounds.intersection(snapshot.window_bounds)?,
                ))
            })
            .collect();
        if candidates
            .iter()
            .any(|(element, _)| element.role == Role::Row)
        {
            candidates.retain(|(element, _)| element.role == Role::Row);
        }
        candidates.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        Some(match candidates.as_slice() {
            [] => Guidance::Missing,
            [(_, bounds)] => Guidance::Outline(*bounds),
            many => Guidance::Choices(
                many.iter()
                    .enumerate()
                    .map(|(i, (element, bounds))| {
                        (format!("{} — choice {}", element.label, i + 1), *bounds)
                    })
                    .collect(),
            ),
        })
    }
}

/// One replaceable result, invalidated on any scope change.
pub struct Latest<T> {
    scope: Scope,
    slot: Option<T>,
}

impl<T> Latest<T> {
    pub fn new(scope: Scope) -> Self {
        Self { scope, slot: None }
    }

    pub fn reset(&mut self, scope: Scope) {
        self.scope = scope;
        self.slot = None;
    }

    pub fn publish(&mut self, scope: Scope, value: T) -> bool {
        if self.scope != scope {
            return false;
        }
        self.slot = Some(value);
        true
    }

    pub fn take(&mut self) -> Option<T> {
        self.slot.take()
    }
}
