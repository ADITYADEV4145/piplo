use block2::RcBlock;
use objc2::rc::autoreleasepool;
use objc2::runtime::NSObjectProtocol;
use objc2::{AnyThread, sel};
use objc2_app_kit::NSRunningApplication;
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetDataSize,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferIsPlanar, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use piplo_perception::{
    Rect, Scope,
    capture::{CropBuffer, CropResult, MAX_FRAME_BYTES, Provenance},
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_PIXELS: f64 = 1440.;
const BURST: u8 = 3;
const DEADLINE: Duration = Duration::from_secs(3);
const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Region {
    pub scope: Scope,
    pub window: Rect,
    pub area: Rect,
}

#[derive(Default)]
struct Data {
    crop: CropBuffer,
    latest: Option<Result<CropResult, &'static str>>,
    peak_bytes: usize,
}

pub(super) struct Burst {
    pub region: Region,
    canceled: Arc<AtomicBool>,
    data: Arc<Mutex<Data>>,
    remaining: u8,
    deadline: Instant,
    changed: u8,
    unchanged: u8,
}

impl Burst {
    pub fn start(region: Region) -> Result<Self, &'static str> {
        // Child-window exclusion was added in 14.2. Do not substitute a wider filter.
        let config = unsafe { SCStreamConfiguration::new() };
        if !config.respondsToSelector(sel!(setIncludeChildWindows:)) {
            return Err("Window-only capture requires macOS 14.2+; AX Guide still works");
        }
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
            return Err("Allow Screen Recording in System Settings, then retry capture");
        }
        let mut burst = Self {
            region,
            canceled: Arc::new(AtomicBool::new(false)),
            data: Arc::new(Mutex::new(Data::default())),
            remaining: BURST,
            deadline: Instant::now() + DEADLINE,
            changed: 0,
            unchanged: 0,
        };
        if !burst.request() {
            return Err("Previous capture is still finishing; retry shortly");
        }
        Ok(burst)
    }

    pub fn poll(&mut self) -> Option<String> {
        if Instant::now() >= self.deadline {
            return Some("Region capture timed out; check permission and window visibility".into());
        }
        let (result, peak) = {
            let mut data = self.data.try_lock().ok()?;
            (data.latest.take(), data.peak_bytes)
        };
        if let Some(result) = result {
            match result {
                Ok(CropResult::Changed(_)) => self.changed += 1,
                Ok(CropResult::Unchanged(_)) => self.unchanged += 1,
                Ok(CropResult::EmptyOrProtected) => {
                    return Some("Region empty or protected; use AX Guide".into());
                }
                Err(message) => return Some(message.into()),
            }
        }
        if self.changed + self.unchanged == BURST {
            return Some(format!(
                "Capture: {} changed, {} unchanged · peak {} crop bytes",
                self.changed, self.unchanged, peak
            ));
        }
        if result.is_some() || self.changed + self.unchanged + self.remaining == BURST {
            self.request();
        }
        None
    }

    fn request(&mut self) -> bool {
        if self.remaining == 0 || BUSY.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.remaining -= 1;
        let request = Arc::new(Request {
            canceled: self.canceled.clone(),
            data: self.data.clone(),
            region: self.region,
            deadline: self.deadline,
        });
        let completion = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                autoreleasepool(|_| {
                    if !request.current() {
                        return;
                    }
                    // SAFETY: Framework callback arguments live until this synchronous block returns.
                    let Some(content) = (unsafe { content.as_ref() }).filter(|_| error.is_null())
                    else {
                        return request.publish(Err(
                            "Shareable windows unavailable; check Screen Recording permission",
                        ));
                    };
                    request.capture(content);
                });
            },
        );
        // SAFETY: ScreenCaptureKit copies its completion handler; no Swift/ObjC objects escape it.
        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, true, &completion);
        }
        true
    }
}

impl Drop for Burst {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

struct Request {
    canceled: Arc<AtomicBool>,
    data: Arc<Mutex<Data>>,
    region: Region,
    deadline: Instant,
}

impl Drop for Request {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

impl Request {
    fn current(&self) -> bool {
        !self.canceled.load(Ordering::Acquire) && Instant::now() < self.deadline
    }

    fn publish(&self, result: Result<CropResult, &'static str>) {
        if self.current()
            && let Ok(mut data) = self.data.lock()
        {
            data.latest = Some(result);
        }
    }

    fn capture(self: &Arc<Self>, content: &SCShareableContent) {
        let target = self.region.scope.window;
        let same_process =
            NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid)
                .and_then(|app| app.launchDate())
                .is_some_and(|date| {
                    date.timeIntervalSince1970().to_bits() == target.process_started
                });
        if !same_process || !CGPreflightScreenCaptureAccess() {
            return self.publish(Err(
                "Capture scope or permission changed; retry on the intended window",
            ));
        }
        // SAFETY: Metadata returned by the shareable content remains valid while retained.
        let windows = unsafe { content.windows() };
        let candidate = (0..windows.count())
            .map(|index| windows.objectAtIndex(index))
            .find(|window| unsafe {
                window.windowID() == target.id
                    && window
                        .owningApplication()
                        .is_some_and(|app| app.processID() == target.pid)
            });
        let Some(candidate) = candidate else {
            return self.publish(Err("Selected window is unavailable or not shareable"));
        };
        let bounds = unsafe { candidate.frame() };
        let window = self.region.window;
        if [
            (bounds.origin.x, window.x),
            (bounds.origin.y, window.y),
            (bounds.size.width, window.width),
            (bounds.size.height, window.height),
        ]
        .into_iter()
        .any(|(a, b)| !a.is_finite() || (a - b).abs() > 0.5)
        {
            return self.publish(Err(
                "Selected window moved; wait for a fresh outline and retry",
            ));
        }
        // SAFETY: This filter takes only the validated window; never a display or an application.
        let filter = unsafe {
            SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &candidate)
        };
        let scale = f64::from(unsafe { filter.pointPixelScale() })
            .min(MAX_PIXELS / window.width.max(window.height));
        if !scale.is_finite() || scale <= 0. {
            return self.publish(Err("Capture scale unavailable for the selected window"));
        }
        let width = (window.width * scale).round().clamp(1., MAX_PIXELS) as usize;
        let height = (window.height * scale).round().clamp(1., MAX_PIXELS) as usize;
        // SAFETY: Bounded SDR BGRA configuration; child-window selector checked before dispatch.
        let config = unsafe {
            let config = SCStreamConfiguration::new();
            config.setWidth(width);
            config.setHeight(height);
            config.setPixelFormat(BGRA);
            config.setIgnoreShadowsSingleWindow(true);
            config.setIgnoreGlobalClipSingleWindow(true);
            config.setIncludeChildWindows(false);
            config.setShowsCursor(false);
            config.setCapturesAudio(false);
            config
        };
        let request = self.clone();
        let completion = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
            if !request.current() {
                return;
            }
            // SAFETY: These callback pointers are scoped to this block; the buffer does not escape.
            let Some(sample) = (unsafe { sample.as_ref() }).filter(|_| error.is_null()) else {
                return request.publish(Err(
                    "ScreenCaptureKit returned no frame; window may be protected",
                ));
            };
            request.process(sample, width, height);
        });
        if self.current() {
            // SAFETY: The framework copies completion and retains the filter and configuration.
            unsafe {
                SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
                    &filter,
                    &config,
                    Some(&completion),
                );
            }
        }
    }

    fn process(&self, sample: &CMSampleBuffer, width: usize, height: usize) {
        // SAFETY: Read-only image extraction from the retained, live callback sample.
        let Some(image) = (unsafe { sample.image_buffer() }) else {
            return self.publish(Err("No image in window frame; use AX Guide"));
        };
        let unavailable = "Unsupported or oversized capture frame; use AX Guide";
        let stride = CVPixelBufferGetBytesPerRow(&image);
        let Some(bytes) = stride.checked_mul(height) else {
            return self.publish(Err(unavailable));
        };
        if CVPixelBufferGetPixelFormatType(&image) != BGRA
            || CVPixelBufferIsPlanar(&image)
            || CVPixelBufferGetWidth(&image) != width
            || CVPixelBufferGetHeight(&image) != height
            || bytes > MAX_FRAME_BYTES
            || bytes > CVPixelBufferGetDataSize(&image)
        {
            return self.publish(Err(unavailable));
        }
        let flags = CVPixelBufferLockFlags::ReadOnly;
        // SAFETY: Match the successful lock with one unlock and never retain a borrowed byte view.
        unsafe {
            if CVPixelBufferLockBaseAddress(&image, flags) != 0 {
                return self.publish(Err("Window frame could not be read"));
            }
            let base = CVPixelBufferGetBaseAddress(&image).cast::<u8>();
            if !base.is_null()
                && self.current()
                && let Ok(mut data) = self.data.lock()
            {
                let pixels = std::slice::from_raw_parts(base, bytes);
                let mapping = Provenance {
                    window_points: self.region.window,
                    width_pixels: width,
                    height_pixels: height,
                };
                let result = data
                    .crop
                    .observe(mapping, self.region.area, stride, pixels)
                    .ok_or(unavailable);
                data.peak_bytes = data.peak_bytes.max(data.crop.queued_bytes());
                data.latest = Some(result);
            }
            CVPixelBufferUnlockBaseAddress(&image, flags);
        }
    }
}
