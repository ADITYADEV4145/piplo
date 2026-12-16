use crate::{
    Budget, Capabilities, Crop, Decision, DecisionInput, DecisionModel, GroundingModel, Modality,
    ModelError, choices,
    store::{QWEN, Store},
};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::qwen3_vl::{Config, Qwen3VLModel};
use std::{collections::HashMap, fs, path::Path};
use tokenizers::Tokenizer;

const MAX_EDGE: u16 = 512;
const MAX_INPUT: usize = 1024;
const MAX_TOKENS: usize = 1024;
const CAPABILITIES: Capabilities = Capabilities {
    modalities: &[Modality::Text, Modality::Rgb],
    max_input_bytes: MAX_INPUT,
    max_image_edge: MAX_EDGE,
    estimated_peak_bytes: 12 * 1024 * 1024 * 1024,
    provenance: "Qwen/Qwen3-VL-2B-Instruct@89644892e4d85e24eaac8bacfd4f463576704203 / Candle 0.11.1 experimental unquantized BF16",
};

pub struct ExperimentalQwen {
    config: Config,
    tokenizer: Tokenizer,
    weights: HashMap<String, Tensor>,
    device: Device,
    dtype: DType,
    probe_diagnostics: bool,
}

impl ExperimentalQwen {
    pub fn load(
        root: &Path,
        memory_budget: u64,
        budget: &Budget,
        mut progress: impl FnMut(&str),
    ) -> Result<Self, ModelError> {
        budget.check()?;
        if memory_budget < CAPABILITIES.estimated_peak_bytes {
            return Err(ModelError::Unavailable(
                "Experimental Qwen needs a 12 GiB memory budget; use deterministic mode instead"
                    .into(),
            ));
        }
        progress("Verifying locally installed model (4.26 GB)");
        let dir = Store::new(root, QWEN).active().map_err(unavailable)?;
        budget.check()?;
        let mut config: Config =
            serde_json::from_slice(&fs::read(dir.join("config.json")).map_err(unavailable)?)
                .map_err(unavailable)?;
        config.text_config.max_position_embeddings = MAX_TOKENS;
        let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(unavailable)?;
        let device = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Device::new_metal(0).map_err(unavailable)?
        } else {
            Device::Cpu
        };
        progress("Loading verified BF16 weights");
        let mut weights = candle_core::safetensors::load(dir.join("model.safetensors"), &device)
            .map_err(unavailable)?;
        let dtype = if device.is_cpu() {
            DType::F32
        } else {
            DType::BF16
        };
        if device.is_cpu() {
            for tensor in weights.values_mut() {
                budget.check()?;
                *tensor = tensor.to_dtype(dtype).map_err(unavailable)?;
            }
        }
        budget.check()?;
        progress("Weights loaded");
        Ok(Self {
            config,
            tokenizer,
            weights,
            device,
            dtype,
            probe_diagnostics: false,
        })
    }

    pub fn enable_probe_diagnostics(&mut self) {
        self.probe_diagnostics = true;
    }

    fn generate(
        &self,
        input: &DecisionInput<'_>,
        crop: Option<&Crop<'_>>,
        budget: &Budget,
    ) -> Result<Decision, ModelError> {
        budget.check()?;
        if input.candidates.is_empty()
            || input.candidates.len() > 8
            || input.request.len()
                + input
                    .candidates
                    .iter()
                    .map(|c| c.observed_label.len())
                    .sum::<usize>()
                > MAX_INPUT
        {
            return Err(ModelError::InvalidInput);
        }
        let prompt = choices::title_prompt(input, crop.is_some());
        let tokenize = |text: &str| {
            self.tokenizer
                .encode(text, false)
                .map(|enc| enc.get_ids().to_vec())
                .map_err(unavailable)
        };
        let special = |text: &str| {
            self.tokenizer
                .token_to_id(text)
                .ok_or(ModelError::InvalidInput)
        };
        let mut ids = vec![special("<|im_start|>")?];
        ids.extend(tokenize("user\n")?);
        let mut spans = Vec::new();
        let mut pixels = None;
        let mut grid = None;
        if let Some(crop) = crop {
            let (patches, h, w) = patches(crop)?;
            let count = h * w;
            pixels =
                Some(Tensor::from_vec(patches, (count, 1536), &self.device).map_err(unavailable)?);
            grid = Some(
                Tensor::new(&[[1u32, h as u32, w as u32]], &self.device).map_err(unavailable)?,
            );
            ids.push(self.config.vision_start_token_id);
            let start = ids.len();
            ids.resize(start + count / 4, self.config.image_token_id);
            spans.push((start, ids.len()));
            ids.push(self.config.vision_end_token_id);
            ids.extend(tokenize("\n")?);
        }
        let text_ids = tokenize(&prompt)?;
        if text_ids.iter().any(|&id| id >= 151_643) {
            return Err(ModelError::InvalidInput);
        }
        ids.extend(text_ids);
        ids.push(special("<|im_end|>")?);
        ids.extend(tokenize("\n")?);
        ids.push(special("<|im_start|>")?);
        ids.extend(tokenize("assistant\nAnswer:")?);
        if ids.len() + 80 > MAX_TOKENS {
            return Err(ModelError::InvalidInput);
        }
        budget.check()?;
        let forward = |sequence: Vec<u32>| {
            budget.check()?;
            let model = Qwen3VLModel::new(
                &self.config,
                VarBuilder::from_tensors(self.weights.clone(), self.dtype, &self.device),
            )
            .map_err(unavailable)?;
            let len = sequence.len();
            let tokens = Tensor::from_vec(sequence, (1, len), &self.device).map_err(unavailable)?;
            model
                .forward(
                    &tokens,
                    pixels.clone(),
                    None,
                    grid.clone(),
                    None,
                    vec![len],
                    vec![spans.clone()],
                    vec![vec![]],
                    &[0],
                )
                .and_then(|logits| logits.to_dtype(DType::F32))
                .and_then(|logits| logits.flatten_all())
                .and_then(|logits| logits.to_vec1::<f32>())
                .map_err(unavailable)
        };
        let logits = forward(ids.clone())?;
        let scores = choices::title_scores(&self.tokenizer, input, budget, |title, budget| {
            let mut total = choices::token_log_prob(&logits, title[0])?;
            let mut prefix = ids.clone();
            for pair in title.windows(2) {
                prefix.push(pair[0]);
                total += choices::token_log_prob(&forward(prefix.clone())?, pair[1])?;
            }
            budget.check()?;
            Ok(total)
        })?;
        if self.probe_diagnostics {
            let (token, value) = logits
                .iter()
                .enumerate()
                .filter(|(_, v)| v.is_finite())
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .ok_or(ModelError::InvalidOutput)?;
            let decoded = self
                .tokenizer
                .decode(&[token as u32], false)
                .map_err(unavailable)?;
            let second = logits
                .iter()
                .enumerate()
                .filter(|(i, v)| *i != token && v.is_finite())
                .map(|(_, v)| *v)
                .max_by(f32::total_cmp)
                .ok_or(ModelError::InvalidOutput)?;
            eprintln!(
                "raw_next_token={token} decoded={decoded:?} top_margin={:.3}",
                value - second
            );
            eprintln!("title_mean_log_probs={scores:?}");
        }
        choices::select(input, &scores, 0.0)
    }
}

impl DecisionModel for ExperimentalQwen {
    fn capabilities(&self) -> Capabilities {
        CAPABILITIES
    }
    fn decide(
        &mut self,
        input: &DecisionInput<'_>,
        budget: &Budget,
    ) -> Result<Decision, ModelError> {
        self.generate(input, None, budget)
    }
}

impl GroundingModel for ExperimentalQwen {
    fn ground(
        &mut self,
        input: &DecisionInput<'_>,
        crop: &Crop<'_>,
        budget: &Budget,
    ) -> Result<Decision, ModelError> {
        self.generate(input, Some(crop), budget)
    }
}

fn unavailable(error: impl std::fmt::Display) -> ModelError {
    ModelError::Unavailable(format!("local Qwen experiment: {error}"))
}

fn patches(crop: &Crop<'_>) -> Result<(Vec<f32>, usize, usize), ModelError> {
    crop.validate(MAX_EDGE)?;
    let (width, height) = (usize::from(crop.width), usize::from(crop.height));
    if width % 32 != 0 || height % 32 != 0 || width * height < 65_536 {
        return Err(ModelError::InvalidInput);
    }
    let mut data = Vec::with_capacity(width * height * 6);
    for block_y in (0..height).step_by(32) {
        for block_x in (0..width).step_by(32) {
            for patch_y in [block_y, block_y + 16] {
                for patch_x in [block_x, block_x + 16] {
                    for channel in 0..3 {
                        for _ in 0..2 {
                            for y in patch_y..patch_y + 16 {
                                for x in patch_x..patch_x + 16 {
                                    data.push(
                                        f32::from(crop.rgb[(y * width + x) * 3 + channel]) / 127.5
                                            - 1.0,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Ok((data, height / 16, width / 16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_order_is_merged_spatially_and_repeats_single_frame_per_channel() {
        let mut rgb = vec![0; 256 * 256 * 3];
        rgb[0] = 255;
        rgb[16 * 3 + 1] = 255;
        let (values, h, w) = patches(&Crop {
            width: 256,
            height: 256,
            rgb: &rgb,
        })
        .unwrap();
        assert_eq!((h, w, values.len()), (16, 16, 256 * 1536));
        assert_eq!(
            (values[0], values[256], values[512], values[1536 + 512]),
            (1.0, 1.0, -1.0, 1.0)
        );
    }
}
