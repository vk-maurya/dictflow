//! 19 / 20 / 30 minute recording policy (Wispr Flow session warning).
//!
//! Always warn at 19:00. Hard stop at 20:00 when `session_cap` is on (the
//! default). Regardless of the setting, a take is always finished at 30:00 so
//! the in-memory capture buffer can never grow without bound.

pub const WARN_SECS: f64 = 19.0 * 60.0;
pub const CAP_SECS: f64 = 20.0 * 60.0;
/// Hard ceiling independent of `session_cap`. Must match
/// `audio::MAX_CAPTURE_SECS`.
pub const HARD_CAP_SECS: f64 = 30.0 * 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionTick {
    None,
    Warn,
    /// Normal 20-minute cap: finish and keep the take.
    Cap,
    /// 30-minute ceiling: finish and keep the take, with a warning to the UI.
    HardCap,
}

/// Decide what the live ticker should do this interval.
pub fn session_tick(elapsed_secs: f64, already_warned: bool, cap_enabled: bool) -> SessionTick {
    if elapsed_secs >= HARD_CAP_SECS {
        return SessionTick::HardCap;
    }
    if elapsed_secs >= CAP_SECS && cap_enabled {
        return SessionTick::Cap;
    }
    if elapsed_secs >= WARN_SECS && !already_warned {
        return SessionTick::Warn;
    }
    SessionTick::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_warn_is_none() {
        assert_eq!(session_tick(WARN_SECS - 1.0, false, false), SessionTick::None);
        assert_eq!(session_tick(0.0, false, true), SessionTick::None);
    }

    #[test]
    fn at_warn_fires_once() {
        assert_eq!(session_tick(WARN_SECS, false, false), SessionTick::Warn);
        assert_eq!(session_tick(WARN_SECS + 30.0, true, false), SessionTick::None);
    }

    #[test]
    fn cap_off_stays_none_until_the_hard_cap() {
        assert_eq!(session_tick(CAP_SECS, true, false), SessionTick::None);
        assert_eq!(session_tick(21.0 * 60.0, true, false), SessionTick::None);
        assert_eq!(
            session_tick(HARD_CAP_SECS - 1.0, true, false),
            SessionTick::None
        );
    }

    #[test]
    fn hard_cap_stops_even_with_the_cap_off() {
        assert_eq!(
            session_tick(HARD_CAP_SECS, true, false),
            SessionTick::HardCap
        );
        assert_eq!(
            session_tick(HARD_CAP_SECS + 5.0, true, false),
            SessionTick::HardCap
        );
        // With the cap on, 20 minutes fires first.
        assert_eq!(session_tick(CAP_SECS, true, true), SessionTick::Cap);
    }

    #[test]
    fn cap_on_at_twenty_stops() {
        assert_eq!(session_tick(CAP_SECS, true, true), SessionTick::Cap);
        assert_eq!(session_tick(CAP_SECS, false, true), SessionTick::Cap);
    }

    #[test]
    fn warn_still_fires_before_cap() {
        assert_eq!(session_tick(WARN_SECS, false, true), SessionTick::Warn);
    }
}
