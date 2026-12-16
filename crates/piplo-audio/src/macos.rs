use super::{Drain, Input, RING_FRAMES, channel};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{DeviceId, FromSample, InputCallbackInfo, SampleFormat, SizedSample, StreamConfig};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub struct Capture {
    stream: cpal::Stream,
    changed: Arc<AtomicBool>,
    device: DeviceId,
    format: (u32, u16, SampleFormat),
    drain: Drain,
}

impl Capture {
    pub fn start() -> Result<Self, String> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("No default microphone")?;
        let id = device.id().map_err(|e| e.to_string())?;
        let format = device.default_input_config().map_err(|e| e.to_string())?;
        let config = format.config();
        let (input, drain) = channel(RING_FRAMES);
        let changed = Arc::new(AtomicBool::new(false));
        let stream = match format.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &config, input, changed.clone()),
            SampleFormat::F64 => build::<f64>(&device, &config, input, changed.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, input, changed.clone()),
            SampleFormat::I32 => build::<i32>(&device, &config, input, changed.clone()),
            SampleFormat::U16 => build::<u16>(&device, &config, input, changed.clone()),
            _ => return Err("Unsupported microphone sample format".into()),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self {
            stream,
            changed,
            device: id,
            format: (config.sample_rate, config.channels, format.sample_format()),
            drain,
        })
    }

    pub fn drain(&mut self) -> &mut Drain {
        &mut self.drain
    }

    pub fn device_changed(&self) -> bool {
        if self.changed.load(Ordering::Acquire) {
            return true;
        }
        let Some(device) = cpal::default_host().default_input_device() else {
            return true;
        };
        if device.id().ok().as_ref() != Some(&self.device) {
            return true;
        }
        device
            .default_input_config()
            .map(|format| {
                (
                    format.sample_rate(),
                    format.channels(),
                    format.sample_format(),
                )
            })
            .ok()
            != Some(self.format)
    }

    pub fn finish(self) -> Drain {
        let Self { stream, drain, .. } = self;
        drop(stream);
        drain
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut input: Input,
    changed: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    let mut last_callback = None;
    device.build_input_stream(
        config,
        move |data: &[T], info: &InputCallbackInfo| {
            let stamp = info.timestamp();
            let now = Instant::now();
            let first = *last_callback.get_or_insert_with(|| {
                let lag = stamp
                    .callback
                    .duration_since(&stamp.capture)
                    .unwrap_or_default();
                (stamp.capture, now.checked_sub(lag).unwrap_or(now))
            });
            if let Some(offset) = stamp.capture.duration_since(&first.0) {
                input.write(data, channels, rate, first.1 + offset, f32::from_sample_);
            }
        },
        move |_| changed.store(true, Ordering::Release),
        Some(Duration::from_millis(500)),
    )
}
