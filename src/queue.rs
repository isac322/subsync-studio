use crate::{
    media,
    model::Media,
    project::{Files, Settings},
    work::{Event, Job, Preview},
};
use std::{
    path::PathBuf,
    sync::{atomic::Ordering, mpsc::TryRecvError},
    time::Instant,
};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Stage {
    Missing,
    Idle,
    Waiting,
    Inspecting,
    Analyzing,
    Ready,
    PendingSave,
    Saving,
    Saved,
    Failed,
    Cancelled,
}
impl Stage {
    pub fn running(self) -> bool {
        matches!(self, Self::Inspecting | Self::Analyzing | Self::Saving)
    }
    pub fn pending(self) -> bool {
        matches!(self, Self::Waiting | Self::PendingSave)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => "파일 필요",
            Self::Idle => "분석 준비",
            Self::Waiting => "대기 중",
            Self::Inspecting => "트랙 확인",
            Self::Analyzing => "분석 중",
            Self::Ready => "확인 가능",
            Self::PendingSave => "저장 대기",
            Self::Saving => "저장 중",
            Self::Saved => "저장 완료",
            Self::Failed => "확인 필요",
            Self::Cancelled => "취소됨",
        }
    }
}

/// A place the user must check because the video and its subtitles follow different edits.
pub struct Issue {
    /// The video has footage without subtitles, rather than subtitles without footage.
    pub missing: bool,
    pub seconds: f64,
    pub text: String,
}

pub struct Entry {
    pub id: usize,
    pub files: Files,
    pub stage: Stage,
    pub media: Option<Media>,
    pub audio: usize,
    pub preview: Option<Preview>,
    pub position: f64,
    pub delay: i64,
    pub phase: String,
    pub fraction: f32,
    pub displayed: f32,
    pub error: Option<String>,
    pub output: Option<PathBuf>,
    pub started: Instant,
    pub prefs: Settings,
    pub manual_track: bool,
    requested: bool,
    worker: Option<Job>,
}
impl Entry {
    pub fn new(id: usize, files: Files, prefs: &Settings) -> Self {
        let stage = if files.video.is_some() {
            Stage::Waiting
        } else {
            Stage::Missing
        };
        Self {
            id,
            files,
            stage,
            media: None,
            audio: 0,
            preview: None,
            position: 0.,
            delay: 0,
            phase: String::new(),
            fraction: 0.,
            displayed: 0.,
            error: None,
            output: None,
            started: Instant::now(),
            prefs: prefs.clone(),
            manual_track: false,
            requested: false,
            worker: None,
        }
    }
    pub fn name(&self) -> String {
        self.files
            .video
            .as_ref()
            .or(self.files.subtitle.as_ref())
            .and_then(|p| p.file_stem())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    pub fn locked(&self) -> bool {
        self.stage.running() || self.stage == Stage::PendingSave
    }
    pub fn stopping(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|j| j.cancel.load(Ordering::Relaxed))
    }
    pub fn issues(&self) -> Vec<Issue> {
        // Smaller steps are within the timing error of the audio comparison.
        const NOTABLE_MS: i64 = 500;
        let Some(preview) = &self.preview else {
            return Vec::new();
        };
        let clock = |ms: i64| {
            let time = (ms + self.delay).max(0) / 1000;
            format!("{}:{:02}:{:02}", time / 3600, time / 60 % 60, time % 60)
        };
        let unsure = preview.analysis.unsure.iter().map(|part| Issue {
            missing: false,
            seconds: ((part.start + self.delay) as f64 / 1000.).max(0.),
            text: format!(
                "{}~{} 구간은 음성과 뚜렷하게 맞지 않습니다. 자막 시간을 확인하세요.",
                clock(part.start),
                clock(part.end),
            ),
        });
        let mut issues: Vec<_> = preview
            .analysis
            .cuts
            .iter()
            .filter(|cut| cut.change_ms.abs() >= NOTABLE_MS || !cut.dropped.is_empty())
            .map(|cut| {
                let seconds = ((cut.at + self.delay) as f64 / 1000.).max(0.);
                let time = clock(cut.at);
                let length = cut.change_ms.abs() as f64 / 1000.;
                let length = if length < 60. {
                    format!("{length:.1}초")
                } else {
                    let length = length.round() as i64;
                    format!("{}분 {}초", length / 60, length % 60)
                };
                let missing = cut.change_ms > 0;
                let text = if missing {
                    format!("{time} 이후 영상이 {length} 더 깁니다. 자막이 없는 대사가 있을 수 있습니다.")
                } else if cut.dropped.is_empty() {
                    format!("{time} 이후 자막이 {length} 더 깁니다. 이 부근의 자막을 확인하세요.")
                } else {
                    // Only lines next to the cut can be dropped by mistake, so long lists keep
                    // both ends.
                    const ENDS: usize = 5;
                    let dropped = &cut.dropped;
                    let lines = if dropped.len() <= 2 * ENDS {
                        dropped.join(" / ")
                    } else {
                        format!(
                            "{} / … / {}",
                            dropped[..ENDS].join(" / "),
                            dropped[dropped.len() - ENDS..].join(" / "),
                        )
                    };
                    format!(
                        "{time} 이후 자막이 {length} 더 깁니다. 영상에 없는 장면의 자막 {}개를 뺐습니다: {}",
                        dropped.len(),
                        lines.replace('\n', " "),
                    )
                };
                Issue {
                    missing,
                    seconds,
                    text,
                }
            })
            .chain(unsure)
            .collect();
        issues.sort_by(|a, b| a.seconds.total_cmp(&b.seconds));
        issues
    }
    /// Whether an unsaved result may leave dialogue without subtitles.
    pub fn missing_subtitles(&self) -> bool {
        self.stage == Stage::Ready && self.issues().iter().any(|issue| issue.missing)
    }
    /// Whether the result can be saved without the user looking at it first.
    pub fn batch_ready(&self) -> bool {
        self.stage == Stage::Ready
            && self.preview.as_ref().is_some_and(|preview| {
                preview.analysis.cuts.is_empty() && preview.analysis.unsure.is_empty()
            })
    }
    pub fn can_save(&self) -> bool {
        self.preview.is_some() && !self.locked() && !self.stage.pending()
    }
    pub fn cancel(&mut self) {
        if let Some(w) = &self.worker {
            w.cancel.store(true, Ordering::Relaxed);
        } else if self.stage.pending() {
            self.stage = Stage::Cancelled;
            self.output = None;
        }
    }
    pub fn reanalyze(&mut self, prefs: &Settings, track: Option<usize>) -> bool {
        if self.locked() || !self.files.complete() {
            return false;
        }
        if let Some(i) = track {
            if self.media.as_ref().is_none_or(|m| i >= m.audio.len()) {
                return false;
            }
            self.audio = i;
            self.manual_track = true;
        }
        if !self.manual_track
            && let Some(media) = &self.media
        {
            self.audio = prefs.choose(&media.audio);
        }
        self.prefs = prefs.clone();
        self.preview = None;
        self.delay = 0;
        self.position = 0.;
        self.error = None;
        self.output = None;
        self.requested = true;
        self.stage = Stage::Waiting;
        true
    }
    pub fn save(&mut self, path: PathBuf, prefs: &Settings) {
        if !self.can_save() {
            return;
        }
        self.error = None;
        if path.exists() {
            self.fail("같은 이름의 파일이 있습니다. 다른 이름으로 저장해 주세요.".into());
            return;
        }
        self.output = Some(path);
        self.prefs = prefs.clone();
        self.stage = Stage::PendingSave;
    }
    fn fail(&mut self, error: String) {
        self.stage = Stage::Failed;
        self.error = Some(error);
        self.output = None;
    }
    fn start(&mut self) {
        self.started = Instant::now();
        self.fraction = 0.;
        self.displayed = 0.;
        self.error = None;
        let Some(video) = self.files.video.as_ref() else {
            self.stage = Stage::Missing;
            return;
        };
        let Some(m) = &self.media else {
            self.stage = Stage::Inspecting;
            self.phase = "영상 트랙 확인 중".into();
            let video = video.clone();
            let tools = self.prefs.tools.clone();
            self.worker = Some(Job::start(move |_, cancel| {
                Ok(Event::Inspected(media::inspect(&video, &tools, cancel)?))
            }));
            return;
        };
        if self.stage == Stage::PendingSave {
            self.stage = Stage::Saving;
            self.phase = "새 MKV 만드는 중".into();
            self.worker = Some(Job::export(
                video,
                self.output.clone().unwrap(),
                m,
                self.preview.as_ref().unwrap(),
                self.delay,
                self.prefs.clone(),
            ));
        } else if let Some(sub) = &self.files.subtitle {
            let Some(audio) = m.audio.get(self.audio) else {
                self.fail("분석 가능한 오디오가 없습니다.".into());
                return;
            };
            self.stage = Stage::Analyzing;
            self.phase = "자막 읽는 중".into();
            self.worker = Some(Job::analyze(
                video.clone(),
                sub.clone(),
                m.clone(),
                audio.clone(),
                self.prefs.clone(),
            ));
        } else {
            self.stage = Stage::Missing;
        }
    }
    pub fn poll(&mut self, motion: bool) -> bool {
        let Some(job) = &self.worker else {
            return false;
        };
        let mut changed = false;
        loop {
            let event = match job.events.try_recv() {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    Event::Error("작업이 예기치 않게 종료되었습니다.".into())
                }
            };
            changed = true;
            if let Event::Progress(f, s) = event {
                self.fraction = f.clamp(0., 1.);
                self.phase = s;
                continue;
            }
            let cancelled = job.cancel.load(Ordering::Relaxed);
            self.worker = None;
            if cancelled && !matches!(event, Event::Saved(_)) {
                self.stage = Stage::Cancelled;
                self.output = None;
                return true;
            }
            match event {
                Event::Inspected(m) => {
                    self.audio = self.prefs.choose(&m.audio);
                    self.media = Some(m);
                    self.stage = if !self.files.complete() {
                        Stage::Missing
                    } else if self.prefs.auto_analyze || self.requested {
                        Stage::Waiting
                    } else {
                        Stage::Idle
                    };
                }
                Event::Ready(p) => {
                    self.position = (p.analysis.cues[0].start as f64 / 1000. - 1.).max(0.);
                    self.preview = Some(p);
                    self.stage = Stage::Ready;
                    if self.prefs.auto_save && self.batch_ready() {
                        let prefs = self.prefs.clone();
                        self.save(prefs.output(self.files.video.as_ref().unwrap()), &prefs);
                    }
                }
                Event::Saved(path) => {
                    self.output = Some(path);
                    self.stage = Stage::Saved;
                }
                Event::Error(e) => self.fail(e),
                Event::Progress(..) => unreachable!(),
            }
            return true;
        }
        if self.fraction != self.displayed {
            let diff = self.fraction - self.displayed;
            self.displayed = if motion && diff > 0.002 {
                self.displayed + diff * 0.42
            } else {
                self.fraction
            };
            changed = true;
        }
        changed
    }
}

pub fn schedule(entries: &mut [Entry], capacity: usize) -> bool {
    // Probe one file ahead, so waiting items expose their audio selection.
    let mut probing = entries.iter().any(|e| e.stage == Stage::Inspecting);
    let mut active = entries
        .iter()
        .filter(|e| matches!(e.stage, Stage::Analyzing | Stage::Saving))
        .count();
    let mut writing = entries.iter().any(|e| e.stage == Stage::Saving);
    let mut changed = false;
    // Admit one writer at a time. Readers can fill the remaining slots.
    for entry in entries {
        if !entry.stage.pending() || (writing && entry.stage == Stage::PendingSave) {
            continue;
        }
        if entry.media.is_none() {
            if !probing {
                entry.start();
                probing = true;
                changed = true;
            }
            continue;
        }
        if active >= capacity {
            continue;
        }
        entry.start();
        changed = true;
        writing |= entry.stage == Stage::Saving;
        active += usize::from(entry.stage.running());
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id: usize) -> Entry {
        Entry::new(
            id,
            Files {
                video: Some(format!("{id}.mkv").into()),
                subtitle: Some(format!("{id}.srt").into()),
            },
            &Settings::default(),
        )
    }
    #[test]
    fn running_tracks_and_queued_exports_are_immutable() {
        let mut e = entry(1);
        for state in [
            Stage::Inspecting,
            Stage::Analyzing,
            Stage::Saving,
            Stage::PendingSave,
        ] {
            e.stage = state;
            assert!(e.locked());
            assert!(!e.reanalyze(&Settings::default(), None));
            assert_eq!(e.stage, state);
        }
        e.cancel();
        assert_eq!(e.stage, Stage::Cancelled);
        assert!(e.reanalyze(&Settings::default(), None));
        assert_eq!(e.stage, Stage::Waiting);
    }
    #[test]
    fn paused_queue_keeps_manual_track_and_running_job_rejects_switch() {
        let mut entries = [entry(1)];
        let audio = (0..2)
            .map(|index| crate::model::Audio {
                name: format!("Track {index}"),
                index,
                language: "eng".into(),
                default: index == 0,
            })
            .collect();
        entries[0].media = Some(Media {
            duration_ms: 3000,
            audio,
            tracks: vec![],
            chapters: serde_json::Value::Null,
        });
        assert!(entries[0].reanalyze(&Settings::default(), Some(1)));
        assert!(!schedule(&mut entries, 0));
        assert_eq!(entries[0].stage, Stage::Waiting);
        entries[0].stage = Stage::Analyzing;
        assert!(!entries[0].reanalyze(&Settings::default(), Some(0)));
        assert_eq!(entries[0].audio, 1);
    }
    #[test]
    fn shrinking_capacity_never_preempts_and_cancelled_items_stay_skipped() {
        let mut entries = [entry(1), entry(2), entry(3)];
        entries[0].stage = Stage::Analyzing;
        entries[1].cancel();
        entries[2].media = Some(Media {
            duration_ms: 3000,
            audio: vec![],
            tracks: vec![],
            chapters: serde_json::Value::Null,
        });
        assert!(!schedule(&mut entries, 1));
        assert_eq!(entries[0].stage, Stage::Analyzing);
        assert_eq!(entries[1].stage, Stage::Cancelled);
        assert_eq!(entries[2].stage, Stage::Waiting);
    }
}
