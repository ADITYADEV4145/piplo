use piplo_core::{ActionProposal, Intent, Phase, Reason, SessionId, TargetRef};
use piplo_fixtures::{DEMO_TITLE, FakeDesktop, Layout, VirtualClock, snapshot};
use piplo_runtime::{Clock, PlanJob, Runtime};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const FIXTURE_DELAY: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq)]
pub(crate) enum View {
    Compact,
    Listening,
    Working,
    Preview { title: String, target: TargetRef },
    Verified { title: String, target: TargetRef },
    Message(&'static str),
}

pub(crate) struct Demo {
    runtime: Runtime<VirtualClock>,
    desktop: FakeDesktop,
    view: View,
    revision: u64,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            runtime: Runtime::new(SessionId(1), VirtualClock::default()),
            desktop: FakeDesktop::default(),
            view: View::Compact,
            revision: 0,
        }
    }
}

impl Demo {
    pub(crate) fn view(&self) -> &View {
        &self.view
    }

    pub(crate) fn open(&mut self) {
        self.stop();
        self.runtime.begin();
        self.view = View::Listening;
    }

    pub(crate) fn stop(&mut self) {
        self.runtime.cancel();
        self.desktop.clear_highlight();
        self.view = View::Compact;
    }

    pub(crate) fn submit(&mut self, text: &str) {
        let Some(intent) = text_intent(text) else {
            self.open();
            self.view = View::Message("Try “Find the December report”.");
            return;
        };
        if let Some(job) = self.prepare(intent) {
            self.deliver(job.resolve());
        }
    }

    pub(crate) fn start_delayed(&mut self) -> Option<PlanJob> {
        self.prepare(Intent::find_report(DEMO_TITLE).expect("valid fixture title"))
    }

    pub(crate) fn waiting(&self) -> bool {
        self.runtime.phase() == Phase::Resolving
    }

    fn prepare(&mut self, intent: Intent) -> Option<PlanJob> {
        self.open();
        self.revision += 1;
        let snapshot = snapshot(Layout::Initial, self.revision, self.runtime.clock().now());
        self.desktop.replace(snapshot.clone());
        self.runtime.observe(snapshot);
        self.runtime.submit(intent);
        let (update, job) = self.runtime.take_plan();
        self.view = if update.reason == Reason::Accepted {
            View::Working
        } else {
            View::Message("Could not start the fixture request.")
        };
        job
    }

    pub(crate) fn worker_failed(&mut self) {
        if self.waiting() {
            self.runtime.cancel();
            self.view = View::Message("The fixture planner could not run. Ask again.");
        }
    }

    pub(crate) fn tick_delay(&mut self, elapsed: Duration) -> bool {
        if !self.waiting() {
            return false;
        }
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        self.runtime.clock().advance_to(elapsed_ms);
        if self.runtime.tick().reason == Reason::TimedOut {
            self.view = View::Message("The demo planner timed out. Ask again.");
            return true;
        }
        false
    }

    pub(crate) fn delay_origin(&self) -> u64 {
        self.runtime.clock().now().0
    }

    pub(crate) fn deliver(&mut self, proposal: ActionProposal) -> bool {
        let update = self.runtime.receive_plan(proposal);
        self.view = match update.reason {
            Reason::ObsoleteReply => return false,
            Reason::Accepted => {
                let target = self
                    .runtime
                    .approval()
                    .expect("accepted fixture proposal")
                    .target;
                View::Preview {
                    title: self.title(target),
                    target,
                }
            }
            Reason::Ambiguous => {
                View::Message("More than one report matches. Try a more specific title.")
            }
            Reason::NoMatch => {
                View::Message("No matching sample report. Try “Find the December report”.")
            }
            _ => View::Message("The fixture request expired. Ask again."),
        };
        true
    }

    pub(crate) fn approve(&mut self) {
        let Some(approval) = self.runtime.approval() else {
            return;
        };
        let update = self.runtime.approve(approval, &mut self.desktop);
        let receipt = self.runtime.receipt();
        self.view = if update.phase == Phase::Verifying
            && let Some(receipt) = receipt
            && self
                .runtime
                .verify(receipt, self.desktop.highlighted())
                .reason
                == Reason::Verified
        {
            View::Verified {
                title: self.title(receipt.target),
                target: receipt.target,
            }
        } else {
            View::Message("The demo highlight could not be verified.")
        };
    }

    fn title(&self, target: TargetRef) -> String {
        self.runtime
            .observation()
            .and_then(|observation| {
                observation
                    .reports()
                    .iter()
                    .find(|report| report.id == target.id)
            })
            .map_or_else(
                || String::from("Sample report"),
                |report| report.title.clone(),
            )
    }
}

fn text_intent(text: &str) -> Option<Intent> {
    let (verb, title) = text.trim().split_once(char::is_whitespace)?;
    if !verb.eq_ignore_ascii_case("find") {
        return None;
    }
    let title = title.trim_start();
    let title = match title.split_once(char::is_whitespace) {
        Some((word, tail)) if word.eq_ignore_ascii_case("the") => tail,
        _ => title,
    };
    Intent::find_report(title)
}

pub(crate) struct DelayedWorker {
    close: Option<SyncSender<()>>,
    replies: Receiver<ActionProposal>,
    task: Option<JoinHandle<()>>,
    started: Instant,
    clock_origin_ms: u64,
}

impl DelayedWorker {
    pub(crate) fn spawn(job: PlanJob, clock_origin_ms: u64) -> std::io::Result<Self> {
        Self::with_delay(job, clock_origin_ms, FIXTURE_DELAY)
    }

    fn with_delay(job: PlanJob, clock_origin_ms: u64, delay: Duration) -> std::io::Result<Self> {
        let (done, replies) = sync_channel(1);
        let (close, closing) = sync_channel::<()>(0);
        let task = thread::Builder::new()
            .name("piplo-demo-delay".into())
            .spawn(move || {
                if closing.recv_timeout(delay) == Err(RecvTimeoutError::Timeout) {
                    let _ = done.try_send(job.resolve());
                }
            })?;
        Ok(Self {
            close: Some(close),
            replies,
            task: Some(task),
            started: Instant::now(),
            clock_origin_ms,
        })
    }

    pub(crate) fn try_reply(&self) -> Result<ActionProposal, TryRecvError> {
        self.replies.try_recv()
    }

    pub(crate) fn clock_time(&self) -> Duration {
        Duration::from_millis(self.clock_origin_ms).saturating_add(self.started.elapsed())
    }

    pub(crate) fn request_shutdown(&mut self) {
        self.close.take();
    }

    pub(crate) fn finish(mut self) {
        self.request_shutdown();
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_preview_approve_close() {
        let mut demo = Demo::default();
        demo.open();
        assert_eq!(demo.view(), &View::Listening);
        demo.submit("  Find THE December report  ");
        assert!(matches!(demo.view(), View::Preview { title, .. } if title == DEMO_TITLE));
        demo.approve();
        assert!(matches!(demo.view(), View::Verified { title, .. } if title == DEMO_TITLE));
        assert_eq!(demo.desktop.dispatches(), 1);
        demo.stop();
        assert_eq!(demo.view(), &View::Compact);
        assert!(demo.desktop.highlighted().is_none());
    }

    #[test]
    fn stop_then_reopen_can_complete_while_delayed_job_is_still_held() {
        let mut demo = Demo::default();
        let delayed = demo.start_delayed().unwrap();
        assert!(demo.waiting());
        demo.stop();
        assert_eq!(demo.desktop.dispatches(), 0);
        demo.open();
        demo.submit("Find the November report");
        assert!(!demo.deliver(delayed.resolve()));
        assert!(matches!(demo.view(), View::Preview { title, .. } if title == "November report"));
        assert_eq!(demo.desktop.dispatches(), 0);
        demo.approve();
        assert_eq!(demo.desktop.dispatches(), 1);
    }

    #[test]
    fn delayed_fixture_expires_and_late_reply_cannot_resurrect_ui() {
        let mut demo = Demo::default();
        let delayed = demo.start_delayed().unwrap();
        assert!(!demo.tick_delay(Duration::from_millis(4_999)));
        assert!(demo.tick_delay(Duration::from_secs(5)));
        assert!(!demo.deliver(delayed.resolve()));
        assert_eq!(
            demo.view(),
            &View::Message("The demo planner timed out. Ask again.")
        );
        assert_eq!(demo.desktop.dispatches(), 0);
    }

    #[test]
    fn worker_reply_slot_is_bounded_and_shutdown_drops_held_job() {
        let mut demo = Demo::default();
        let worker = DelayedWorker::with_delay(
            demo.start_delayed().unwrap(),
            demo.delay_origin(),
            Duration::ZERO,
        )
        .unwrap();
        let reply = worker.replies.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(demo.deliver(reply));
        assert!(worker.try_reply().is_err());
        worker.finish();
        let mut worker =
            DelayedWorker::spawn(demo.start_delayed().unwrap(), demo.delay_origin()).unwrap();
        assert!(worker.clock_time() >= Duration::from_millis(demo.delay_origin()));
        demo.worker_failed();
        assert!(!demo.waiting());
        worker.request_shutdown();
        assert!(worker.replies.recv_timeout(Duration::from_secs(2)).is_err());
        worker.finish();
    }
}
