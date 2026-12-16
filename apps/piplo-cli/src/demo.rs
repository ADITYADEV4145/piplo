use piplo_core::{Intent, Phase, Reason, SessionId, TargetId, TargetRef};
use piplo_fixtures::{FakeDesktop, Layout, VirtualClock, snapshot};
use piplo_runtime::{Clock, Runtime};
use std::io::{self, BufRead, Read, Write};

const MAX_INPUT_BYTES: u64 = 512;

pub fn run(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut demo = Demo {
        runtime: Runtime::new(SessionId(1), VirtualClock::default()),
        desktop: FakeDesktop::default(),
        revision: 0,
    };
    writeln!(output, "Piplo · Offline demo (synthetic desktop)")?;
    writeln!(output, "Try: Find the December report")?;
    writeln!(
        output,
        "Commands: another, choose <id>, approve, cancel, quit"
    )?;
    let mut line = String::new();
    loop {
        write!(output, "> ")?;
        output.flush()?;
        line.clear();
        let bytes = (&mut input)
            .take(MAX_INPUT_BYTES + 1)
            .read_line(&mut line)?;
        if bytes as u64 > MAX_INPUT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "command exceeds 512 bytes",
            ));
        }
        if bytes == 0 || line.trim().eq_ignore_ascii_case("quit") {
            demo.stop();
            return Ok(());
        }
        let clock = demo.runtime.clock();
        clock.advance_to(clock.now().0.saturating_add(1));
        demo.command(line.trim(), &mut output)?;
    }
}

struct Demo {
    runtime: Runtime<VirtualClock>,
    desktop: FakeDesktop,
    revision: u64,
}

impl Demo {
    fn command(&mut self, command: &str, output: &mut impl Write) -> io::Result<()> {
        if command.is_empty() {
            return Ok(());
        }
        if command.eq_ignore_ascii_case("cancel") {
            self.stop();
            return writeln!(output, "Stopped. No pending work.");
        }
        if command.eq_ignore_ascii_case("approve") {
            return self.approve(output);
        }
        if command.eq_ignore_ascii_case("another") {
            return self.list(output);
        }
        match command.split_once(char::is_whitespace) {
            Some((verb, argument)) if verb.eq_ignore_ascii_case("find") => {
                let argument = argument.trim_start();
                let title = match argument.split_once(char::is_whitespace) {
                    Some((article, rest)) if article.eq_ignore_ascii_case("the") => rest,
                    _ => argument,
                };
                match Intent::find_report(title) {
                    Some(intent) => self.request(intent, output),
                    None => writeln!(output, "Enter a valid report title."),
                }
            }
            Some((verb, argument)) if verb.eq_ignore_ascii_case("choose") => {
                match argument.trim().parse::<u64>() {
                    Ok(id) => self.choose(TargetId(id), output),
                    Err(_) => writeln!(output, "Choose a numeric report ID."),
                }
            }
            _ => writeln!(
                output,
                "Try a report request, another, choose <id>, approve, cancel, or quit."
            ),
        }
    }

    fn stop(&mut self) {
        self.runtime.cancel();
        self.desktop.clear_highlight();
    }

    fn request(&mut self, intent: Intent, output: &mut impl Write) -> io::Result<()> {
        self.stop();
        self.revision += 1;
        let observation = snapshot(Layout::Initial, self.revision, self.runtime.clock().now());
        self.desktop.replace(observation.clone());
        self.runtime.observe(observation);
        self.runtime.begin();
        let submitted = self.runtime.submit(intent);
        if submitted.reason != Reason::Accepted {
            return writeln!(output, "Request failed: {}.", submitted.reason.code());
        }
        self.resolve(output)
    }

    fn resolve(&mut self, output: &mut impl Write) -> io::Result<()> {
        let (taken, job) = self.runtime.take_plan();
        let Some(job) = job else {
            return writeln!(output, "Request failed: {}.", taken.reason.code());
        };
        let update = self.runtime.receive_plan(job.resolve());
        match update.reason {
            Reason::Accepted => {
                let target = self.runtime.approval().expect("proposal ready").target;
                self.show_preview(target, output)
            }
            Reason::Ambiguous => {
                writeln!(output, "More than one report matches. Choose an ID:")?;
                for target in self.runtime.choices() {
                    writeln!(
                        output,
                        "  #{}: {} (window {})",
                        target.id.0,
                        self.title(target.id),
                        target.window.0
                    )?;
                }
                Ok(())
            }
            Reason::NoMatch => writeln!(
                output,
                "No report matches. Try another or enter a new request."
            ),
            reason => writeln!(output, "Request failed: {}.", reason.code()),
        }
    }

    fn show_preview(&self, target: TargetRef, output: &mut impl Write) -> io::Result<()> {
        let title = self.title(target.id);
        writeln!(
            output,
            "Proposed target: {title} (#{}; window {})",
            target.id.0, target.window.0
        )?;
        let bounds = target.bounds;
        writeln!(
            output,
            "Simulated highlight (preview): [{title}] at ({}, {}) · {}×{}",
            bounds.x, bounds.y, bounds.width, bounds.height
        )?;
        writeln!(
            output,
            "Approve the highlight, choose another report, or cancel."
        )
    }

    fn title(&self, id: TargetId) -> &str {
        self.runtime
            .observation()
            .and_then(|observation| observation.reports().iter().find(|report| report.id == id))
            .map_or("unknown report", |report| report.title.as_str())
    }

    fn list(&self, output: &mut impl Write) -> io::Result<()> {
        let Some(observation) = self.runtime.observation() else {
            return writeln!(output, "Find a report first.");
        };
        writeln!(output, "Available reports:")?;
        for report in observation.reports() {
            writeln!(
                output,
                "  #{}: {} (window {})",
                report.id.0, report.title, report.window.0
            )?;
        }
        writeln!(output, "Use choose <id> to preview a different report.")
    }

    fn choose(&mut self, id: TargetId, output: &mut impl Write) -> io::Result<()> {
        if let Some(key) = self.runtime.clarification_key() {
            let chosen = self.runtime.choose(key, id);
            return if chosen.phase == Phase::Resolving {
                self.resolve(output)
            } else {
                writeln!(output, "Choice rejected: {}.", chosen.reason.code())
            };
        }
        let Some(observation) = self.runtime.observation() else {
            return writeln!(output, "Find a report first.");
        };
        if observation.reports().iter().any(|report| report.id == id) {
            self.request(Intent::select_report(id), output)
        } else {
            writeln!(output, "That report ID is not on the synthetic desktop.")
        }
    }

    fn approve(&mut self, output: &mut impl Write) -> io::Result<()> {
        let Some(approval) = self.runtime.approval() else {
            return writeln!(output, "Nothing to approve.");
        };
        let dispatched = self.runtime.approve(approval, &mut self.desktop);
        if dispatched.phase != Phase::Verifying {
            return writeln!(output, "Highlight rejected: {}.", dispatched.reason.code());
        }
        let receipt = self.runtime.receipt().expect("dispatch receipt");
        writeln!(
            output,
            "Dispatched simulated highlight for #{}.",
            receipt.target.id.0
        )?;
        let checked = self.runtime.verify(receipt, self.desktop.highlighted());
        if checked.reason == Reason::Verified {
            writeln!(
                output,
                "Verified: {} (#{}).",
                self.title(receipt.target.id),
                receipt.target.id.0
            )
        } else {
            writeln!(output, "Highlight not verified: {}.", checked.reason.code())
        }
    }
}
