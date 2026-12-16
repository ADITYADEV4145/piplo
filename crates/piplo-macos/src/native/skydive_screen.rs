use block2::RcBlock;
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use objc2::rc::{Retained, autoreleasepool};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSFloatingWindowLevel, NSScreen, NSTextField, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::{
    CGMainDisplayID, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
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
const DELAY: Duration = Duration::from_secs(1);
const TIMEOUT: Duration = Duration::from_secs(4);
static BUSY: AtomicBool = AtomicBool::new(false);

pub(super) struct Frame {
    pub fingerprint: u64,
    pub jpeg: Vec<u8>,
}

type CaptureResult = Result<Frame, &'static str>;

pub(super) struct Screen {
    id: u32,
    request: Option<(Instant, Receiver<CaptureResult>)>,
    next: Instant,
    canceled: Arc<AtomicBool>,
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
            id: CGMainDisplayID(),
            request: None,
            next: Instant::now(),
            canceled: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn refresh(&mut self) {
        self.next = Instant::now();
    }

    pub fn poll(&mut self, now: Instant) -> Option<CaptureResult> {
        if CGMainDisplayID() != self.id || !CGPreflightScreenCaptureAccess() {
            return Some(Err(
                "Display or permission changed. Share the main display again.",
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
            self.next = now + DELAY;
            request(Arc::new(Work {
                id: self.id,
                canceled: self.canceled.clone(),
                sender,
            }));
        }
        None
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

struct Work {
    id: u32,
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
            return work.emit(Err("The consented main display is no longer available."));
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
        let bounds = display.frame();
        let scale = SIDE / bounds.size.width.max(bounds.size.height);
        if !scale.is_finite() || scale <= 0. {
            return work.emit(Err("Invalid display size."));
        }
        let width = (bounds.size.width * scale).round().clamp(1., SIDE) as usize;
        let height = (bounds.size.height * scale).round().clamp(1., SIDE) as usize;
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
                .and_then(|sample| encode(sample, width, height));
            job.emit(result);
        });
        SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&done),
        );
    }
}

fn encode(sample: &CMSampleBuffer, width: usize, height: usize) -> CaptureResult {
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
        || total > 4 * 1024 * 1024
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
    (width, height, &rgb).hash(&mut hash);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 55)
        .encode(&rgb, width as u32, height as u32, ExtendedColorType::Rgb8)
        .map_err(|_| bad)?;
    Ok(Frame {
        fingerprint: hash.finish(),
        jpeg,
    })
}

pub(super) struct Point {
    window: Retained<NSWindow>,
    pub until: Instant,
}

impl Point {
    pub fn show(mtm: MainThreadMarker, x: u16, y: u16, label: &str, now: Instant) -> Option<Self> {
        let screen = NSScreen::screens(mtm).firstObject()?.frame();
        let x = screen.origin.x + screen.size.width * f64::from(x) / 1000.;
        let y = screen.origin.y + screen.size.height * (1. - f64::from(y) / 1000.);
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
        window.setLevel(unsafe { NSFloatingWindowLevel } + 1);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let root = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., width, 48.));
        let anchor = (x - left).clamp(8., width - 8.);
        let center = (y - bottom).clamp(8., 40.);
        let ring =
            NSView::initWithFrame(NSView::alloc(mtm), rect(anchor - 8., center - 8., 16., 16.));
        ring.setWantsLayer(true);
        if let Some(layer) = ring.layer() {
            layer.setBorderWidth(3.);
            layer.setCornerRadius(8.);
            layer.setBorderColor(Some(&NSColor::systemYellowColor().CGColor()));
        }
        root.addSubview(&ring);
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
        window.orderFrontRegardless();
        Some(Self {
            window,
            until: now + Duration::from_secs(4),
        })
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
