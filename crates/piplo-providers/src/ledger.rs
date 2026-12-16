use crate::sqlite::Daily;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Unit {
    NanoUsd,
    MicroCredit,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub cached_input: u64,
    pub output: u64,
    pub images: u64,
    pub audio_millis: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Rate {
    pub dated: &'static str,
    pub unit: Unit,
    pub input: u64,
    pub cached_input: u64,
    pub output: u64,
    pub image: Option<u64>,
    pub audio_millis: Option<u64>,
    pub minimum: u64,
}

impl Rate {
    pub fn quote(self, usage: Usage) -> Option<u64> {
        let uncached = usage.input.checked_sub(usage.cached_input)?;
        let image = modality_charge(usage.images, self.image)?;
        let audio = modality_charge(usage.audio_millis, self.audio_millis)?;
        Some(
            uncached
                .checked_mul(self.input)?
                .checked_add(usage.cached_input.checked_mul(self.cached_input)?)?
                .checked_add(usage.output.checked_mul(self.output)?)?
                .checked_add(image)?
                .checked_add(audio)?
                .max(self.minimum),
        )
    }

    pub fn worst_case(self, mut ceiling: Usage) -> Option<u64> {
        ceiling.cached_input = 0;
        Self {
            input: self.input.max(self.cached_input),
            ..self
        }
        .quote(ceiling)
    }
}

fn modality_charge(quantity: u64, rate: Option<u64>) -> Option<u64> {
    if quantity == 0 {
        Some(0)
    } else {
        quantity.checked_mul(rate?)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BudgetError {
    UnknownPrice,
    HardCap,
    AboveReservation,
    Storage,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Spend {
    pub provider: u64,
    pub estimated: u64,
    pub reserved: u64,
    pub verified_completions: u64,
}

impl Spend {
    pub fn cost_per_verified_completion(self) -> Option<f64> {
        (self.verified_completions > 0).then(|| {
            (self.provider as f64 + self.estimated as f64) / self.verified_completions as f64
        })
    }

    fn total(self) -> Option<u64> {
        self.provider
            .checked_add(self.estimated)?
            .checked_add(self.reserved)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Caps {
    pub per_task: u64,
    pub daily: u64,
}

#[derive(Default)]
struct State {
    days: HashMap<(u64, Unit), Spend>,
    tasks: HashMap<(u64, u64, Unit), Spend>,
    exceeded: bool,
}

#[derive(Clone, Default)]
pub struct Ledger {
    state: Arc<Mutex<State>>,
    daily: Option<Arc<Daily>>,
    _realtime_lock: Option<Arc<std::fs::File>>,
}

impl Ledger {
    pub fn open_user() -> Result<Self, BudgetError> {
        Self::open(&Self::user_directory()?.join("spend.sqlite3"))
    }

    pub fn open_realtime_user() -> Result<Self, BudgetError> {
        let directory = Self::user_directory()?;
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("realtime-spend.lock"))
            .map_err(|_| BudgetError::Storage)?;
        lock.try_lock().map_err(|_| BudgetError::Storage)?;
        let mut ledger = Self::open(&directory.join("realtime-spend.sqlite3"))?;
        if let Some(db) = &ledger.daily {
            db.expire_realtime_leases()?;
        }
        ledger._realtime_lock = Some(Arc::new(lock));
        Ok(ledger)
    }

    fn user_directory() -> Result<std::path::PathBuf, BudgetError> {
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .ok_or(BudgetError::Storage)?;
        let directory = std::path::PathBuf::from(home).join(if cfg!(target_os = "macos") {
            "Library/Application Support/Piplo"
        } else {
            ".local/state/piplo"
        });
        std::fs::create_dir_all(&directory).map_err(|_| BudgetError::Storage)?;
        Ok(directory)
    }

    pub fn open(path: &std::path::Path) -> Result<Self, BudgetError> {
        Ok(Self {
            daily: Some(Arc::new(Daily::open(path)?)),
            ..Self::default()
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn reserve(
        &self,
        day: u64,
        task: u64,
        rate: Option<Rate>,
        ceiling: Usage,
        caps: Caps,
    ) -> Result<Reservation, BudgetError> {
        let rate = rate.ok_or(BudgetError::UnknownPrice)?;
        let amount = rate.worst_case(ceiling).ok_or(BudgetError::UnknownPrice)?;
        let day_key = (day, rate.unit);
        let task_key = (day, task, rate.unit);
        let mut state = self.lock();
        let fits = |row: Option<&Spend>, cap| {
            row.copied()
                .unwrap_or_default()
                .total()
                .and_then(|used| used.checked_add(amount))
                .is_some_and(|next| next <= cap)
        };
        if state.exceeded
            || !fits(state.days.get(&day_key), caps.daily)
            || !fits(state.tasks.get(&task_key), caps.per_task)
        {
            return Err(BudgetError::HardCap);
        }
        let durable_id = self
            .daily
            .as_ref()
            .map(|db| db.reserve(day, rate.unit, amount, caps.daily))
            .transpose()?;
        state.days.entry(day_key).or_default().reserved += amount;
        state.tasks.entry(task_key).or_default().reserved += amount;
        Ok(Reservation {
            ledger: self.clone(),
            day,
            task,
            rate,
            amount,
            sent: false,
            settled: false,
            strict: true,
            durable_id,
        })
    }

    pub fn reserve_realtime(
        &self,
        day: u64,
        rate: Rate,
        ceiling: Usage,
        cap: u64,
    ) -> Result<Reservation, BudgetError> {
        let mut reservation = self.reserve(
            day,
            1,
            Some(rate),
            ceiling,
            Caps {
                per_task: cap,
                daily: cap,
            },
        )?;
        reservation.strict = false;
        Ok(reservation)
    }

    pub fn day(&self, day: u64, unit: Unit) -> Result<Spend, BudgetError> {
        if let Some(db) = &self.daily {
            return db.read(day, unit);
        }
        Ok(self
            .lock()
            .days
            .get(&(day, unit))
            .copied()
            .unwrap_or_default())
    }

    pub fn verified(&self, day: u64, unit: Unit) -> Result<(), BudgetError> {
        if let Some(db) = &self.daily {
            return db.verified(day, unit);
        }
        let mut state = self.lock();
        let spend = state.days.entry((day, unit)).or_default();
        spend.verified_completions = spend.verified_completions.saturating_add(1);
        Ok(())
    }
}

pub struct Reservation {
    ledger: Ledger,
    day: u64,
    task: u64,
    rate: Rate,
    amount: u64,
    sent: bool,
    settled: bool,
    strict: bool,
    durable_id: Option<i64>,
}

impl Reservation {
    pub fn release_without_charge(mut self) -> Result<(), BudgetError> {
        self.settle(Some(0))
    }

    pub fn mark_sent(&mut self) {
        self.sent = true;
    }

    pub fn reconcile(mut self, actual: Usage) -> Result<(), BudgetError> {
        self.settle(self.rate.quote(actual))
    }

    pub(crate) fn reconcile_credits(mut self, credits: u64) -> Result<(), BudgetError> {
        self.settle(credits.checked_mul(1_000_000))
    }

    fn settle(&mut self, provider: Option<u64>) -> Result<(), BudgetError> {
        let amount = provider.unwrap_or(if self.sent { self.amount } else { 0 });
        let exceeded = self.strict && amount > self.amount;
        let mut state = self.ledger.lock();
        self.settled = true;
        if let (Some(db), Some(id)) = (&self.ledger.daily, self.durable_id) {
            db.settle(id, amount, provider.is_some(), exceeded)?;
        }
        let update = |spend: &mut Spend| {
            spend.reserved -= self.amount;
            let charged = if provider.is_some() {
                &mut spend.provider
            } else {
                &mut spend.estimated
            };
            *charged = charged.saturating_add(amount);
        };
        update(
            state
                .days
                .get_mut(&(self.day, self.rate.unit))
                .expect("reserved day"),
        );
        update(
            state
                .tasks
                .get_mut(&(self.day, self.task, self.rate.unit))
                .expect("reserved task"),
        );
        if exceeded {
            state.exceeded = true;
            Err(BudgetError::AboveReservation)
        } else {
            Ok(())
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.settled {
            let _ = self.settle(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_settles_above_its_estimate_without_poisoning_later_turns() {
        let ledger = Ledger::default();
        let reserve = || ledger.reserve_realtime(1, RATE, CEILING, 500);
        let mut reply = reserve().unwrap();
        reply.mark_sent();
        reply
            .reconcile(Usage {
                input: 20,
                ..Usage::default()
            })
            .unwrap();
        assert_eq!(ledger.day(1, RATE.unit).unwrap().provider, 200);
        let mut cancelled = reserve().unwrap();
        cancelled.mark_sent();
        cancelled.release_without_charge().unwrap();
        assert_eq!(ledger.day(1, RATE.unit).unwrap().reserved, 0);
        assert!(reserve().is_ok());
    }

    #[test]
    fn sqlite_limits_survive_reopen_and_include_other_connections() {
        let directory = std::env::temp_dir().join(format!(
            "piplo-ledger-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("spend.sqlite3");
        let caps = Caps {
            per_task: 100,
            daily: 100,
        };
        let reserve = |ledger: &Ledger, day| ledger.reserve(day, 1, Some(RATE), CEILING, caps);
        let first = Ledger::open(&path).unwrap();
        let second = Ledger::open(&path).unwrap();
        let active = reserve(&first, 1).unwrap();
        assert!(matches!(reserve(&second, 1), Err(BudgetError::HardCap)));
        drop(active);
        let mut sent = reserve(&second, 1).unwrap();
        sent.mark_sent();
        drop(sent);
        drop(first);
        drop(second);
        let reopened = Ledger::open(&path).unwrap();
        assert_eq!(reopened.day(1, RATE.unit).unwrap().estimated, 100);
        assert!(matches!(reserve(&reopened, 1), Err(BudgetError::HardCap)));
        assert!(reserve(&reopened, 2).is_ok());
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    const RATE: Rate = Rate {
        dated: "fixture",
        unit: Unit::NanoUsd,
        input: 10,
        cached_input: 1,
        output: 20,
        image: None,
        audio_millis: None,
        minimum: 0,
    };
    const CEILING: Usage = Usage {
        input: 10,
        cached_input: 0,
        output: 0,
        images: 0,
        audio_millis: 0,
    };

    #[test]
    fn concurrent_reservations_share_the_daily_cap() {
        let ledger = Ledger::default();
        let held = Barrier::new(8);
        let admitted = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for task in 0..8 {
                let (ledger, held, admitted) = (&ledger, &held, &admitted);
                scope.spawn(move || {
                    let result = ledger.reserve(
                        1,
                        task,
                        Some(RATE),
                        CEILING,
                        Caps {
                            per_task: 100,
                            daily: 200,
                        },
                    );
                    if result.is_ok() {
                        admitted.fetch_add(1, Ordering::Relaxed);
                    }
                    held.wait();
                    drop(result);
                });
            }
        });
        assert_eq!(admitted.load(Ordering::Relaxed), 2);
        assert_eq!(ledger.day(1, RATE.unit).unwrap(), Spend::default());
    }

    #[test]
    fn bills_failures_and_releases_unused_reservations() {
        let ledger = Ledger::default();
        let caps = Caps {
            per_task: 200,
            daily: 200,
        };
        let mut failed = ledger.reserve(1, 1, Some(RATE), CEILING, caps).unwrap();
        failed.mark_sent();
        drop(failed);
        let sent = ledger.reserve(1, 1, Some(RATE), CEILING, caps).unwrap();
        sent.reconcile(Usage {
            cached_input: 8,
            ..CEILING
        })
        .unwrap();
        ledger.verified(1, RATE.unit).unwrap();
        let actual = ledger.day(1, RATE.unit).unwrap();
        assert_eq!(
            (actual.provider, actual.estimated, actual.reserved),
            (28, 100, 0)
        );
        assert_eq!(actual.cost_per_verified_completion(), Some(128.0));
        assert!(matches!(
            ledger.reserve(1, 1, Some(RATE), CEILING, caps),
            Err(BudgetError::HardCap)
        ));
        assert!(matches!(
            ledger.reserve(
                1,
                2,
                Some(RATE),
                Usage {
                    images: 1,
                    ..CEILING
                },
                caps
            ),
            Err(BudgetError::UnknownPrice)
        ));
    }
}
