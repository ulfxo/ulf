//! The focus lock: while a session is active, weakening the rules needs a
//! freshly issued phrase typed back by hand (the UI blocks paste).

use std::time::{Duration, Instant};

use crate::error::{Error, Result};

pub const CHALLENGE_TTL: Duration = Duration::from_secs(120);

const WORDS: &[&str] = &[
    "amber", "anchor", "basalt", "birch", "canyon", "cedar", "cobalt", "comet", "copper", "coral",
    "delta", "ember", "falcon", "fern", "fjord", "garnet", "glacier", "harbor", "hazel", "heron",
    "indigo", "island", "juniper", "kestrel", "lantern", "lichen", "maple", "meadow", "meteor",
    "mossy", "nectar", "nimbus", "oak", "orbit", "otter", "pebble", "pine", "prairie", "quartz",
    "raven", "ridge", "river", "saffron", "sequoia", "summit", "tundra", "velvet", "willow",
];

#[derive(Debug)]
struct Challenge {
    phrase: String,
    issued: Instant,
}

#[derive(Debug, Default)]
pub struct LockState {
    challenge: Option<Challenge>,
}

impl LockState {
    /// Issues a new phrase such as `unlock cedar orbit willow`, replacing any previous one.
    pub fn issue(&mut self) -> String {
        let mut picked: Vec<&str> = Vec::with_capacity(3);
        while picked.len() < 3 {
            let word = WORDS[fastrand::usize(..WORDS.len())];
            if !picked.contains(&word) {
                picked.push(word);
            }
        }
        let phrase = format!("unlock {}", picked.join(" "));
        self.challenge = Some(Challenge {
            phrase: phrase.clone(),
            issued: Instant::now(),
        });
        phrase
    }

    /// Checks the typed phrase. Success consumes the challenge; a typo keeps it
    /// so the user can try again until it expires.
    pub fn verify(&mut self, typed: Option<&str>) -> Result<()> {
        let Some(typed) = typed.filter(|t| !t.trim().is_empty()) else {
            return Err(Error::locked(
                "a focus session is active — type the unlock phrase to continue",
            ));
        };
        let Some(challenge) = &self.challenge else {
            return Err(Error::locked(
                "no unlock phrase has been issued — request a new one",
            ));
        };
        if challenge.issued.elapsed() > CHALLENGE_TTL {
            self.challenge = None;
            return Err(Error::locked(
                "the unlock phrase expired — request a new one",
            ));
        }
        if normalize(typed) != normalize(&challenge.phrase) {
            return Err(Error::locked(
                "the phrase does not match — type it exactly as shown",
            ));
        }
        self.challenge = None;
        Ok(())
    }

    pub fn clear(&mut self) {
        self.challenge = None;
    }

    #[cfg(test)]
    fn backdate(&mut self, by: Duration) {
        if let Some(c) = &mut self.challenge {
            c.issued = Instant::now().checked_sub(by).unwrap_or(c.issued);
        }
    }
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrase_has_three_distinct_words() {
        let mut lock = LockState::default();
        let phrase = lock.issue();
        let words: Vec<&str> = phrase.split(' ').collect();
        assert_eq!(words.len(), 4);
        assert_eq!(words[0], "unlock");
        assert!(words[1] != words[2] && words[2] != words[3] && words[1] != words[3]);
    }

    #[test]
    fn correct_phrase_unlocks_once() {
        let mut lock = LockState::default();
        let phrase = lock.issue();
        let sloppy = format!("  {}  ", phrase.to_uppercase().replace(' ', "   "));
        assert!(lock.verify(Some(&sloppy)).is_ok());
        assert!(
            lock.verify(Some(&phrase)).is_err(),
            "a phrase must not be reusable"
        );
    }

    #[test]
    fn wrong_or_missing_phrase_is_rejected() {
        let mut lock = LockState::default();
        assert!(lock.verify(None).is_err());
        let phrase = lock.issue();
        assert!(lock.verify(Some("unlock nope nope nope")).is_err());
        assert!(lock.verify(Some("")).is_err());
        assert!(
            lock.verify(Some(&phrase)).is_ok(),
            "typos keep the challenge alive"
        );
    }

    #[test]
    fn expired_phrase_is_rejected() {
        let mut lock = LockState::default();
        let phrase = lock.issue();
        lock.backdate(CHALLENGE_TTL + Duration::from_secs(1));
        let err = lock.verify(Some(&phrase)).unwrap_err().to_string();
        assert!(err.starts_with("LOCKED:") && err.contains("expired"));
    }
}
