use piplo_perception::{Scope, Window};
use piplo_speech::*;
use std::time::{Duration, Instant};

const SCOPE: Scope = Scope {
    window: Window {
        pid: 1,
        process_started: 2,
        id: 3,
    },
    generation: 4,
};

fn plan(outcome: Outcome) -> Plan {
    let Outcome::Planned(plan) = outcome else {
        panic!("{outcome:?}")
    };
    plan
}

#[test]
fn parser_covers_commands_and_does_not_act_on_quoted_or_dictated_stop() {
    for (text, expected) in [
        ("Open the December report.", Command::Open(Report::December)),
        ("Find November", Command::Find(Report::November)),
        ("Show me November", Command::Show(Report::November)),
        ("Next report", Command::Next),
        ("Previous", Command::Previous),
        ("Scroll up", Command::ScrollUp),
        ("Scroll down", Command::ScrollDown),
        ("Cancel that!", Command::Cancel),
        (
            "Wait, the November one.",
            Command::Correction(Report::November),
        ),
        ("The other one", Command::Choose),
        (
            "Wait, no, November one.",
            Command::Correction(Report::November),
        ),
        ("\"Stop\"", Command::Dictation),
        ("Dictate the word cancel", Command::Dictation),
        ("Bus stop", Command::Unknown),
    ] {
        assert_eq!(parse(text), expected, "{text}");
    }
}

#[test]
fn interruption_replay_has_twenty_trials_across_dispatch_boundary() {
    let now = Instant::now();
    for trial in 0..20 {
        let mut turn = Turn::new(SCOPE);
        let old = plan(turn.submit("open the december report", now));
        let start = now + Duration::from_millis((trial * 71) % 440);
        assert_eq!(turn.partial("wait the november"), Some(Report::November));
        let had_opened = trial % 3 == 0;
        if had_opened {
            assert_eq!(
                turn.dispatch(old, SCOPE, start),
                Outcome::Opened {
                    current: Report::December,
                    previously_opened: None
                }
            );
        }
        assert_eq!(turn.interrupt(), Outcome::Paused);
        assert_eq!(
            turn.dispatch(old, SCOPE, start),
            Outcome::Idle,
            "trial {trial}"
        );
        let new = plan(turn.submit("Wait, the November one", start));
        let mut other = SCOPE;
        other.window.id += 1;
        assert_eq!(turn.dispatch(new, other, start), Outcome::Idle);
        assert_eq!(
            turn.dispatch(new, SCOPE, start),
            Outcome::Opened {
                current: Report::November,
                previously_opened: had_opened.then_some(Report::December),
            },
            "trial {trial}"
        );
        assert_eq!(turn.dispatch(old, SCOPE, start), Outcome::Idle);
        assert_eq!(turn.dispatch(new, SCOPE, start), Outcome::Idle);
    }
}

#[test]
fn stop_bypasses_saturated_planner_and_references_expire() {
    let now = Instant::now();
    let mut turn = Turn::new(SCOPE);
    let held = plan(turn.submit("open the December report", now));
    for _ in 0..25 {
        assert_eq!(
            turn.partial("open the November report"),
            Some(Report::November)
        );
    }
    assert_eq!(turn.submit("cancel that", now), Outcome::Stopped);
    assert_eq!(turn.dispatch(held, SCOPE, now), Outcome::Idle);
    let select = plan(turn.submit("find December", now));
    assert_eq!(
        turn.dispatch(select, SCOPE, now),
        Outcome::Shown(Report::December)
    );
    let next = plan(turn.submit("next", now));
    assert_eq!(
        turn.dispatch(next, SCOPE, now),
        Outcome::Shown(Report::November)
    );
    let past = now + REFERENCE_TTL;
    assert_eq!(turn.submit("previous", past), Outcome::Choose);
}
