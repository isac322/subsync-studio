use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct Tools {
    pub ffmpeg: String,
    pub ffprobe: String,
    pub mkvmerge: String,
    pub mkvextract: String,
    pub mpv: String,
}
impl Default for Tools {
    fn default() -> Self {
        Self {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            mkvmerge: "mkvmerge".into(),
            mkvextract: "mkvextract".into(),
            mpv: String::new(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Media {
    pub duration_ms: i64,
    pub audio: Vec<Audio>,
    pub tracks: Vec<Value>,
    pub chapters: Value,
}
#[derive(Clone, Debug)]
pub struct Audio {
    pub name: String,
    pub language: String,
    pub default: bool,
    pub index: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub start: i64,
    pub end: i64,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct Analysis {
    pub cues: Vec<Cue>,
    pub scale: f64,
    pub shift_ms: i64,
    /// Places where the offset changes, when the subtitles follow another edit.
    pub cuts: Vec<Cut>,
    /// Parts of the video, in milliseconds, whose speech does not confirm their offset.
    pub unsure: Vec<std::ops::Range<i64>>,
    pub residuals: Vec<i64>,
}
/// A difference between the video and the edit its subtitles were made for.
#[derive(Clone, Debug)]
pub struct Cut {
    /// The end of the cue before the cut, in video time.
    pub at: i64,
    /// The offset that replaces the previous one.
    pub shift_ms: i64,
    /// Positive when the video has extra footage, negative when it lacks some.
    pub change_ms: i64,
    /// Lines from footage the video lacks, which have no place in it.
    pub dropped: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Metadata {
    pub language: String,
    pub name: String,
    pub default: bool,
    pub forced: bool,
    pub sdh: bool,
}
impl Default for Metadata {
    fn default() -> Self {
        Self {
            language: "kor".into(),
            name: "한국어".into(),
            default: false,
            forced: false,
            sdh: false,
        }
    }
}
pub type Progress = dyn Fn(f32, &str) + Send + Sync;

pub struct Task<'a> {
    pub progress: &'a Progress,
    pub cancel: &'a std::sync::atomic::AtomicBool,
}
