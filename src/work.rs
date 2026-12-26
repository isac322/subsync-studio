use crate::{media, model::*, project::Settings, sync};
use anyhow::{ensure, Result};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

fn report_progress(tx: Sender<Event>) -> impl Fn(f32, &str) + Send + Sync {
    let last = Mutex::new(None::<(Instant, f32, String)>);
    move |fraction, phase| {
        let mut last = last.lock().expect("progress lock");
        let now = Instant::now();
        let mut fraction = fraction;
        if let Some((sent, previous, previous_phase)) = last.as_ref() {
            // A rejected sample fit starts a separate full-length analysis.
            if phase != "전체 분석" {
                fraction = fraction.max(*previous);
            }
            if phase == previous_phase.as_str()
                && (fraction == *previous
                    || (fraction < 1.0 && now.duration_since(*sent) < Duration::from_millis(75)))
            {
                return;
            }
        }
        match last.as_mut() {
            Some((sent, previous, previous_phase)) => {
                *sent = now;
                *previous = fraction;
                if previous_phase.as_str() != phase {
                    phase.clone_into(previous_phase);
                }
            }
            None => *last = Some((now, fraction, phase.to_owned())),
        }
        let _ = tx.send(Event::Progress(fraction, phase.to_owned()));
    }
}

pub struct Preview {
    pub analysis: Analysis,
    pub subtitles: tempfile::TempPath,
    pub used_reference: bool,
}

pub enum Event {
    Progress(f32, String),
    Inspected(Media),
    Ready(Preview),
    Saved(PathBuf),
    Error(String),
}

pub struct Job {
    pub events: Receiver<Event>,
    pub cancel: Arc<AtomicBool>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl Job {
    pub fn start(
        f: impl FnOnce(Sender<Event>, &AtomicBool) -> Result<Event> + Send + 'static,
    ) -> Self {
        let (send, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        thread::spawn(move || {
            let event = f(send.clone(), &flag).unwrap_or_else(|e| Event::Error(format!("{e:#}")));
            let _ = send.send(event);
        });
        Self { events, cancel }
    }
    pub fn analyze(
        video: PathBuf,
        subtitle: PathBuf,
        media: Media,
        audio: Audio,
        prefs: Settings,
    ) -> Self {
        Self::start(move |tx, cancel| {
            let cues = media::read_srt(&subtitle)?;
            let progress = report_progress(tx);
            let (analysis, used_reference) = sync::analyze(
                &video,
                &audio,
                &media,
                cues,
                prefs.use_reference,
                &prefs.tools,
                Task {
                    progress: &progress,
                    cancel,
                },
            )?;
            let subtitles = media::temporary_srt(&analysis.cues)?;
            Ok(Event::Ready(Preview {
                analysis,
                subtitles,
                used_reference,
            }))
        })
    }
    pub fn export(
        video: &Path,
        output: PathBuf,
        media: &Media,
        preview: &Preview,
        delay: i64,
        prefs: Settings,
    ) -> Self {
        let video = video.to_owned();
        let media = media.clone();
        let mut cues = preview.analysis.cues.clone();
        Self::start(move |tx, cancel| {
            for cue in &mut cues {
                cue.start += delay;
                cue.end += delay;
                ensure!(
                    cue.start >= 0 && cue.end <= media.duration_ms,
                    "자막이 영상 범위를 벗어납니다. 미세 조정을 줄여 주세요."
                );
            }
            let progress = report_progress(tx);
            media::merge(
                &video,
                &output,
                &media,
                &cues,
                &prefs.meta,
                &prefs.tools,
                Task {
                    progress: &progress,
                    cancel,
                },
            )?;
            Ok(Event::Saved(output))
        })
    }
}
