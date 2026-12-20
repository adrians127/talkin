use super::*;
use serde_json::Value;
use VideoQuality::*;

const DETAIL: [(u16, u16); 6] = [
    (1440, 120),
    (1440, 60),
    (1440, 30),
    (1080, 30),
    (720, 30),
    (720, 15),
];
const MOTION: [(u16, u16); 6] = [
    (1440, 120),
    (1080, 120),
    (1080, 60),
    (720, 60),
    (720, 30),
    (720, 15),
];

#[derive(Clone, Debug)]
pub(super) struct Target {
    pub preferences: VideoPreferences,
    pub codec: VideoCodec,
    level: usize,
    pub reason: &'static str,
}
impl Target {
    pub fn select(
        preferences: VideoPreferences,
        available: &[VideoCodec],
        previous: Option<&Self>,
    ) -> Option<Self> {
        let codec = match preferences.codec {
            VideoCodec::Auto => previous
                .filter(|p| {
                    p.preferences.codec == VideoCodec::Auto
                        && p.preferences.quality != preferences.quality
                })
                .map(|p| p.codec)
                .or_else(|| automatic(available).next())?,
            forced if available.contains(&forced) => forced,
            _ => return None,
        };
        let level = previous
            .filter(|p| p.preferences.quality == preferences.quality)
            .map_or(0, |p| p.level);
        Some(Self {
            preferences,
            codec,
            level,
            reason: "selection",
        })
    }
    pub fn manual(&self) -> bool {
        !matches!(self.preferences.quality, Readability | Motion)
    }
    pub fn profile(&self) -> VideoProfile {
        let (height, fps) = match self.preferences.quality {
            Readability => DETAIL[self.level],
            Motion => MOTION[self.level],
            P1440x120 => (1440, 120),
            P1440x60 => (1440, 60),
            P1080x120 => (1080, 120),
            P1080x60 => (1080, 60),
            P1080x30 => (1080, 30),
            P720x60 => (720, 60),
        };
        VideoProfile {
            height,
            fps,
            codec: self.codec,
        }
    }
}
fn automatic(available: &[VideoCodec]) -> impl Iterator<Item = VideoCodec> + '_ {
    VideoCodec::ALL
        .into_iter()
        .take(3)
        .filter(|c| available.contains(c))
}

#[derive(Default)]
pub(super) struct Adapt {
    streak: i8,
    last: Option<(u64, f64)>,
}
impl Adapt {
    pub fn sample(
        &mut self,
        current: &Target,
        available: &[VideoCodec],
        report: &Value,
    ) -> Option<Target> {
        let video = &report["videoOut"];
        let counters = video["encoded"]
            .as_u64()
            .zip(video["totalEncodeMs"].as_f64());
        let delta = counters.zip(self.last).and_then(|((n, t), (old, time))| {
            (n > old && t >= time).then(|| (t - time) / (n - old) as f64)
        });
        self.last = counters;
        let network = report["audioIn"]["jitterMs"]
            .as_f64()
            .is_some_and(|x| x > 20.)
            || report["rttMs"].as_f64().is_some_and(|x| x > 80.);
        let encoder = delta.is_some_and(|ms| ms > 1000. / current.profile().fps as f64);
        self.streak = if network || encoder {
            self.streak.max(0) + 1
        } else if delta.is_some() {
            self.streak.min(0) - 1
        } else {
            0
        };
        let mut next = current.clone();
        if self.streak >= 3 {
            self.streak = 0;
            if !network && current.preferences.codec == VideoCodec::Auto {
                if let Some(codec) = automatic(available)
                    .skip_while(|c| *c != current.codec)
                    .nth(1)
                {
                    next.codec = codec;
                    next.reason = "encoder";
                    return Some(next);
                }
            }
            if current.manual() || current.level == 5 {
                return None;
            }
            next.level += 1;
            next.reason = if network { "network" } else { "encoder" };
        } else if self.streak <= -12 && current.level > 0 {
            self.streak = 0;
            next.level -= 1;
            next.reason = "recovery";
        } else {
            self.streak = self.streak.max(-12);
            return None;
        }
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use VideoCodec::*;
    fn target(quality: VideoQuality, codec: VideoCodec) -> Target {
        Target::select(VideoPreferences { quality, codec }, &VideoCodec::ALL, None).unwrap()
    }
    #[test]
    fn independent_ladders_recover_one_rung() {
        for (mode, steps) in [(Motion, MOTION), (Readability, DETAIL)] {
            let mut a = Adapt::default();
            let mut t = target(mode, Vp9);
            let other = target(mode, Auto);
            for (height, fps) in steps {
                assert_eq!(
                    t.profile(),
                    VideoProfile {
                        height,
                        fps,
                        codec: Vp9
                    }
                );
                for i in 0..3 {
                    if let Some(next) = a.sample(&t, &VideoCodec::ALL, &json!({"rttMs":81})) {
                        assert_eq!(i, 2);
                        t = next;
                    }
                }
            }
            assert_eq!(other.level, 0);
            for n in 0..=12 {
                let result = a.sample(
                    &t,
                    &VideoCodec::ALL,
                    &json!({"videoOut":{"encoded":n,"totalEncodeMs":n}}),
                );
                assert_eq!(result.map(|t| t.level), (n == 12).then_some(4));
            }
        }
    }
    #[test]
    fn encoder_uses_frame_deltas_and_respects_both_locks() {
        let overload = |t: Target, ms: u32| {
            let mut a = Adapt::default();
            (0..4).find_map(|n| {
                a.sample(
                    &t,
                    &VideoCodec::ALL,
                    &json!({"videoOut":{"encoded":100+n,"totalEncodeMs":100+n*ms}}),
                )
            })
        };
        assert_eq!(overload(target(P1440x120, Auto), 9).unwrap().codec, Vp9);
        assert!(overload(target(P1080x60, Auto), 9).is_none());
        assert!(overload(target(P1440x120, Av1), 30).is_none());
        assert_eq!(overload(target(Motion, Av1), 10).unwrap().level, 1);
        let mut last = target(Motion, Auto);
        last.codec = H264;
        assert_eq!(overload(last, 10).unwrap().level, 1);
        assert!(Target::select(VideoPreferences::default(), &[H265], None).is_none());
    }
}
