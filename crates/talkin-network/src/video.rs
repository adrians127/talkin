use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum VideoQuality {
    #[default]
    Readability,
    Motion,
    P1440x120,
    P1440x60,
    P1080x120,
    P1080x60,
    P1080x30,
    P720x60,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum VideoCodec {
    #[default]
    Auto,
    Av1,
    Vp9,
    H264,
    H265,
}
impl VideoCodec {
    pub const ALL: [Self; 4] = [Self::Av1, Self::Vp9, Self::H264, Self::H265];
    pub fn from_mime(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().trim_start_matches("video/") {
            "av1" => Some(Self::Av1),
            "vp9" => Some(Self::Vp9),
            "h264" => Some(Self::H264),
            "h265" | "hevc" => Some(Self::H265),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct VideoPreferences {
    pub quality: VideoQuality,
    pub codec: VideoCodec,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct VideoProfile {
    pub height: u16,
    pub fps: u16,
    pub codec: VideoCodec,
}
