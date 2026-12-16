#[cfg(feature = "vision")]
mod choices;
pub mod lifecycle;
#[cfg(feature = "vision")]
pub mod metadata;
#[cfg(feature = "vision")]
pub mod quantized_metadata;
pub mod store;
#[cfg(feature = "vision")]
pub mod vision;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
pub struct Budget {
    pub deadline: Instant,
    pub cancellation: Cancellation,
}

impl Budget {
    pub fn check(&self) -> Result<(), ModelError> {
        if self.cancellation.0.load(Ordering::Acquire) {
            Err(ModelError::Canceled)
        } else if Instant::now() >= self.deadline {
            Err(ModelError::Deadline)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum ModelError {
    Canceled,
    Deadline,
    InvalidInput,
    InvalidOutput,
    Unavailable(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Modality {
    Text,
    Rgb,
}

#[derive(Clone, Copy, Debug)]
pub struct Capabilities {
    pub modalities: &'static [Modality],
    pub max_input_bytes: usize,
    pub max_image_edge: u16,
    pub estimated_peak_bytes: u64,
    pub provenance: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CandidateId(pub u16);

#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub id: CandidateId,
    pub observed_label: &'a str,
}

pub struct DecisionInput<'a> {
    pub request: &'a str,
    pub candidates: &'a [Candidate<'a>],
}

pub struct Crop<'a> {
    pub width: u16,
    pub height: u16,
    pub rgb: &'a [u8],
}

impl Crop<'_> {
    pub fn validate(&self, max_edge: u16) -> Result<(), ModelError> {
        let (width, height) = (usize::from(self.width), usize::from(self.height));
        if width == 0
            || height == 0
            || self.width.max(self.height) > max_edge
            || width.checked_mul(height).and_then(|n| n.checked_mul(3)) != Some(self.rgb.len())
        {
            return Err(ModelError::InvalidInput);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Select(CandidateId),
    Clarify,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expected {
    Highlighted(CandidateId),
    Opened(CandidateId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub candidate: CandidateId,
    pub expected: Expected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Plan {
    Next(Step),
    Clarify,
}

pub trait DecisionModel {
    fn capabilities(&self) -> Capabilities;
    fn decide(
        &mut self,
        input: &DecisionInput<'_>,
        budget: &Budget,
    ) -> Result<Decision, ModelError>;
}

pub trait GroundingModel: DecisionModel {
    fn ground(
        &mut self,
        input: &DecisionInput<'_>,
        crop: &Crop<'_>,
        budget: &Budget,
    ) -> Result<Decision, ModelError>;
}

pub trait PlanningModel: DecisionModel {
    fn next(&mut self, input: &DecisionInput<'_>, budget: &Budget) -> Result<Plan, ModelError>;
}

pub trait AnswerModel: DecisionModel {
    fn answer(&mut self, verified_facts: &str, budget: &Budget) -> Result<String, ModelError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn cancellation_propagates_to_already_issued_budget() {
        let cancellation = Cancellation::default();
        let budget = Budget {
            deadline: Instant::now() + Duration::from_secs(30),
            cancellation: cancellation.clone(),
        };
        assert!(budget.check().is_ok());
        cancellation.stop();
        assert_eq!(budget.check(), Err(ModelError::Canceled));
        let expired = Budget {
            deadline: Instant::now(),
            cancellation: Cancellation::default(),
        };
        assert_eq!(expired.check(), Err(ModelError::Deadline));
    }

    #[test]
    fn crop_requires_an_exact_bounded_rgb_payload() {
        assert!(
            Crop {
                width: 1,
                height: 1,
                rgb: &[0; 3]
            }
            .validate(1)
            .is_ok()
        );
        assert_eq!(
            Crop {
                width: 1,
                height: 1,
                rgb: &[0; 4]
            }
            .validate(1),
            Err(ModelError::InvalidInput)
        );
        assert_eq!(
            Crop {
                width: 2,
                height: 1,
                rgb: &[0; 6]
            }
            .validate(1),
            Err(ModelError::InvalidInput)
        );
    }
}
