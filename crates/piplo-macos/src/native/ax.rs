use objc2_application_services::{
    AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXObserver, AXUIElement, AXValue,
    AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFNumberType, CFRange, CFRetained, CFRunLoop,
    CFString, CFType, CGPoint, CGSize, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowLayer,
    kCGWindowNumber, kCGWindowOwnerPID,
};
use piplo_perception::{
    Element, MAX_ELEMENTS, MAX_LABEL_BYTES, Observation, Rect, Role, Scope, Source, Window,
};
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_DEPTH: usize = 9;
const BUDGET: Duration = Duration::from_millis(200);
const FALLBACK: Duration = Duration::from_millis(400);
const STEP: Duration = Duration::from_millis(40);
const MIN_INTERVAL: Duration = Duration::from_millis(75);
static READER_BUSY: AtomicBool = AtomicBool::new(false);
pub(super) type Reply = Result<Option<Observation>, &'static str>;

#[derive(Clone, Copy)]
pub(super) struct Selection {
    pub pid: i32,
    pub started: u64,
    pub generation: u64,
}

pub(super) struct Reader {
    canceled: Arc<AtomicBool>,
    reply: Arc<Mutex<Option<Reply>>>,
}

impl Reader {
    pub(super) fn start(selection: Selection) -> std::io::Result<Self> {
        if READER_BUSY.swap(true, Ordering::AcqRel) {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let canceled = Arc::new(AtomicBool::new(false));
        let reply = Arc::new(Mutex::new(None));
        let (worker_cancel, worker_reply) = (canceled.clone(), reply.clone());
        let lease = WorkerLease;
        thread::Builder::new()
            .name("piplo-ax".into())
            .spawn(move || {
                let _lease = lease;
                read(selection, &worker_cancel, &worker_reply);
            })?;
        Ok(Self { canceled, reply })
    }

    pub(super) fn take(&self) -> Option<Reply> {
        self.reply.try_lock().ok()?.take()
    }
}

struct WorkerLease;

impl Drop for WorkerLease {
    fn drop(&mut self) {
        READER_BUSY.store(false, Ordering::Release);
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Relaxed);
    }
}

pub(super) fn trusted(prompt: bool) -> bool {
    // SAFETY: The optional dictionary uses the documented AX prompt flag.
    unsafe {
        if !prompt || AXIsProcessTrusted() {
            return AXIsProcessTrusted();
        }
        let key = CFString::from_str("AXTrustedCheckOptionPrompt");
        let options = CFDictionary::from_slices(&[&*key], &[CFBoolean::new(true)]);
        AXIsProcessTrustedWithOptions(Some(options.as_opaque()))
    }
}

pub(super) struct ChangeWatch(Arc<AtomicBool>);

impl ChangeWatch {
    pub(super) fn start(window: Window, wake: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let canceled = Arc::new(AtomicBool::new(false));
        let worker_canceled = Arc::clone(&canceled);
        thread::Builder::new()
            .name("piplo-fixture-ax-notifications".into())
            .spawn(move || watch_changes(window, &worker_canceled, wake))?;
        Ok(Self(canceled))
    }
}

impl Drop for ChangeWatch {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn watch_changes(window: Window, canceled: &AtomicBool, wake: impl Fn()) {
    if !trusted(false) {
        return;
    }
    // SAFETY: This observer only attaches to the current process's own fixture.
    let app = unsafe { AXUIElement::new_application(window.pid) };
    // SAFETY: Bound IPC to the same short timeout as the Guide worker.
    if unsafe { app.set_messaging_timeout(0.035) } != AXError::Success {
        return;
    }
    let Some(target) =
        attribute(&app, "AXFocusedWindow").and_then(|v| v.downcast::<AXUIElement>().ok())
    else {
        return;
    };
    if bounds(&target).and_then(|bounds| window_id(window.pid, bounds)) != Some(window.id) {
        return;
    }
    let dirty = Cell::new(false);
    let Some(observer) = attach(window.pid, &app, &target, &dirty) else {
        return;
    };
    while !canceled.load(Ordering::Acquire) {
        // SAFETY: This named mode is immutable and valid for the life of the process.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, STEP.as_secs_f64(), false);
        if dirty.replace(false) && !canceled.load(Ordering::Acquire) {
            if !trusted(false) {
                break;
            }
            wake();
        }
    }
    drop(observer);
}

pub(super) fn press_fixture(
    window: Window,
    identifier: String,
    acknowledged: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    thread::Builder::new()
        .name("piplo-fixture-ax-press".into())
        .spawn(move || perform_fixture_press(window, &identifier, acknowledged))?;
    Ok(())
}

fn perform_fixture_press(window: Window, identifier: &str, acknowledged: impl FnOnce()) {
    if !trusted(false) || i32::try_from(std::process::id()) != Ok(window.pid) {
        return;
    }
    let deadline = Instant::now() + BUDGET;
    // SAFETY: The fixed PID above is this process, never a caller-selected application.
    let app = unsafe { AXUIElement::new_application(window.pid) };
    // SAFETY: Bound every request before issuing AX IPC.
    if unsafe { app.set_messaging_timeout(0.035) } != AXError::Success {
        return;
    }
    let Some(windows) = indexed_attribute(&app, "AXWindows", 2) else {
        return;
    };
    if windows.len() != 1 {
        return;
    }
    let Some(target) = windows
        .iter()
        .next()
        .and_then(|item| item.downcast::<AXUIElement>().ok())
    else {
        return;
    };
    if bounds(&target).and_then(|b| window_id(window.pid, b)) != Some(window.id) {
        return;
    }
    let Some(controls) = children(&target, 32) else {
        return;
    };
    if controls.len() >= 32 {
        return;
    }
    let mut selected = None;
    for control in controls.iter() {
        if Instant::now() >= deadline {
            return;
        }
        let Ok(control) = control.downcast::<AXUIElement>() else {
            continue;
        };
        if text(&control, "AXIdentifier").as_deref() == Some(identifier)
            && selected.replace(control).is_some()
        {
            return;
        }
    }
    if let Some(control) = selected
        && Instant::now() < deadline
        && text(&control, "AXRole").as_deref() == Some("AXButton")
        && attribute(&control, "AXEnabled")
            .and_then(|value| value.downcast::<CFBoolean>().ok())
            .is_some_and(|value| value.value())
        && trusted(false)
        && Instant::now() < deadline
    {
        // SAFETY: Only the fixed, fixture-owned, receipt-specific button admits this AXPress.
        if unsafe { control.perform_action(&CFString::from_str("AXPress")) } == AXError::Success {
            acknowledged();
        }
    }
}

fn read(selection: Selection, canceled: &AtomicBool, reply: &Mutex<Option<Reply>>) {
    let publish = |value| {
        if !canceled.load(Ordering::Relaxed)
            && let Ok(mut slot) = reply.lock()
        {
            *slot = Some(value);
        }
    };
    let app = unsafe { AXUIElement::new_application(selection.pid) };
    // SAFETY: A positive per-application timeout for all subsequent IPC on this worker.
    if unsafe { app.set_messaging_timeout(0.035) } != AXError::Success {
        return publish(Err("Accessibility could not set a safe timeout"));
    }
    let Some(window) =
        attribute(&app, "AXFocusedWindow").and_then(|v| v.downcast::<AXUIElement>().ok())
    else {
        return publish(Err(
            "No focused window; focus a window and start Guide again",
        ));
    };
    let Some(bounds) = bounds(&window) else {
        return publish(Err("Window geometry is unavailable; refocus and try again"));
    };
    let Some(id) = window_id(selection.pid, bounds) else {
        return publish(Err(
            "Window identity is ambiguous; separate overlapping windows and retry",
        ));
    };
    let scope = Scope {
        window: Window {
            pid: selection.pid,
            process_started: selection.started,
            id,
        },
        generation: selection.generation,
    };
    let dirty = Cell::new(true);
    let observer = attach(selection.pid, &app, &window, &dirty);
    let mut revision = 0;
    let mut next = Instant::now();
    let mut earliest = next;
    while !canceled.load(Ordering::Relaxed) {
        if observer.is_some() {
            // SAFETY: Core Foundation exports this immutable run-loop mode for the process lifetime.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, STEP.as_secs_f64(), true);
        } else if Instant::now() < next {
            thread::sleep(STEP);
        }
        if canceled.load(Ordering::Relaxed) {
            break;
        }
        let now = Instant::now();
        if now < earliest || (!dirty.replace(false) && now < next) {
            continue;
        }
        earliest = now + MIN_INTERVAL;
        next = now + FALLBACK;
        let started = Instant::now();
        if !trusted(false) {
            publish(Err(
                "Accessibility access lost; grant access and restart Guide",
            ));
            break;
        }
        if !attribute(&app, "AXFocusedWindow")
            .is_some_and(|focused| *focused == *AsRef::<CFType>::as_ref(&*window))
        {
            publish(Err(
                "Window changed; choose Guide again to select the new window",
            ));
            break;
        }
        let Some(window_bounds) = self::bounds(&window) else {
            publish(Err("The selected window is unavailable"));
            break;
        };
        if window_id(selection.pid, window_bounds) != Some(id) {
            publish(Ok(None));
            continue;
        }
        match elements(&window, started + BUDGET, canceled) {
            Some(elements)
                if self::bounds(&window) == Some(window_bounds)
                    && attribute(&app, "AXFocusedWindow")
                        .is_some_and(|focused| *focused == *AsRef::<CFType>::as_ref(&*window))
                    && window_id(selection.pid, window_bounds) == Some(id)
                    && trusted(false) =>
            {
                revision += 1;
                publish(Ok(Some(Observation {
                    scope,
                    revision,
                    sampled: started,
                    window_bounds,
                    elements,
                })));
            }
            Some(_) => publish(Ok(None)),
            None => {
                publish(Err(
                    "Accessibility tree was too large or too slow; try a simpler window",
                ));
                break;
            }
        }
    }
    drop(observer);
}

fn attach(
    pid: i32,
    app: &AXUIElement,
    window: &AXUIElement,
    dirty: &Cell<bool>,
) -> Option<CFRetained<AXObserver>> {
    let mut observer = ptr::null_mut();
    // SAFETY: Output is AXObserverRef; callback only runs on this worker's run loop.
    let status = unsafe { AXObserver::create(pid, Some(notified), NonNull::from(&mut observer)) };
    if status != AXError::Success {
        return None;
    }
    // SAFETY: Successful Create transfers ownership. The worker drops the observer before dirty.
    let observer = unsafe { CFRetained::from_raw(NonNull::new(observer)?) };
    let context = ptr::from_ref(dirty).cast_mut().cast();
    let mut registered = false;
    for (element, notification) in [
        (app, "AXFocusedWindowChanged"),
        (window, "AXWindowMoved"),
        (window, "AXWindowResized"),
        (window, "AXUIElementDestroyed"),
        (window, "AXLayoutChanged"),
    ] {
        // SAFETY: refcon stays alive until the observer and its source are dropped.
        registered |= unsafe {
            observer.add_notification(element, &CFString::from_str(notification), context)
        } == AXError::Success;
    }
    if !registered {
        return None;
    }
    // SAFETY: The retained source is owned by this observer and registered on the current thread.
    unsafe {
        CFRunLoop::current()?.add_source(Some(&observer.run_loop_source()), kCFRunLoopDefaultMode);
    }
    Some(observer)
}

unsafe extern "C-unwind" fn notified(
    _: NonNull<AXObserver>,
    _: NonNull<AXUIElement>,
    _: NonNull<CFString>,
    context: *mut c_void,
) {
    // SAFETY: Only attach installs this callback with its live worker-local Cell.
    unsafe { &*context.cast::<Cell<bool>>() }.set(true);
}

fn elements(
    window: &CFRetained<AXUIElement>,
    deadline: Instant,
    canceled: &AtomicBool,
) -> Option<Vec<Element>> {
    let mut stack = vec![(window.clone(), 0)];
    let mut visited = 0;
    let mut result = Vec::new();
    while let Some((node, depth)) = stack.pop() {
        if Instant::now() >= deadline || canceled.load(Ordering::Relaxed) || visited == MAX_ELEMENTS
        {
            return None;
        }
        visited += 1;
        let Some(role) = text(&node, "AXRole") else {
            continue;
        };
        if matches!(
            role.as_str(),
            "AXTextField" | "AXTextArea" | "AXSecureTextField"
        ) {
            continue;
        }
        let kind = match role.as_str() {
            "AXRow" => Role::Row,
            "AXStaticText" => Role::Label,
            "AXButton" => Role::Button,
            _ => Role::Other,
        };
        if kind != Role::Other {
            let label = text(&node, "AXTitle")
                .filter(|title| !title.is_empty())
                .or_else(|| text(&node, "AXDescription").filter(|title| !title.is_empty()));
            if let Some(label) = label
                && let Some(bounds) = bounds(&node)
            {
                result.push(Element {
                    role: kind,
                    label,
                    bounds,
                    enabled: attribute(&node, "AXEnabled")
                        .and_then(|v| v.downcast_ref::<CFBoolean>().map(CFBoolean::value)),
                    operations: if kind == Role::Label {
                        Vec::new()
                    } else {
                        operations(&node)
                    },
                    source: Source::Accessibility,
                    confidence: 1.0,
                });
            }
        }
        if depth < MAX_DEPTH {
            let room = MAX_ELEMENTS - visited - stack.len();
            if let Some(children) = children(&node, room + 1) {
                if children.len() > room {
                    return None;
                }
                for child in children.iter() {
                    if let Ok(child) = child.downcast::<AXUIElement>() {
                        stack.push((child, depth + 1));
                    }
                }
            }
        }
    }
    (Instant::now() < deadline).then_some(result)
}

fn attribute(node: &AXUIElement, name: &str) -> Option<CFRetained<CFType>> {
    let mut value = ptr::null();
    // SAFETY: Copy writes a +1 CF object to this correctly typed output on success.
    let status =
        unsafe { node.copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut value)) };
    if status != AXError::Success {
        return None;
    }
    Some(unsafe { CFRetained::from_raw(NonNull::new(value.cast_mut())?) })
}

#[derive(PartialEq, Eq)]
pub(super) struct InputTarget {
    element: CFRetained<AXUIElement>,
    pub pid: i32,
    pub role: String,
    pub label: String,
    pub secure: bool,
}

impl InputTarget {
    pub(super) fn center(&self) -> Option<(f64, f64)> {
        let rect = bounds(&self.element)?;
        Some((rect.x + rect.width / 2., rect.y + rect.height / 2.))
    }

    pub(super) fn press(&self) -> Result<bool, &'static str> {
        // SAFETY: The caller has just revalidated the exact element and turn.
        match unsafe { self.element.perform_action(&CFString::from_str("AXPress")) } {
            AXError::Success => Ok(true),
            AXError::ActionUnsupported | AXError::NotImplemented => Ok(false),
            _ => Err("Accessibility press failed; not retrying with a mouse event."),
        }
    }

    pub(super) fn replace_selection(
        &self,
        text: &str,
        fresh: impl FnOnce() -> bool,
    ) -> Result<bool, &'static str> {
        if self.secure || !matches!(self.role.as_str(), "AXTextField" | "AXTextArea") {
            return Ok(false);
        }
        let attribute = CFString::from_str("AXSelectedText");
        let mut writable = 0;
        // SAFETY: The output is a writable Boolean with the ABI expected by AX.
        match unsafe {
            self.element
                .is_attribute_settable(&attribute, NonNull::from(&mut writable))
        } {
            AXError::Success if writable != 0 => {}
            AXError::Success | AXError::AttributeUnsupported | AXError::NotImplemented => {
                return Ok(false);
            }
            _ => return Err("Could not check the target's text selection. No text inserted."),
        }
        if !fresh() {
            return Err("Interrupted. No text inserted.");
        }
        // SAFETY: Replace only the selection of the permission-checked, revalidated target.
        if unsafe {
            self.element
                .set_attribute_value(&attribute, &CFString::from_str(text))
        } == AXError::Success
        {
            Ok(true)
        } else {
            Err("Accessibility insertion failed; not retrying with keystrokes.")
        }
    }
}

pub(super) fn input_target(point: Option<(f64, f64)>) -> Option<InputTarget> {
    // SAFETY: The system-wide element is retained for the observation and uses a bounded IPC timeout.
    let system = unsafe { AXUIElement::new_system_wide() };
    if unsafe { system.set_messaging_timeout(0.035) } != AXError::Success {
        return None;
    }
    let element = if let Some((x, y)) = point {
        let mut result = ptr::null();
        // SAFETY: Pass one writable out pointer; the successful Copy returns an owned object.
        if unsafe {
            system.copy_element_at_position(x as f32, y as f32, NonNull::from(&mut result))
        } != AXError::Success
        {
            return None;
        }
        unsafe { CFRetained::from_raw(NonNull::new(result.cast_mut())?) }
    } else {
        attribute(&system, "AXFocusedUIElement")?
            .downcast::<AXUIElement>()
            .ok()?
    };
    let mut pid = 0;
    // SAFETY: The element is live and the PID output points to writable storage.
    if unsafe { element.pid(NonNull::from(&mut pid)) } != AXError::Success
        || pid <= 0
        || pid == std::process::id() as i32
    {
        return None;
    }
    let role = text(&element, "AXRole")?;
    let subrole = text(&element, "AXSubrole").unwrap_or_default();
    let secure = subrole == "AXSecureTextField" || role == "AXSecureTextField";
    let label = [
        "AXTitle",
        "AXDescription",
        "AXHelp",
        "AXPlaceholderValue",
        "AXIdentifier",
    ]
    .into_iter()
    .filter_map(|key| text(&element, key))
    .collect::<Vec<_>>()
    .join(" ");
    Some(InputTarget {
        element,
        pid,
        role,
        label,
        secure,
    })
}

fn call_ax(pid: i32) -> Option<CFRetained<AXUIElement>> {
    if !trusted(false) {
        return None;
    }
    // SAFETY: Use a short IPC timeout and only query the caller's observed foreground PID.
    let app = unsafe { AXUIElement::new_application(pid) };
    (unsafe { app.set_messaging_timeout(0.035) } == AXError::Success).then_some(app)
}

pub(super) fn window_text(pid: i32, key: &'static str) -> Option<String> {
    let app = call_ax(pid)?;
    let window = attribute(&app, "AXFocusedWindow")?
        .downcast::<AXUIElement>()
        .ok()?;
    text(&window, key)
}

pub(super) struct TextPreview {
    element: CFRetained<AXUIElement>,
    before: String,
    range: (usize, usize),
    after: String,
    insert: String,
}

impl TextPreview {
    pub(super) fn is_blank_document(&self) -> bool {
        self.before.is_empty() && text(&self.element, "AXRole").as_deref() == Some("AXTextArea")
    }

    pub(super) fn observe(pid: i32, insert: String) -> Option<Self> {
        let (element, before, range) = focused_text(pid)?;
        let units = before.encode_utf16().collect::<Vec<_>>();
        let end = range.0.checked_add(range.1)?;
        let mut after = String::from_utf16(units.get(..range.0)?).ok()?;
        after.push_str(&insert);
        after.push_str(&String::from_utf16(units.get(end..)?).ok()?);
        Some(Self {
            element,
            before,
            range,
            after,
            insert,
        })
    }

    pub(super) fn insert(
        &self,
        pid: i32,
        fresh: impl FnOnce() -> bool,
    ) -> Result<(), &'static str> {
        let (element, before, range) =
            focused_text(pid).ok_or("The text field is no longer available.")?;
        let original: &CFType = self.element.as_ref();
        let current: &CFType = element.as_ref();
        let same = original == current;
        if !same || before != self.before || range != self.range || !fresh() || !trusted(false) {
            return Err("The focused field or selection changed. No text inserted.");
        }
        // SAFETY: A single explicit selection replacement on the freshly rechecked text field.
        let status = unsafe {
            element.set_attribute_value(
                &CFString::from_str("AXSelectedText"),
                &CFString::from_str(&self.insert),
            )
        };
        if status != AXError::Success {
            return Err("The focused field rejected the insertion.");
        }
        if read_field_value(&element).as_deref() != Some(&self.after) {
            return Err("Text insertion requested, but readback did not match. Not retrying.");
        }
        Ok(())
    }
}

fn read_field_value(element: &AXUIElement) -> Option<String> {
    let value = attribute(element, "AXValue")?.downcast::<CFString>().ok()?;
    (value.length() <= 16_384).then(|| value.to_string())
}

fn focused_text(pid: i32) -> Option<(CFRetained<AXUIElement>, String, (usize, usize))> {
    let app = call_ax(pid)?;
    let element = attribute(&app, "AXFocusedUIElement")?
        .downcast::<AXUIElement>()
        .ok()?;
    if !matches!(
        text(&element, "AXRole").as_deref(),
        Some("AXTextArea" | "AXTextField")
    ) || text(&element, "AXSubrole").as_deref() == Some("AXSecureTextField")
    {
        return None;
    }
    let mut settable = 0;
    // SAFETY: The output is a valid Boolean and the selection must be writable.
    if unsafe {
        element.is_attribute_settable(
            &CFString::from_str("AXSelectedText"),
            NonNull::from(&mut settable),
        )
    } != AXError::Success
        || settable == 0
    {
        return None;
    }
    let range = attribute(&element, "AXSelectedTextRange")?
        .downcast::<AXValue>()
        .ok()?;
    let mut output = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: The output has the ABI indicated by AXValueType::CFRange.
    if !unsafe { range.value(AXValueType::CFRange, NonNull::from(&mut output).cast()) } {
        return None;
    }
    let selection = (
        usize::try_from(output.location).ok()?,
        usize::try_from(output.length).ok()?,
    );
    let value = read_field_value(&element)?;
    Some((element, value, selection))
}

fn text(node: &AXUIElement, name: &str) -> Option<String> {
    let value = attribute(node, name)?.downcast::<CFString>().ok()?;
    if usize::try_from(value.length()).ok()? > MAX_LABEL_BYTES {
        return None;
    }
    let value = value.to_string();
    (value.len() <= MAX_LABEL_BYTES).then_some(value)
}

fn children(node: &AXUIElement, limit: usize) -> Option<CFRetained<CFArray<CFType>>> {
    indexed_attribute(node, "AXChildren", limit)
}

fn indexed_attribute(
    node: &AXUIElement,
    name: &str,
    limit: usize,
) -> Option<CFRetained<CFArray<CFType>>> {
    let mut values = ptr::null();
    // SAFETY: The documented children attribute returns a bounded +1 array on success.
    let status = unsafe {
        node.copy_attribute_values(
            &CFString::from_str(name),
            0,
            limit as isize,
            NonNull::from(&mut values),
        )
    };
    if status != AXError::Success {
        return None;
    }
    Some(unsafe {
        CFRetained::cast_unchecked(CFRetained::from_raw(NonNull::new(values.cast_mut())?))
    })
}

fn operations(node: &AXUIElement) -> Vec<String> {
    let mut names = ptr::null();
    // SAFETY: This API returns action names only, with a +1 CF array on success.
    if unsafe { node.copy_action_names(NonNull::from(&mut names)) } != AXError::Success {
        return Vec::new();
    }
    let Some(names) = NonNull::new(names.cast_mut()) else {
        return Vec::new();
    };
    let names =
        unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(CFRetained::from_raw(names)) };
    names
        .iter()
        .take(8)
        .filter_map(|name| {
            let name = name.downcast_ref::<CFString>()?;
            (name.length() <= 64).then(|| name.to_string())
        })
        .collect()
}

fn bounds(node: &AXUIElement) -> Option<Rect> {
    let point = attribute(node, "AXPosition")?.downcast::<AXValue>().ok()?;
    let size = attribute(node, "AXSize")?.downcast::<AXValue>().ok()?;
    let mut position = CGPoint::ZERO;
    let mut dimensions = CGSize::ZERO;
    // SAFETY: Each output has the requested AXValue ABI; the API checks its tag.
    if !unsafe {
        point.value(AXValueType::CGPoint, NonNull::from(&mut position).cast())
            && size.value(AXValueType::CGSize, NonNull::from(&mut dimensions).cast())
    } {
        return None;
    }
    let rect = Rect {
        x: position.x,
        y: position.y,
        width: dimensions.width,
        height: dimensions.height,
    };
    rect.valid().then_some(rect)
}

fn window_id(pid: i32, bounds: Rect) -> Option<u32> {
    let list = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    )?;
    let mut found = None;
    // SAFETY: Window info arrays contain CF dictionaries, which are CFType values.
    let list = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(list) };
    for item in list.iter() {
        let Some(info) = item.downcast_ref::<CFDictionary>() else {
            continue;
        };
        // SAFETY: Core Graphics exports these CFString keys; the values are type checked below.
        let (owner, layer, geometry, id) = unsafe {
            (
                kCGWindowOwnerPID,
                kCGWindowLayer,
                kCGWindowBounds,
                kCGWindowNumber,
            )
        };
        if number(info, owner) != Some(f64::from(pid)) || number(info, layer) != Some(0.) {
            continue;
        }
        let Some(frame) = entry(info, geometry).and_then(CFType::downcast_ref::<CFDictionary>)
        else {
            continue;
        };
        if [
            ("X", bounds.x),
            ("Y", bounds.y),
            ("Width", bounds.width),
            ("Height", bounds.height),
        ]
        .into_iter()
        .all(|(key, value)| {
            number(frame, &CFString::from_str(key)).is_some_and(|n| (n - value).abs() <= 0.5)
        }) {
            if found.is_some() {
                return None;
            }
            found = number(info, id)
                .filter(|id| *id >= 1.0 && *id <= f64::from(u32::MAX))
                .map(|id| id as u32);
        }
    }
    found
}

fn entry<'a>(dictionary: &'a CFDictionary, key: &CFString) -> Option<&'a CFType> {
    // SAFETY: Core Graphics provides CFType values which remain live with the dictionary.
    unsafe {
        dictionary
            .value(ptr::from_ref(key).cast())
            .cast::<CFType>()
            .as_ref()
    }
}

fn number(dictionary: &CFDictionary, key: &CFString) -> Option<f64> {
    let mut output = 0.;
    let number = entry(dictionary, key)?.downcast_ref::<CFNumber>()?;
    // SAFETY: The destination is a double of the type requested.
    unsafe { number.value(CFNumberType::Float64Type, ptr::from_mut(&mut output).cast()) }
        .then_some(output)
}
