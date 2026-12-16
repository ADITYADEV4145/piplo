use crate::{Budget, Decision, DecisionInput, ModelError, choices};
use candle_core::{Device, Tensor, quantized::gguf_file};
use candle_transformers::models::quantized_qwen3::ModelWeights;
use std::{fs::File, path::Path};
use tokenizers::Tokenizer;

pub struct QuantizedMetadata {
    weights: ModelWeights,
    tokenizer: Tokenizer,
}

impl QuantizedMetadata {
    pub fn load(weights: &Path, tokenizer: &Path, budget: &Budget) -> Result<Self, ModelError> {
        budget.check()?;
        let tokenizer = Tokenizer::from_file(tokenizer).map_err(unavailable)?;
        let mut file = File::open(weights).map_err(unavailable)?;
        let content = gguf_file::Content::read(&mut file).map_err(unavailable)?;
        let weights =
            ModelWeights::from_gguf(content, &mut file, &Device::Cpu).map_err(unavailable)?;
        budget.check()?;
        Ok(Self { weights, tokenizer })
    }

    pub fn score(
        &self,
        input: &DecisionInput<'_>,
        budget: &Budget,
    ) -> Result<Vec<f32>, ModelError> {
        budget.check()?;
        if input.candidates.is_empty()
            || input.candidates.len() > 8
            || input.request.len() > 256
            || input.candidates.iter().any(|c| c.observed_label.len() > 80)
        {
            return Err(ModelError::InvalidInput);
        }
        let prompt = choices::title_prompt(input, false);
        let encode = |s: &str| {
            self.tokenizer
                .encode(s, false)
                .map(|e| e.get_ids().to_vec())
                .map_err(unavailable)
        };
        let mut ids = encode("<|im_start|>user\n")?;
        let data = encode(&prompt)?;
        if data.iter().any(|&id| id >= 151_643) {
            return Err(ModelError::InvalidInput);
        }
        ids.extend(data);
        ids.extend(encode(
            "<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\nAnswer:",
        )?);
        if ids.len() > 512 {
            return Err(ModelError::InvalidInput);
        }
        let offset = ids.len();
        let mut prefilling = self.weights.clone();
        let first = forward(&mut prefilling, ids, 0)?;
        choices::title_scores(&self.tokenizer, input, budget, |ids, budget| {
            let mut branch = prefilling.clone();
            let mut total = choices::token_log_prob(&first, ids[0])?;
            for (i, pair) in ids.windows(2).enumerate() {
                budget.check()?;
                total += choices::token_log_prob(
                    &forward(&mut branch, vec![pair[0]], offset + i)?,
                    pair[1],
                )?;
            }
            budget.check()?;
            Ok(total)
        })
    }

    pub fn select(
        input: &DecisionInput<'_>,
        scores: &[f32],
        margin: f32,
    ) -> Result<Decision, ModelError> {
        choices::select(input, scores, margin)
    }
}

fn forward(model: &mut ModelWeights, ids: Vec<u32>, offset: usize) -> Result<Vec<f32>, ModelError> {
    let len = ids.len();
    let tokens = Tensor::from_vec(ids, (1, len), &Device::Cpu).map_err(unavailable)?;
    model
        .forward(&tokens, offset)
        .and_then(|x| x.flatten_all())
        .and_then(|x| x.to_vec1::<f32>())
        .map_err(unavailable)
}

fn unavailable(error: impl std::fmt::Display) -> ModelError {
    ModelError::Unavailable(format!("local Qwen3 GGUF: {error}"))
}
