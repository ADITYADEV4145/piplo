use crate::{Decision, DecisionInput, ModelError};
use tokenizers::Tokenizer;

pub(super) fn score(
    tokenizer: &Tokenizer,
    input: &DecisionInput<'_>,
    logits: &[f32],
) -> Result<Vec<f32>, ModelError> {
    let mut allowed = Vec::with_capacity(input.candidates.len() + 1);
    for n in 0..=input.candidates.len() {
        let encoded = tokenizer
            .encode(n.to_string(), false)
            .map_err(|_| ModelError::InvalidInput)?;
        let &[id] = encoded.get_ids() else {
            return Err(ModelError::InvalidInput);
        };
        let logit = logits
            .get(id as usize)
            .copied()
            .filter(|n| n.is_finite())
            .ok_or(ModelError::InvalidOutput)?;
        allowed.push(logit);
    }
    log_probabilities(&mut allowed)?;
    Ok(allowed)
}

fn log_probabilities(allowed: &mut [f32]) -> Result<(), ModelError> {
    let max = allowed
        .iter()
        .copied()
        .max_by(f32::total_cmp)
        .ok_or(ModelError::InvalidOutput)?;
    let lse = allowed
        .iter()
        .map(|value| (value - max).exp())
        .sum::<f32>()
        .ln();
    for value in allowed {
        *value = (*value - max) - lse;
    }
    Ok(())
}

pub(super) fn select(
    input: &DecisionInput<'_>,
    scores: &[f32],
    minimum_margin: f32,
) -> Result<Decision, ModelError> {
    if scores.len() != input.candidates.len() + 1
        || scores.len() < 2
        || scores.iter().any(|value| !value.is_finite())
    {
        return Err(ModelError::InvalidOutput);
    }
    let (winner, top) = scores
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .ok_or(ModelError::InvalidOutput)?;
    let second = scores
        .iter()
        .enumerate()
        .filter_map(|(i, &score)| (i != winner).then_some(score))
        .max_by(f32::total_cmp)
        .ok_or(ModelError::InvalidOutput)?;
    Ok(if winner == 0 || top - second <= minimum_margin {
        Decision::Clarify
    } else {
        Decision::Select(input.candidates[winner - 1].id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Candidate, CandidateId};

    #[test]
    fn stable_normalization_and_uncertain_choices() {
        let input = DecisionInput {
            request: "report",
            candidates: &[Candidate {
                id: CandidateId(27),
                observed_label: "December",
            }],
        };
        let mut scores = [3_000.0, 3_004.0];
        log_probabilities(&mut scores).unwrap();
        assert!((scores.iter().map(|x| x.exp()).sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(
            select(&input, &scores, 1.0),
            Ok(Decision::Select(CandidateId(27)))
        );
        assert_eq!(select(&input, &[0.0, 0.0], 0.0), Ok(Decision::Clarify));
        assert_eq!(select(&input, &[0.0, -5.0], 0.0), Ok(Decision::Clarify));
        assert_eq!(
            select(&input, &[f32::NAN, -5.0], 0.0),
            Err(ModelError::InvalidOutput)
        );
    }
}
