//! Local authority for the single active stage. Network preferences cannot grant CPU access.
use super::*;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scope {
    Send(Uuid),
    Receive(Uuid, Uuid),
}
#[derive(Default, Debug, PartialEq, Eq)]
enum State {
    #[default]
    Hardware,
    Pending(String),
    Software,
    Denied,
}
#[derive(Default)]
pub(crate) struct Recovery {
    scope: Option<Scope>,
    state: State,
    gate: (u8, u8, u32),
}
pub(crate) fn low() -> VideoPreferences {
    VideoPreferences {
        quality: VideoQuality::P1080x30,
        codec: VideoCodec::H264,
    }
}
impl Recovery {
    pub fn pending(&self) -> Option<String> {
        match &self.state {
            State::Pending(id) => Some(id.clone()),
            _ => None,
        }
    }
    pub fn software(&self) -> bool {
        self.state == State::Software
    }
    pub fn denied(&self) -> bool {
        self.state == State::Denied
    }
    pub fn decide(&mut self, token: &str, allow: bool) -> Option<Scope> {
        if self.pending().as_deref() != Some(token) {
            return None;
        }
        self.state = if allow {
            State::Software
        } else {
            State::Denied
        };
        self.scope
    }
    pub fn update(
        &mut self,
        scope: Option<Scope>,
        ssrc: Option<u32>,
        low_ready: bool,
        failed: bool,
    ) -> Option<(u8, u8, u32)> {
        let changed = self.scope != scope;
        if changed {
            self.scope = scope;
            self.state = State::Hardware;
        } else if scope.is_some() && failed && self.gate != (0, 0, 0) {
            match self.state {
                State::Hardware => self.state = State::Pending(Uuid::new_v4().to_string()),
                State::Software if self.gate.0 == 8 || self.gate.1 == 8 => {
                    self.state = State::Denied
                }
                _ => {}
            }
        }
        let mode = match self.state {
            State::Hardware => 7,
            State::Software => 8,
            _ => 0,
        };
        let gate = match scope {
            Some(Scope::Send(_)) => (mode, 0, 0),
            Some(Scope::Receive(_, _))
                if mode != 0 && (mode != 8 || low_ready) && ssrc.is_some_and(|s| s != 0) =>
            {
                (0, mode, ssrc.unwrap())
            }
            _ => (0, 0, 0),
        };
        if !changed && self.gate == gate {
            return None;
        }
        self.gate = gate;
        Some(gate)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_matching_local_choice_can_resume_a_failed_stream() {
        let mut r = Recovery::default();
        let a = Some(Scope::Receive(Uuid::new_v4(), Uuid::new_v4()));
        assert_eq!(r.update(a, Some(12), false, false), Some((0, 7, 12)));
        assert_eq!(r.update(a, Some(12), false, true), Some((0, 0, 0)));
        assert_eq!(r.decide("remote", true), None);
        let token = r.pending().unwrap();
        assert_eq!(r.decide(&token, true), a);
        assert!(r.update(a, Some(12), false, false).is_none());
        assert_eq!(r.update(a, Some(12), true, false), Some((0, 8, 12)));
        assert_eq!(r.update(None, None, false, false), Some((0, 0, 0)));
        let b = Some(Scope::Send(Uuid::new_v4()));
        assert_eq!(r.update(b, None, false, false), Some((7, 0, 0)));
        r.update(b, None, false, true);
        assert!(r.decide(&token, true).is_none());
        let next = r.pending().unwrap();
        r.decide(&next, false);
        assert!(r.denied());
        assert_eq!(r.update(a, Some(99), false, false), Some((0, 7, 99)));
        assert!(r.decide(&next, true).is_none());
    }
}
