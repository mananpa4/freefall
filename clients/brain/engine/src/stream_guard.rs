//! Runs each streamed line once, whatever the transport repeats, reorders or
//! starts over. Port of `freefall/brain/stream_guard.py`.

use std::collections::BTreeMap;

use crate::providers::Delta;

const MAX_PENDING: usize = 256;
const DIFFERS: &str = "the same part of the reply arrived with different text";
const RESTARTED: &str = "the model started its reply over with different lines";

/// Offsets count characters, as the Python brain's do.
#[derive(Default)]
pub struct StreamGuard {
    /// What was passed on: the reply as the parser sees it.
    pub text: Vec<char>,
    pub attempt: u32,
    got: Vec<char>,
    pending: BTreeMap<usize, Vec<char>>,
    pub repeats: usize,
    pub reordered: usize,
    pub restarts: usize,
    /// Why the stream cannot be trusted.
    pub diverged: Option<&'static str>,
}

impl StreamGuard {
    /// Chunks still waiting for a gap that was never filled.
    pub fn missing(&self) -> usize {
        self.pending.len()
    }

    /// The new text to pass on ("" when the chunk adds nothing yet).
    pub fn feed(&mut self, chunk: &Delta) -> String {
        if self.diverged.is_some() {
            return String::new();
        }
        let s: Vec<char> = chunk.text.chars().collect();
        let Some((offset, attempt)) = chunk.at else {
            self.got.extend(s);
            return self.emit();
        };
        if attempt < self.attempt {
            self.repeats += 1; // a late chunk from an attempt that was replaced
            return String::new();
        }
        if attempt > self.attempt {
            self.attempt = attempt;
            self.restarts += 1;
            self.got.clear();
            self.pending.clear();
        }
        let Ok(o) = usize::try_from(offset) else {
            return self.stop("a chunk with a negative offset");
        };
        let have = self.got.len();
        if o + s.len() <= have {
            if self.got[o..o + s.len()] != s[..] {
                return self.stop(DIFFERS);
            }
            self.repeats += 1;
            return String::new();
        }
        if o > have {
            match self.pending.get(&o) {
                Some(p) if *p != s => return self.stop(DIFFERS),
                Some(_) => self.repeats += 1,
                None if self.pending.len() >= MAX_PENDING => return self.stop("too many chunks out of order"),
                None => {
                    self.pending.insert(o, s);
                    self.reordered += 1;
                }
            }
            return String::new();
        }
        if !self.join(o, &s) {
            return self.stop(DIFFERS);
        }
        while let Some(first) = self.pending.first_entry() {
            if *first.key() > self.got.len() {
                break;
            }
            let (o, s) = first.remove_entry();
            if !self.join(o, &s) {
                return self.stop(DIFFERS);
            }
        }
        self.emit()
    }

    /// Put `s` at `o` (no gap before it); false when it disagrees with what
    /// is there already.
    fn join(&mut self, o: usize, s: &[char]) -> bool {
        let shared = s.len().min(self.got.len() - o);
        if self.got[o..o + shared] != s[..shared] {
            return false;
        }
        self.got.extend_from_slice(&s[shared..]);
        true
    }

    /// The part of this attempt beyond what already ran, once this attempt
    /// agrees with everything that ran.
    fn emit(&mut self) -> String {
        let n = self.text.len().min(self.got.len());
        if self.text[..n] != self.got[..n] {
            return self.stop(RESTARTED);
        }
        let new = self.got[n..].to_vec();
        self.text.extend(&new);
        new.into_iter().collect()
    }

    fn stop(&mut self, why: &'static str) -> String {
        self.diverged = Some(why);
        self.pending.clear();
        String::new()
    }
}
