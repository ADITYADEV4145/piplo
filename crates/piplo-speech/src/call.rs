use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OnsetEffect {
    Silence,
    BeginTurn(u64),
}

pub fn handle_onset(previous: u64, observed: u64, mut apply: impl FnMut(OnsetEffect)) {
    if previous != observed {
        apply(OnsetEffect::Silence);
        apply(OnsetEffect::BeginTurn(observed));
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum Reply<T> {
    Ignore,
    Request,
    Reject,
    Approve(T),
}

pub struct Call<T> {
    idle: Duration,
    last_activity: Instant,
    onset: u64,
    proposal: Option<(u64, Instant, T)>,
}

impl<T> Call<T> {
    pub fn new(now: Instant, idle: Duration) -> Self {
        Self {
            idle,
            last_activity: now,
            onset: 0,
            proposal: None,
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.last_activity) >= self.idle
    }

    pub fn offer(&mut self, proposal: T, now: Instant) {
        self.proposal = Some((
            self.onset.wrapping_add(1),
            now + super::REFERENCE_TTL,
            proposal,
        ));
    }

    pub fn onset(&mut self, id: u64, now: Instant) -> bool {
        self.last_activity = now;
        self.onset = id;
        let keep = self
            .proposal
            .as_ref()
            .is_some_and(|(expected, expires, _)| *expected == id && now < *expires);
        if !keep {
            self.proposal = None;
        }
        keep
    }

    pub fn begin_input(&mut self, now: Instant) -> (u64, bool) {
        let id = self.onset.wrapping_add(1).max(1);
        (id, self.onset(id, now))
    }

    pub fn reply(&mut self, id: u64, text: &str, now: Instant) -> Reply<T> {
        if id == 0 || id != self.onset || self.expired(now) {
            return Reply::Ignore;
        }
        let reply = text
            .trim()
            .trim_end_matches(['.', '!', '?'])
            .to_ascii_lowercase();
        let proposal = self
            .proposal
            .take()
            .filter(|(expected, expires, _)| *expected == id && now < *expires);
        match reply.as_str() {
            "yes" | "approve" | "do it" => {
                proposal.map_or(Reply::Ignore, |(_, _, proposal)| Reply::Approve(proposal))
            }
            "no" | "cancel" | "stop" => Reply::Reject,
            _ => Reply::Request,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_input_ids_keep_approval_one_shot_across_input_modes() {
        let now = Instant::now();
        let mut call = Call::new(now, Duration::from_secs(60));
        let (voice, _) = call.begin_input(now);
        call.offer("Safari", now);
        let (typed, keep) = call.begin_input(now);
        assert!(keep);
        assert_eq!(call.reply(voice, "yes", now), Reply::Ignore);
        assert_eq!(call.reply(typed, "yes", now), Reply::Approve("Safari"));
        assert_eq!(call.reply(typed, "yes", now), Reply::Ignore);
    }

    #[test]
    fn barge_in_stops_reply_before_invalidating_work_and_accepting_a_new_turn() {
        let now = Instant::now();
        let mut call = Call::new(now, Duration::from_secs(60));
        call.onset(1, now);
        let mut playing = true;
        let mut in_flight = Some(1);
        handle_onset(1, 1, |_| panic!("duplicate onset must not interrupt"));
        handle_onset(1, 2, |effect| match effect {
            OnsetEffect::Silence => {
                assert_eq!(in_flight, Some(1));
                playing = false;
            }
            OnsetEffect::BeginTurn(id) => {
                assert!(!playing);
                assert!(!call.onset(id, now));
                in_flight = None;
            }
        });
        assert_eq!(in_flight, None);
        assert_eq!(call.reply(1, "open December", now), Reply::<()>::Ignore);
        assert_eq!(call.reply(2, "show me November", now), Reply::Request);
    }

    #[test]
    fn only_the_next_fresh_utterance_can_approve_once() {
        let now = Instant::now();
        let mut call = Call::new(now, Duration::from_secs(60));
        assert!(!call.onset(1, now));
        call.offer("December", now);
        assert!(call.onset(2, now));
        assert_eq!(call.reply(1, "yes", now), Reply::Ignore);
        assert_eq!(call.reply(2, "Yes.", now), Reply::Approve("December"));
        assert_eq!(call.reply(2, "yes", now), Reply::Ignore);
        call.offer("December", now);
        assert!(!call.onset(4, now));
        assert_eq!(call.reply(4, "yes", now), Reply::Ignore);
    }

    #[test]
    fn correction_rejects_old_proposal_and_timeout_expires_consent() {
        let now = Instant::now();
        let mut call = Call::new(now, Duration::from_secs(60));
        call.onset(1, now);
        call.offer("December", now);
        assert!(call.onset(2, now));
        assert_eq!(call.reply(2, "No, the November one.", now), Reply::Request);
        assert_eq!(call.reply(2, "yes", now), Reply::Ignore);
        call.offer("November", now);
        assert!(call.onset(3, now));
        assert_eq!(call.reply(3, "no", now), Reply::Reject);
        call.offer("November", now);
        assert!(!call.onset(4, now + super::super::REFERENCE_TTL));
        assert_eq!(call.reply(4, "yes", now), Reply::Ignore);
        assert!(call.expired(now + Duration::from_secs(80)));
    }
}
