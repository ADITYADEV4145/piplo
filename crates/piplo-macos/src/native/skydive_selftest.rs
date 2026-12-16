use super::realtime;
use super::{Event, FRAME, Ledger, MIC_HOLD, REPLY_HOLD, Reservation, Socket, Usage, cloud_hold};
use crate::native::voice_io;
use objc2_avf_audio::AVSpeechUtterance;
use objc2_foundation::{NSDate, NSRunLoop};
use std::time::{Duration, Instant};

pub(crate) fn run() -> Result<(), &'static str> {
    let ledger = Ledger::open_realtime_user()
        .map_err(|_| "Quit other Skydive calls before running the self-test.")?;
    let cap = realtime::daily_cap(
        std::env::var("PIPLO_REALTIME_DAILY_CAP_CENTS")
            .ok()
            .as_deref(),
    );
    let mut audio_budget = cloud_hold(&ledger, MIC_HOLD, cap)?;
    let short = speech("Please say hello.")?;
    let long = speech("Read the numbers from one to one hundred aloud without skipping any.")?;
    let mut test = Test {
        socket: Socket::connect()?,
        turn: 0,
        started: Instant::now(),
        speech_ended: None,
        committed: false,
        terminal: None,
    };
    test.until(|event| matches!(event, Event::Ready))?;
    audio_budget.mark_sent();

    for _ in 0..3 {
        test.send(&short, None)?;
        test.wait_commit()?;
        let budget = test.reply(&ledger, cap)?;
        test.until(|event| matches!(event, Event::ReplyAudio(..)))?;
        test.finish(budget, false)?;
    }

    test.send(&long, None)?;
    test.wait_commit()?;
    let budget = test.reply(&ledger, cap)?;
    let Event::ReplyAudio(item, _) = test.until(|event| matches!(event, Event::ReplyAudio(..)))?
    else {
        unreachable!()
    };
    test.send(&short, Some(&item))?;
    test.finish(budget, true)?;
    test.wait_commit()?;
    let budget = test.reply(&ledger, cap)?;
    test.until(|event| matches!(event, Event::ReplyAudio(..)))?;
    test.finish(budget, false)?;
    println!(
        "PASS: three consecutive replies on one socket, explicit barge-in, and replacement reply"
    );
    Ok(())
}

fn speech(text: &str) -> Result<Vec<i16>, &'static str> {
    // SAFETY: The utterance belongs to the diagnostic on the calling thread.
    let utterance =
        unsafe { AVSpeechUtterance::speechUtteranceWithString(&super::ns_string(text)) };
    voice_io::synthesize_pcm(&utterance)
}

struct Test {
    socket: Socket,
    turn: u64,
    started: Instant,
    speech_ended: Option<Instant>,
    committed: bool,
    terminal: Option<(Option<u64>, bool)>,
}

impl Test {
    fn event(&mut self) -> Result<Option<Event>, &'static str> {
        let Some(event) = self.socket.poll() else {
            return Ok(None);
        };
        let label = match &event {
            Event::Ready => "session.updated",
            Event::SpeechStarted(_) => {
                self.turn += 1;
                self.speech_ended = None;
                "speech_started"
            }
            Event::SpeechStopped(_) => {
                self.speech_ended = Some(Instant::now());
                "speech_stopped"
            }
            Event::Committed(_) => {
                self.committed = true;
                "audio_committed"
            }
            Event::UserDone(..) => "transcription_completed",
            Event::ReplyStarted => "response.created",
            Event::ReplyAudio(..) => {
                if let Some(ended) = self.speech_ended.take() {
                    println!(
                        "turn {}: speech end -> first audio {} ms",
                        self.turn,
                        ended.elapsed().as_millis()
                    );
                }
                return Ok(Some(event));
            }
            Event::ReplyDone(_, true) => "response.done (cancelled)",
            Event::ReplyDone(_, false) => "response.done (completed)",
            Event::ReplyUnsuccessful(_, status, error) => {
                self.socket.log_server_error(error);
                println!("turn {}: response.done ({status})", self.turn);
                return Err("Response ended unsuccessfully.");
            }
            Event::Failed => {
                self.socket.log_close();
                return Err("WebSocket disconnected.");
            }
            Event::ServerError(error) => {
                self.socket.log_server_error(error);
                return Err("OpenAI rejected a diagnostic event.");
            }
            Event::Malformed(reason) => return Err(reason),
            Event::ToolCall(..) => return Err("Unexpected tool request; no tool was executed."),
            _ => return Ok(Some(event)),
        };
        println!(
            "{:>5} ms turn {}: {label}",
            self.started.elapsed().as_millis(),
            self.turn
        );
        Ok(Some(event))
    }

    fn until(&mut self, predicate: impl Fn(&Event) -> bool) -> Result<Event, &'static str> {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Some(event) = self.event()? {
                if predicate(&event) {
                    return Ok(event);
                }
                if matches!(event, Event::ReplyDone(..)) {
                    return Err("Response ended before the expected event.");
                }
            } else {
                self.wait();
            }
        }
        self.socket.log_close();
        Err("Timed out waiting for a Realtime event.")
    }

    fn wait(&self) {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.004));
        std::thread::sleep(Duration::from_millis(1));
    }

    fn wait_commit(&mut self) -> Result<(), &'static str> {
        if !self.committed {
            self.until(|event| matches!(event, Event::Committed(_)))?;
        }
        Ok(())
    }

    fn send(&mut self, pcm: &[i16], mut interrupt: Option<&str>) -> Result<(), &'static str> {
        self.committed = false;
        self.terminal = None;
        let start = Instant::now();
        let zeros = [0; FRAME];
        for (index, frame) in pcm
            .chunks(FRAME)
            .chain(std::iter::repeat_n(zeros.as_slice(), 12))
            .enumerate()
        {
            let at = start + Duration::from_millis(40 * index as u64);
            while Instant::now() < at {
                match self.event()? {
                    Some(Event::SpeechStarted(_)) => {
                        if let Some(item) = interrupt.take() {
                            self.socket.send(realtime::cancel_response());
                            self.socket.send(&realtime::truncate(item, 0));
                            println!("turn {}: sent response.cancel and truncate", self.turn);
                        }
                    }
                    Some(Event::ReplyDone(cost, cancelled)) => {
                        self.terminal = Some((cost, cancelled))
                    }
                    Some(_) => {}
                    None => self.wait(),
                }
            }
            self.socket.send_audio(frame);
        }
        if interrupt.is_some() {
            return Err("No barge-in speech onset during the replacement utterance.");
        }
        Ok(())
    }

    fn reply(&self, ledger: &Ledger, cap: u64) -> Result<Reservation, &'static str> {
        let mut budget = cloud_hold(ledger, REPLY_HOLD, cap)?;
        budget.mark_sent();
        self.socket.send(&realtime::respond_for_turn(self.turn));
        Ok(budget)
    }

    fn finish(&mut self, budget: Reservation, expect_cancelled: bool) -> Result<(), &'static str> {
        let (cost, cancelled) = if let Some(details) = self.terminal.take() {
            details
        } else {
            let Event::ReplyDone(cost, cancelled) =
                self.until(|event| matches!(event, Event::ReplyDone(..)))?
            else {
                unreachable!()
            };
            (cost, cancelled)
        };
        match cost {
            Some(input) => budget.reconcile(Usage {
                input,
                ..Usage::default()
            }),
            None if cancelled => budget.release_without_charge(),
            None => Ok(()),
        }
        .map_err(|_| "Could not reconcile diagnostic response usage.")?;
        if cancelled != expect_cancelled {
            return Err(
                "Response did not end with the expected completion or cancellation status.",
            );
        }
        Ok(())
    }
}
