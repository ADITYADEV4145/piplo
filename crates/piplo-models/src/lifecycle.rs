use crate::{Budget, ModelError};
use std::time::{Duration, Instant};

#[derive(Debug, Eq, PartialEq)]
pub enum Status {
    Cold,
    Loading,
    Warm,
    Deterministic(String),
}

pub struct Lifecycle<M> {
    status: Status,
    model: Option<M>,
    loaded_or_used: Instant,
    idle_after: Duration,
}

impl<M> Lifecycle<M> {
    pub fn new(now: Instant, idle_after: Duration) -> Self {
        Self {
            status: Status::Cold,
            model: None,
            loaded_or_used: now,
            idle_after,
        }
    }

    pub fn tick(&mut self, now: Instant) {
        if self.status == Status::Warm
            && now.saturating_duration_since(self.loaded_or_used) >= self.idle_after
        {
            self.model = None;
            self.status = Status::Cold;
        }
    }

    pub fn memory_pressure(&mut self) {
        self.downgrade("Local weights unloaded due to memory pressure");
    }

    fn downgrade(&mut self, reason: impl Into<String>) {
        self.model = None;
        self.status = Status::Deterministic(reason.into());
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn run<T>(
        &mut self,
        budget: &Budget,
        load: impl FnOnce() -> Result<M, ModelError>,
        infer: impl FnOnce(&mut M) -> Result<T, ModelError>,
    ) -> Result<T, ModelError> {
        budget.check()?;
        self.tick(Instant::now());
        if let Status::Deterministic(reason) = &self.status {
            return Err(ModelError::Unavailable(reason.clone()));
        }
        if self.model.is_none() {
            self.status = Status::Loading;
            match load() {
                Ok(model) => {
                    self.model = Some(model);
                    self.status = Status::Warm;
                    self.loaded_or_used = Instant::now();
                }
                Err(error) => {
                    if let ModelError::Unavailable(reason) = &error {
                        self.downgrade(reason);
                    } else {
                        self.status = Status::Cold;
                    }
                    return Err(error);
                }
            }
        }
        budget.check()?;
        let result = infer(self.model.as_mut().expect("warm model is present"));
        self.loaded_or_used = Instant::now();
        if let Err(ModelError::Unavailable(reason)) = &result {
            self.downgrade(reason);
        }
        budget.check()?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cancellation;

    #[test]
    fn warm_reuse_idle_unload_and_pressure_downgrade() {
        let now = Instant::now();
        let idle = Duration::from_secs(10);
        let budget = Budget {
            deadline: now + idle,
            cancellation: Cancellation::default(),
        };
        let mut local = Lifecycle::new(now, idle);
        assert_eq!(local.run(&budget, || Ok(3), |m| Ok(*m)), Ok(3));
        assert_eq!(
            local.run(&budget, || panic!("already warm"), |m| Ok(*m)),
            Ok(3)
        );
        local.tick(Instant::now() + idle);
        assert_eq!(local.status(), &Status::Cold);
        assert_eq!(local.run(&budget, || Ok(42), |m| Ok(*m)), Ok(42));
        local.memory_pressure();
        assert!(matches!(
            local.run(&budget, || panic!("no automatic retry"), |m| Ok(*m)),
            Err(ModelError::Unavailable(_))
        ));
    }

    #[test]
    fn allocation_errors_leave_a_visible_downgrade_reason() {
        let now = Instant::now();
        let budget = Budget {
            deadline: now + Duration::from_secs(10),
            cancellation: Cancellation::default(),
        };
        let mut local = Lifecycle::<()>::new(now, Duration::from_secs(60));
        let failure = local.run(
            &budget,
            || Err(ModelError::Unavailable("insufficient memory".into())),
            |_| Ok(()),
        );
        assert_eq!(
            failure,
            Err(ModelError::Unavailable("insufficient memory".into()))
        );
        assert_eq!(
            local.status(),
            &Status::Deterministic("insufficient memory".into())
        );
    }
}
