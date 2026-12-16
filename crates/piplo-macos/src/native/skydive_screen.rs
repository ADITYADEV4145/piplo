use crate::skydive_policy::DisplayBounds;
use block2::RcBlock;
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use objc2::rc::{Retained, autoreleasepool};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSFloatingWindowLevel, NSScreen, NSTextField, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::{
    CGDisplayBounds, CGEvent, CGGetDisplaysWithPoint, CGMainDisplayID,
    CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetDataSize,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferIsPlanar, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSArray, NSError, NSPoint, NSRect, NSSize, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    time::{Duration, Instant},
};

const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
const SIDE: f64 = 896.;
const TASK_SIDE: f64 = 1600.;
const TIMEOUT: Duration = Duration::from_secs(4);
static BUSY: AtomicBool = AtomicBool::new(false);

pub(super) struct Frame {
    pub fingerprint: u64,
    pub jpeg: Vec<u8>,
    pub display: u32,
    pub bounds: DisplayBounds,
    pub dimensions: (u32, u32),
}

type CaptureResult = Result<Frame, &'static str>;

pub(super) struct Screen {
    request: Option<(Instant, Receiver<CaptureResult>)>,
    next: Instant,
    canceled: Arc<AtomicBool>,
    task: bool,
}

impl Screen {
    pub fn start() -> Result<Self, &'static str> {
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
            return Err(
                "Allow Piplo or Terminal in Privacy & Security → Screen Recording, then press Share display again.",
            );
        }
        Ok(Self {
            request: None,
            next: Instant::now(),
            canceled: Arc::new(AtomicBool::new(false)),
            task: false,
        })
    }

    pub fn for_task() -> Result<Self, &'static str> {
        let mut screen = Self::start()?;
        screen.task = true;
        Ok(screen)
    }

    pub fn refresh(&mut self) {
        self.next = Instant::now();
    }

    pub fn poll(&mut self, now: Instant, interval: Duration) -> Option<CaptureResult> {
        if !CGPreflightScreenCaptureAccess() {
            return Some(Err(
                "Screen Recording permission changed. Share the display again.",
            ));
        }
        if let Some((deadline, receiver)) = &self.request {
            match receiver.try_recv() {
                Ok(result) => {
                    self.request = None;
                    return Some(result);
                }
                Err(TryRecvError::Empty) if now < *deadline => return None,
                _ => return Some(Err("Main-display capture timed out or failed.")),
            }
        }
        if now >= self.next && !BUSY.swap(true, Ordering::AcqRel) {
            let (sender, receiver) = mpsc::sync_channel(1);
            self.request = Some((now + TIMEOUT, receiver));
            self.next = now + interval;
            request(Arc::new(Work {
                id: cursor_display(),
                task: self.task,
                canceled: self.canceled.clone(),
                sender,
            }));
        }
        None
    }
}

fn cursor_display() -> u32 {
    let mut id = 0;
    let mut count = 0;
    // SAFETY: Both outputs point to writable storage; at most one display is requested.
    let status = unsafe {
        CGGetDisplaysWithPoint(
            CGEvent::location(CGEvent::new(None).as_deref()),
            1,
            &mut id,
            &mut count,
        )
    };
    if status.0 == 0 && count == 1 {
        id
    } else {
        CGMainDisplayID()
    }
}

pub(super) fn display_bounds(id: u32) -> DisplayBounds {
    let rect = CGDisplayBounds(id);
    DisplayBounds {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

struct Work {
    id: u32,
    task: bool,
    canceled: Arc<AtomicBool>,
    sender: SyncSender<CaptureResult>,
}

impl Drop for Work {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

impl Work {
    fn emit(&self, result: CaptureResult) {
        if !self.canceled.load(Ordering::Acquire) {
            let _ = self.sender.try_send(result);
        }
    }
}

fn request(work: Arc<Work>) {
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            autoreleasepool(|_| {
                if work.canceled.load(Ordering::Acquire) {
                    return;
                }
                // SAFETY: The content is borrowed only inside its completion callback.
                let Some(content) = (unsafe { content.as_ref() }).filter(|_| error.is_null())
                else {
                    return work.emit(Err("Screen Recording unavailable; check System Settings."));
                };
                capture(content, &work);
            });
        },
    );
    // SAFETY: ScreenCaptureKit copies the thread-safe block.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, true, &block)
    };
}

fn capture(content: &SCShareableContent, work: &Arc<Work>) {
    // SAFETY: Retain the display and application lists from this live callback.
    unsafe {
        let Some(display) = content
            .displays()
            .iter()
            .find(|display| display.displayID() == work.id)
        else {
            return work.emit(Err("The selected display is no longer available."));
        };
        let excluded: Vec<_> = content
            .applications()
            .iter()
            .filter(|app| app.processID() == std::process::id() as i32)
            .collect();
        let filter = SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::from_retained_slice(&excluded),
            &NSArray::new(),
        );
        let bounds = display_bounds(work.id);
        let scale = if work.task {
            f64::from(filter.pointPixelScale()).min(TASK_SIDE / bounds.width.max(bounds.height))
        } else {
            SIDE / bounds.width.max(bounds.height)
        };
        if !scale.is_finite() || scale <= 0. {
            return work.emit(Err("Invalid display size."));
        }
        let width = (bounds.width * scale).round() as usize;
        let height = (bounds.height * scale).round() as usize;
        if width == 0 || height == 0 || width.saturating_mul(height) > 36_000_000 {
            return work.emit(Err("Display resolution exceeds the screenshot budget."));
        }
        let config = SCStreamConfiguration::new();
        config.setWidth(width);
        config.setHeight(height);
        config.setPixelFormat(BGRA);
        config.setShowsCursor(false);
        config.setCapturesAudio(false);
        let job = Arc::clone(work);
        let done = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
            if job.canceled.load(Ordering::Acquire) {
                return;
            }
            let result = sample
                .as_ref()
                .filter(|_| error.is_null())
                .ok_or("The main display returned no frame.")
                .and_then(|sample| encode(sample, width, height, job.id, bounds, job.task));
            job.emit(result);
        });
        SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&done),
        );
    }
}

fn encode(
    sample: &CMSampleBuffer,
    width: usize,
    height: usize,
    display: u32,
    bounds: DisplayBounds,
    task: bool,
) -> CaptureResult {
    let bad = "Unsupported or protected screen frame.";
    // SAFETY: The sample remains live for the entire callback and no native pointer escapes.
    let image = unsafe { sample.image_buffer() }.ok_or(bad)?;
    let row = CVPixelBufferGetBytesPerRow(&image);
    let total = row.checked_mul(height).ok_or(bad)?;
    if CVPixelBufferGetPixelFormatType(&image) != BGRA
        || CVPixelBufferIsPlanar(&image)
        || CVPixelBufferGetWidth(&image) != width
        || CVPixelBufferGetHeight(&image) != height
        || row < width * 4
        || total > CVPixelBufferGetDataSize(&image)
        || total > 160 * 1024 * 1024
    {
        return Err(bad);
    }
    let flags = CVPixelBufferLockFlags::ReadOnly;
    let mut rgb = Vec::with_capacity(width * height * 3);
    // SAFETY: Pair one read lock with one unlock; copy only validated content rows.
    unsafe {
        if CVPixelBufferLockBaseAddress(&image, flags) != 0 {
            return Err(bad);
        }
        let ptr = CVPixelBufferGetBaseAddress(&image).cast::<u8>();
        if !ptr.is_null() {
            for line in std::slice::from_raw_parts(ptr, total).chunks_exact(row) {
                for pixel in line[..width * 4].chunks_exact(4) {
                    rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
                }
            }
        }
        CVPixelBufferUnlockBaseAddress(&image, flags);
    }
    if rgb.is_empty() || !rgb.iter().any(|&value| value != 0) {
        return Err(bad);
    }
    let mut hash = DefaultHasher::new();
    (
        display,
        bounds.x.to_bits(),
        bounds.y.to_bits(),
        bounds.width.to_bits(),
        bounds.height.to_bits(),
        width,
        height,
        &rgb,
    )
        .hash(&mut hash);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, if task { 75 } else { 55 })
        .encode(&rgb, width as u32, height as u32, ExtendedColorType::Rgb8)
        .map_err(|_| bad)?;
    Ok(Frame {
        fingerprint: hash.finish(),
        jpeg,
        display,
        bounds,
        dimensions: (width as u32, height as u32),
    })
}

pub(super) struct Point {
    window: Retained<NSWindow>,
    pub until: Instant,
    motion: Option<(Instant, NSRect, NSRect)>,
    ripple: Option<Retained<NSView>>,
    anchor: (f64, f64),
    main_height: f64,
    started: Instant,
}

impl Point {
    pub fn show(
        mtm: MainThreadMarker,
        (x, y): (f64, f64),
        label: &str,
        from: Option<(f64, f64)>,
        ring: bool,
        now: Instant,
    ) -> Option<Self> {
        let main = NSScreen::screens(mtm).firstObject()?.frame();
        let y = main.size.height - y;
        let screen = NSScreen::screens(mtm)
            .iter()
            .map(|screen| screen.frame())
            .find(|frame| {
                x >= frame.origin.x
                    && x < frame.origin.x + frame.size.width
                    && y > frame.origin.y
                    && y <= frame.origin.y + frame.size.height
            })?;
        let width = 240.;
        let left = x.clamp(
            screen.origin.x,
            (screen.origin.x + screen.size.width - width).max(screen.origin.x),
        );
        let bottom = (y - 23.).clamp(
            screen.origin.y,
            (screen.origin.y + screen.size.height - 48.).max(screen.origin.y),
        );
        // SAFETY: Create the overlay on AppKit's main thread and keep it retained until order-out.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(left, bottom, width, 48.),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setIgnoresMouseEvents(true);
        window.setLevel(NSFloatingWindowLevel + 1);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let root = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., width, 48.));
        let anchor = (x - left).clamp(8., width - 8.);
        let center = (y - bottom).clamp(8., 40.);
        let marker = NSTextField::labelWithString(&NSString::from_str("◆"), mtm);
        marker.setFrame(rect(anchor - 7., center - 8., 18., 17.));
        marker.setTextColor(Some(&NSColor::systemTealColor()));
        let pulse = ring.then(|| {
            let pulse =
                NSView::initWithFrame(NSView::alloc(mtm), rect(anchor - 8., center - 8., 16., 16.));
            pulse.setWantsLayer(true);
            if let Some(layer) = pulse.layer() {
                layer.setBorderWidth(2.);
                layer.setBorderColor(Some(&NSColor::systemTealColor().CGColor()));
            }
            pulse.setAlphaValue(0.);
            root.addSubview(&pulse);
            pulse
        });
        root.addSubview(&marker);
        let tip = NSTextField::labelWithString(&NSString::from_str(label), mtm);
        tip.setFrame(rect(
            4.,
            if center > 24. { 0. } else { 27. },
            width - 8.,
            20.,
        ));
        tip.setDrawsBackground(true);
        tip.setBackgroundColor(Some(&NSColor::blackColor()));
        tip.setTextColor(Some(&NSColor::whiteColor()));
        root.addSubview(&tip);
        window.setContentView(Some(&root));
        let motion = from.map(|(start_x, start_y)| {
            let from = rect(
                start_x - anchor,
                main.size.height - start_y - center,
                width,
                48.,
            );
            let to = rect(left, bottom, width, 48.);
            window.setFrame_display(from, true);
            (now, from, to)
        });
        window.orderFrontRegardless();
        Some(Self {
            window,
            until: now + Duration::from_secs(4),
            motion,
            ripple: pulse,
            anchor: (anchor, center),
            main_height: main.size.height,
            started: now,
        })
    }

    pub fn position(&self) -> (f64, f64) {
        let frame = self.window.frame();
        (
            frame.origin.x + self.anchor.0,
            self.main_height - (frame.origin.y + self.anchor.1),
        )
    }

    pub fn tick(&mut self, now: Instant) {
        const GLIDE: f64 = 0.19;
        if let Some((start, from, to)) = self.motion {
            let portion = (now.duration_since(start).as_secs_f64() / GLIDE).min(1.);
            let t = 1. - (1. - portion).powi(3);
            let mix = |a, b| a + (b - a) * t;
            self.window.setFrame_display(
                rect(
                    mix(from.origin.x, to.origin.x),
                    mix(from.origin.y, to.origin.y),
                    to.size.width,
                    to.size.height,
                ),
                true,
            );
            if portion >= 1. {
                self.motion = None;
            }
        }
        if let Some(ripple) = &self.ripple {
            let progress = (now.duration_since(self.started).as_secs_f64() - GLIDE) / 0.32;
            if (0. ..1.).contains(&progress) {
                let radius = 7. + 14. * progress;
                ripple.setFrame(rect(
                    self.anchor.0 - radius,
                    self.anchor.1 - radius,
                    radius * 2.,
                    radius * 2.,
                ));
                if let Some(layer) = ripple.layer() {
                    layer.setCornerRadius(radius);
                }
                ripple.setAlphaValue(1. - progress);
            } else if progress >= 1. {
                ripple.setAlphaValue(0.);
                self.ripple = None;
            }
        }
    }
}

impl Drop for Point {
    fn drop(&mut self) {
        self.window.orderOut(None);
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
