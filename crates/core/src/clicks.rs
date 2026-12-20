//! Double-click detection in software.
//!
//! For knobs that send a double press as two ordinary clicks. (The AIMOS knob doesn't: it
//! handles a fast double press itself by switching layers, see `controller`.) The price is
//! latency: while detection is on, a single click can only be acted on once the window has
//! passed without a second press. That's why it's off by default
//! (`picker.software_double_click`, see `Engine::wants_double_click`).
//!
//! Times are plain milliseconds from any monotonic clock, so tests can use made-up numbers.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    Single,
    Double,
}

#[derive(Debug, Clone)]
pub struct ClickResolver {
    window_ms: u64,
    pending: Option<u64>,
}

impl ClickResolver {
    pub fn new(window_ms: u64) -> Self {
        ClickResolver {
            window_ms,
            pending: None,
        }
    }

    pub fn window_ms(&self) -> u64 {
        self.window_ms
    }

    /// A press arrived. Returns what is now certain: possibly a late `Single` for an earlier
    /// press whose timer never fired, and `Double` when this press completes a pair.
    pub fn press(&mut self, now_ms: u64) -> Vec<Resolved> {
        match self.pending.take() {
            Some(t) if now_ms.saturating_sub(t) <= self.window_ms => vec![Resolved::Double],
            Some(_) => {
                self.pending = Some(now_ms);
                vec![Resolved::Single]
            }
            None => {
                self.pending = Some(now_ms);
                Vec::new()
            }
        }
    }

    /// When the OS layer should call [`expire`](Self::expire), if a click is waiting.
    pub fn deadline(&self) -> Option<u64> {
        self.pending.map(|t| t + self.window_ms)
    }

    /// The window has passed: a waiting press becomes a single click.
    pub fn expire(&mut self, now_ms: u64) -> Option<Resolved> {
        match self.pending {
            Some(t) if now_ms >= t + self.window_ms => {
                self.pending = None;
                Some(Resolved::Single)
            }
            _ => None,
        }
    }

    /// Resolve a waiting press immediately (e.g. the knob was turned in between).
    pub fn flush(&mut self) -> Option<Resolved> {
        self.pending.take().map(|_| Resolved::Single)
    }

    /// Drop a waiting press without acting on it (e.g. on pause).
    pub fn cancel(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_click_after_window() {
        let mut r = ClickResolver::new(450);
        assert!(r.press(1000).is_empty());
        assert_eq!(r.deadline(), Some(1450));
        assert_eq!(r.expire(1449), None);
        assert_eq!(r.expire(1450), Some(Resolved::Single));
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn double_click_inside_window() {
        let mut r = ClickResolver::new(450);
        r.press(1000);
        assert_eq!(r.press(1450), vec![Resolved::Double]);
        assert_eq!(r.expire(5000), None, "nothing left waiting");
    }

    #[test]
    fn late_second_press_is_two_singles() {
        let mut r = ClickResolver::new(450);
        r.press(1000);
        // The timer was missed; the next press settles the first as a single.
        assert_eq!(r.press(1600), vec![Resolved::Single]);
        assert_eq!(r.expire(2050), Some(Resolved::Single));
    }

    #[test]
    fn three_quick_presses_are_double_then_pending() {
        let mut r = ClickResolver::new(450);
        r.press(0);
        assert_eq!(r.press(100), vec![Resolved::Double]);
        assert!(r.press(200).is_empty());
        assert_eq!(r.expire(650), Some(Resolved::Single));
    }

    #[test]
    fn flush_and_cancel() {
        let mut r = ClickResolver::new(450);
        r.press(0);
        assert_eq!(r.flush(), Some(Resolved::Single));
        r.press(10);
        r.cancel();
        assert_eq!(r.expire(10_000), None);
    }
}
