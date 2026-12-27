use crate::{
    media::{self, ReferenceTrack, run_output},
    model::{Analysis, Audio, Cue, Cut, Media, Progress, Task, Tools},
};
use anyhow::{Context, Result, anyhow, bail};
use std::io::{BufReader, Read};
use std::ops::Range;
use std::path::Path;
use std::process::{ChildStdout, Command};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use webrtc_vad::{SampleRate, Vad, VadMode};

const FRAME_MS: i64 = 10;
const SEARCH_MS: i64 = 60_000;
const STEP_MS: i64 = 20;
const MAX_RESIDUAL_MS: i64 = 300;
const SEARCH_STEPS: usize = (2 * SEARCH_MS / STEP_MS + 1) as usize;
const VOICE_WINDOW: usize = 24;
const SAMPLE_PARTS: usize = 8;
const SAMPLE_CUES: usize = 30;
const LOCAL_MS: i64 = 2_000;
const LOCAL_STEPS: usize = (2 * LOCAL_MS / STEP_MS + 1) as usize;
const MAX_DECODERS: usize = 4;
const UNCLEAR: &str = "구간별 시간차가 다르거나 음성 시작점이 불명확해 보정할 수 없습니다.";

pub fn analyze(
    video: &Path,
    audio: &Audio,
    media: &Media,
    mut cues: Vec<Cue>,
    use_reference: bool,
    tools: &Tools,
    task: Task<'_>,
) -> Result<(Analysis, bool)> {
    let Task { progress, cancel } = task;
    check_cancel(cancel)?;
    let video = std::path::absolute(video).context("영상의 절대 경로를 확인하지 못했습니다.")?;
    let video = video.as_path();
    if media.duration_ms <= 0 {
        bail!("영상 재생 시간을 확인할 수 없습니다.");
    }
    if cues
        .iter()
        .any(|cue| cue.end <= cue.start || cue.text.trim().is_empty())
    {
        bail!("자막 내용이나 표시 시간을 확인하세요.");
    }
    if cues.len() < 80 || cues.windows(2).any(|pair| pair[0].start > pair[1].start) {
        bail!("시간순으로 정렬된 자막이 80개 이상 필요합니다.");
    }
    if cues.first().map(|cue| cue.start) == cues.last().map(|cue| cue.start) {
        bail!("자막 시간이 한 지점에 몰려 있습니다.");
    }
    let selected = if use_reference {
        media::select_reference(media, audio)?
    } else {
        None
    };
    let times: Vec<_> = cues.iter().map(|c| c.start).collect();
    if media.duration_ms > 600_000 {
        let indexed = selected
            .as_ref()
            .and_then(|track| track.indexed_starts(video, media));
        let mut fit = None;
        if let Some(reference) = &indexed {
            progress(0.015, "자막 비교");
            if let Some((scale, shift_ms)) = crate::fit::align(&times, reference, cancel) {
                let scale = (scale * 10_000_000.).round_ties_even() / 10_000_000.;
                let corrected: Vec<_> = times
                    .iter()
                    .map(|&x| scaled(x, scale).saturating_add(shift_ms))
                    .collect();
                fit = verify_samples(
                    video,
                    audio,
                    media,
                    &corrected,
                    reference,
                    tools,
                    Task { progress, cancel },
                )?
                .map(|residuals| (scale, shift_ms, residuals));
                if fit.is_none() {
                    check_cancel(cancel)?;
                    progress(0., "전체 분석");
                }
            }
        }
        // An unindexed reference needs the full pass, which extracts it alongside the audio.
        if fit.is_none() && (selected.is_none() || indexed.is_some()) {
            fit = sample_fit(
                video,
                audio,
                media,
                &times,
                indexed.as_deref().unwrap_or_default(),
                tools,
                Task { progress, cancel },
            )?;
            if fit.is_none() {
                check_cancel(cancel)?;
                progress(0., "전체 분석");
            }
        }
        if let Some((scale, shift_ms, residuals)) = fit {
            correct_cues(&mut cues, scale, shift_ms, media.duration_ms)?;
            check_cancel(cancel)?;
            progress(0.99, "분석 완료");
            return Ok((
                Analysis {
                    cues,
                    scale,
                    shift_ms,
                    cuts: Vec::new(),
                    unsure: Vec::new(),
                    residuals,
                },
                indexed.is_some(),
            ));
        }
    }
    check_cancel(cancel)?;
    let (voice, reference) = signals(
        video,
        media,
        audio,
        tools,
        selected,
        Task { progress, cancel },
    )?;
    if voice.len() < 2 * VOICE_WINDOW {
        bail!("분석할 오디오가 너무 짧습니다.");
    }
    let mut reference: Vec<_> = reference.into_iter().map(|cue| cue.start).collect();
    reference.sort_unstable();
    reference.dedup();

    let (scale, shift_ms, residuals) =
        match estimate(times.clone(), &voice, &reference, progress, cancel) {
            Ok(fit) => fit,
            Err(error) => {
                check_cancel(cancel)?;
                progress(0.97, "편집이 다른 구간 찾는 중");
                let sections = split_fit(&times, &speech_rise(&voice), cancel);
                check_cancel(cancel)?;
                let Some(sections) = sections else {
                    return Err(error);
                };
                let (cues, cuts, unsure) = correct_sections(cues, &sections, media.duration_ms)?;
                progress(0.99, "자막 시간 보정 완료");
                return Ok((
                    Analysis {
                        cues,
                        scale: 1.0,
                        shift_ms: sections[0].shift,
                        cuts,
                        unsure,
                        residuals: sections
                            .into_iter()
                            .flat_map(|section| section.residuals)
                            .collect(),
                    },
                    false,
                ));
            }
        };
    correct_cues(&mut cues, scale, shift_ms, media.duration_ms)?;
    check_cancel(cancel)?;
    progress(0.99, "자막 시간 보정 완료");
    Ok((
        Analysis {
            cues,
            scale,
            shift_ms,
            cuts: Vec::new(),
            unsure: Vec::new(),
            residuals,
        },
        !reference.is_empty(),
    ))
}

fn correct_cues(cues: &mut [Cue], scale: f64, shift: i64, duration: i64) -> Result<()> {
    for cue in cues {
        let start = scaled(cue.start, scale).checked_add(shift);
        let end = scaled(cue.end, scale).checked_add(shift);
        match (start, end) {
            (Some(start), Some(end)) if start >= 0 && start < end && end <= duration => {
                cue.start = start;
                cue.end = end;
            }
            _ => bail!("보정 후 자막 시간이 영상 범위를 벗어나거나 표시 시간이 0이 됩니다."),
        }
    }
    Ok(())
}

/// Corrected cues, the cuts between them, and the parts of the video whose offset is unsure.
type Corrected = (Vec<Cue>, Vec<Cut>, Vec<Range<i64>>);

/// Shifts each section by its own offset and removes the cues no section claims.
fn correct_sections(mut cues: Vec<Cue>, sections: &[Section], duration: i64) -> Result<Corrected> {
    for section in sections {
        correct_cues(
            &mut cues[section.cues.clone()],
            1.0,
            section.shift,
            duration,
        )?;
    }
    let mut cuts = Vec::with_capacity(sections.len() - 1);
    for pair in sections.windows(2) {
        let (before, after) = (&pair[0], &pair[1]);
        let next = cues[after.cues.start].start;
        // Missing footage can end a cue early, but never reorders the ones that remain.
        for cue in cues[before.cues.clone()].iter_mut().rev() {
            if cue.end <= next {
                break;
            }
            cue.end = next;
        }
        cuts.push(Cut {
            at: cues[before.cues.end - 1].end,
            shift_ms: after.shift,
            change_ms: after.shift - before.shift,
            dropped: cues[before.cues.end..after.cues.start]
                .iter()
                .map(|cue| cue.text.clone())
                .collect(),
        });
    }
    let unsure = sections
        .iter()
        .filter(|section| !section.clear)
        .map(|section| cues[section.cues.start].start..cues[section.cues.end - 1].end)
        .collect();
    let mut index = 0;
    cues.retain(|_| {
        let kept = sections.iter().any(|section| section.cues.contains(&index));
        index += 1;
        kept
    });
    Ok((cues, cuts, unsure))
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        bail!("분석을 취소했습니다.");
    }
    Ok(())
}

fn audio_filter(
    video: &Path,
    ordinal: usize,
    channels: Option<u64>,
    tools: &Tools,
    Task { progress, cancel }: Task<'_>,
) -> Result<&'static str> {
    // Resample against timestamp zero so a delayed audio track keeps its initial silence.
    const MONO: &str = "aresample=16000:first_pts=0";
    if matches!(channels, Some(1 | 2)) {
        return Ok(MONO);
    }

    // Channel count alone cannot distinguish layouts such as 3.0 and 2.1.
    progress(0.0, "오디오 채널 확인 중");
    let layout = run_output(
        Command::new(&tools.ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                &format!("a:{ordinal}"),
                "-show_entries",
                "stream=channel_layout",
                "-of",
                "csv=p=0",
            ])
            .arg(video),
        "오디오 채널을 확인할 수 없습니다.",
        cancel,
        |mut stdout| {
            let mut layout = String::new();
            stdout
                .read_to_string(&mut layout)
                .context("오디오 채널 정보를 읽을 수 없습니다.")?;
            Ok(layout)
        },
    )?;
    Ok(
        if ["5.1", "7.1", "3.0"]
            .iter()
            .any(|layout_name| layout.trim().starts_with(*layout_name))
        {
            "pan=mono|c0=FC,aresample=16000:first_pts=0"
        } else {
            MONO
        },
    )
}

type Sample<'a> = (&'a [i64], Range<i64>);

/// Picks the densest run of cues in each part of the film, with the audio needed to search them.
/// Expects distinct, ascending times.
fn sample_windows(times: &[i64], duration_ms: i64) -> Option<Vec<Sample<'_>>> {
    if times.len() < 2 * SAMPLE_PARTS * SAMPLE_CUES {
        return None;
    }
    let mut samples = Vec::with_capacity(SAMPLE_PARTS);
    for part in 0..SAMPLE_PARTS {
        let section =
            &times[part * times.len() / SAMPLE_PARTS..(part + 1) * times.len() / SAMPLE_PARTS];
        let run = section
            .windows(SAMPLE_CUES)
            .min_by_key(|run| run[SAMPLE_CUES - 1] - run[0])?;
        // Whole seconds keep every window on the voice frame grid.
        let start = (run[0] - SEARCH_MS).max(0) / 1000 * 1000;
        let end = (run[SAMPLE_CUES - 1] + SEARCH_MS + 1000).min(duration_ms);
        if start >= end {
            return None;
        }
        samples.push((run, start..end));
    }
    let sampled: i64 = samples
        .iter()
        .map(|(_, window)| window.end - window.start)
        .sum();
    (sampled <= duration_ms / 2).then_some(samples)
}

/// Fits timing from dialogue sampled across the film. `None` means the full audio is needed.
fn sample_fit(
    video: &Path,
    audio: &Audio,
    media: &Media,
    times: &[i64],
    reference: &[i64],
    tools: &Tools,
    Task { progress, cancel }: Task<'_>,
) -> Result<Option<(f64, i64, Vec<i64>)>> {
    let mut times = times.to_vec();
    times.dedup();
    let Some(samples) = sample_windows(&times, media.duration_ms) else {
        return Ok(None);
    };
    let (runs, windows): (Vec<_>, Vec<_>) = samples.into_iter().unzip();
    let filter = audio_filter(
        video,
        audio.index,
        media::audio_channel_count(media, audio),
        tools,
        Task { progress, cancel },
    )?;
    let Ok(voices) = read_windows(
        video,
        audio.index,
        filter,
        &windows,
        tools,
        cancel,
        &|fraction| progress(0.025 + 0.8 * fraction, "음성 확인"),
    ) else {
        check_cancel(cancel)?;
        return Ok(None);
    };
    let mut voice = vec![0; (media.duration_ms / FRAME_MS) as usize + 1];
    place_windows(&mut voice, &windows, &voices);
    let rise = speech_rise(&voice);
    let (scale, shift) = propose(&runs, &rise);
    let Some(local) = window_scores(&times, &windows, &rise, scale, shift) else {
        return Ok(None);
    };
    let Some(residuals) = window_residuals(&local) else {
        return Ok(None);
    };
    let centers: Vec<_> = runs.iter().map(|run| center(run)).collect();
    let local = centers
        .iter()
        .zip(residuals)
        .map(|(&center, residual)| (center * (scale - 1.0)).round() as i64 + shift + residual)
        .collect();
    let fit = Fit {
        centers,
        local,
        scores: Vec::new(),
    };
    let Ok(scale) = drift(&times, &fit, reference, cancel) else {
        check_cancel(cancel)?;
        return Ok(None);
    };
    let mut shifts: Vec<_> = fit
        .centers
        .iter()
        .zip(&fit.local)
        .map(|(center, &local)| local as f64 - center * (scale - 1.0))
        .collect();
    let mut shift = median(&mut shifts).round() as i64;
    let Some(local) = window_scores(&times, &windows, &rise, scale, shift) else {
        return Ok(None);
    };
    let pooled: Vec<f64> = (0..LOCAL_STEPS)
        .map(|step| local.iter().map(|scores| scores[step]).sum::<f64>() / local.len() as f64)
        .collect();
    let best = peak(&pooled);
    if pooled[best] < 0.12 {
        return Ok(None);
    }
    shift += local_offset(best);
    let corrected: Vec<_> = times.iter().map(|&time| scaled(time, scale)).collect();
    if let Some(refined) = refine_shift(&corrected, reference, shift) {
        shift = refined;
    }
    let Some(residuals) = window_scores(&times, &windows, &rise, scale, shift)
        .and_then(|local| window_residuals(&local))
    else {
        return Ok(None);
    };

    // A cut before the first sample or after the last one shifts only the cues beyond it.
    // Search far enough to find where those cues really belong, not just noise near the fit.
    const EDGE_MS: i64 = 30_000;
    let edges: Vec<_> = [&times[..SAMPLE_CUES], &times[times.len() - SAMPLE_CUES..]]
        .iter()
        .map(|run| {
            let start = scaled(run[0], scale) + shift - EDGE_MS;
            let end = scaled(run[SAMPLE_CUES - 1], scale) + shift + EDGE_MS + 1000;
            start.max(0) / 1000 * 1000..end.min(media.duration_ms)
        })
        .collect();
    if edges.iter().any(|window| window.start >= window.end) {
        return Ok(None);
    }
    // Edge runs can last several minutes. Split them so every decoder has work.
    const PIECE_MS: i64 = 60_000;
    let pieces: Vec<_> = edges
        .iter()
        .flat_map(|edge| {
            (edge.start..edge.end)
                .step_by(PIECE_MS as usize)
                .map(|start| start..(start + PIECE_MS).min(edge.end))
        })
        .collect();
    let Ok(voices) = read_windows(
        video,
        audio.index,
        filter,
        &pieces,
        tools,
        cancel,
        &|fraction| progress(0.825 + 0.15 * fraction, "음성 확인"),
    ) else {
        check_cancel(cancel)?;
        return Ok(None);
    };
    place_windows(&mut voice, &pieces, &voices);
    let rise = speech_rise(&voice);
    let confirmed = [
        &corrected[..SAMPLE_CUES],
        &corrected[corrected.len() - SAMPLE_CUES..],
    ]
    .iter()
    .all(|run| {
        let run: Vec<_> = run.iter().map(|time| time + shift).collect();
        let mut scores = vec![0i32; SEARCH_STEPS];
        add_scores(&run, &rise, &mut scores);
        let first = ((SEARCH_MS - EDGE_MS) / STEP_MS) as usize;
        let best = first + peak(&scores[first..SEARCH_STEPS - first]);
        offset(best).abs() <= MAX_RESIDUAL_MS
    });
    Ok(confirmed.then_some((scale, shift, residuals)))
}

/// Copies voice flags into the whole-film timeline.
fn place_windows(voice: &mut [u8], windows: &[Range<i64>], voices: &[Vec<u8>]) {
    for (window, flags) in windows.iter().zip(voices) {
        let start = (window.start / FRAME_MS) as usize;
        let count = flags.len().min(voice.len() - start);
        voice[start..start + count].copy_from_slice(&flags[..count]);
    }
}

fn center(times: &[i64]) -> f64 {
    (times[times.len() / 2] as f64 + times[(times.len() - 1) / 2] as f64) * 0.5
}

fn local_offset(step: usize) -> i64 {
    step as i64 * STEP_MS - LOCAL_MS
}

/// Finds the line of offsets with the most speech starts summed over every run. A single run
/// is too short to stand out across the search range, so the result still needs local checks.
fn propose(runs: &[&[i64]], rise: &[Vec<i8>; 2]) -> (f64, i64) {
    const TILT_MS: i64 = 100;
    const MAX_TILT_MS: i64 = 30_000;
    let scores: Vec<_> = runs
        .iter()
        .map(|run| {
            let mut scores = vec![0i32; SEARCH_STEPS];
            add_scores(run, rise, &mut scores);
            scores
        })
        .collect();
    let centers: Vec<_> = runs.iter().map(|run| center(run)).collect();
    let middle = (centers[0] + centers[centers.len() - 1]) * 0.5;
    let half = middle - centers[0];
    let mut best = (i32::MIN, 0.0, 0);
    let mut total = vec![0i32; SEARCH_STEPS];
    // Constant offsets come first, so a tie never introduces drift.
    for tilt in std::iter::once(0).chain((1..=MAX_TILT_MS / TILT_MS).flat_map(|t| [t, -t])) {
        let slope = (tilt * TILT_MS) as f64 / half;
        total.fill(0);
        for (scores, center) in scores.iter().zip(&centers) {
            let moved = ((center - middle) * slope / STEP_MS as f64).round() as i64;
            let from = moved.max(0) as usize;
            let to = (-moved).max(0) as usize;
            for (sum, score) in total[to..].iter_mut().zip(&scores[from..]) {
                *sum += score;
            }
        }
        let step = peak(&total);
        if total[step] > best.0 {
            best = (total[step], slope, step);
        }
    }
    let (_, slope, step) = best;
    (1.0 + slope, offset(step) - (middle * slope).round() as i64)
}

/// Scores small offsets around a fit in each window, using every cue the fit places inside it.
fn window_scores(
    times: &[i64],
    windows: &[Range<i64>],
    rise: &[Vec<i8>; 2],
    scale: f64,
    shift: i64,
) -> Option<Vec<[f64; LOCAL_STEPS]>> {
    const MARGIN_MS: i64 = LOCAL_MS + 500;
    windows
        .iter()
        .map(|window| {
            let mut scores = [0.0; LOCAL_STEPS];
            let mut count = 0;
            for &time in times {
                let start = scaled(time, scale) + shift;
                if start < window.start + MARGIN_MS || start >= window.end - MARGIN_MS {
                    continue;
                }
                let first = ((start - LOCAL_MS) / FRAME_MS) as usize;
                let lane = &rise[first % 2];
                for (score, &value) in scores.iter_mut().zip(&lane[first / 2..]) {
                    *score += f64::from(value);
                }
                count += 1;
            }
            if count < SAMPLE_CUES / 2 {
                return None;
            }
            for score in &mut scores {
                *score /= (count * VOICE_WINDOW) as f64;
            }
            Some(scores)
        })
        .collect()
}

/// Returns each window's best offset, unless one disagrees with the fit or lacks speech starts.
/// Position rejects different cuts, so the score floor stays low enough for quiet scenes.
fn window_residuals(windows: &[[f64; LOCAL_STEPS]]) -> Option<Vec<i64>> {
    windows
        .iter()
        .map(|scores| {
            let best = peak(scores);
            let residual = local_offset(best);
            (residual.abs() <= MAX_RESIDUAL_MS && scores[best] >= 0.07).then_some(residual)
        })
        .collect()
}

/// Detects voice in several absolute time ranges at once, in the order given.
fn read_windows(
    video: &Path,
    ordinal: usize,
    filter: &str,
    windows: &[Range<i64>],
    tools: &Tools,
    cancel: &AtomicBool,
    report: &(dyn Fn(f32) + Sync),
) -> Result<Vec<Vec<u8>>> {
    let total: i64 = windows.iter().map(|window| window.end - window.start).sum();
    let frames = AtomicUsize::new(0);
    let next = AtomicUsize::new(0);
    let read = |window: &Range<i64>| {
        let mut command = Command::new(&tools.ffmpeg);
        // Without seek_timestamp, ffmpeg measures -ss from the container's first timestamp.
        command
            .args(["-v", "error", "-nostdin", "-seek_timestamp", "1", "-ss"])
            .arg(format!("{:.3}", window.start as f64 / 1000.))
            .arg("-t")
            .arg(format!("{:.3}", (window.end - window.start) as f64 / 1000.))
            .arg("-i")
            .arg(video)
            .args(["-map", &format!("0:a:{ordinal}"), "-af", filter])
            .args(["-ac", "1", "-f", "s16le", "-"]);
        run_output(&mut command, "구간 확인 실패", cancel, |out| {
            let mut seen = 0;
            read_voice(out, cancel, |count| {
                let added = count - seen;
                seen = count;
                let done = frames.fetch_add(added, Ordering::Relaxed) + added;
                report((done as f32 * FRAME_MS as f32 / total as f32).min(1.));
            })
        })
    };
    let decoders = std::thread::available_parallelism()
        .map_or(1, |cores| cores.get() / 2)
        .clamp(1, MAX_DECODERS)
        .min(windows.len());
    let mut voices = vec![Vec::new(); windows.len()];
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..decoders)
            .map(|_| {
                scope.spawn(|| -> Result<Vec<(usize, Vec<u8>)>> {
                    let mut finished = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(window) = windows.get(index) else {
                            return Ok(finished);
                        };
                        match read(window) {
                            Ok(voice) => finished.push((index, voice)),
                            Err(error) => {
                                next.store(windows.len(), Ordering::Relaxed);
                                return Err(error);
                            }
                        }
                    }
                })
            })
            .collect();
        for worker in workers {
            for (index, voice) in worker.join().expect("audio window worker")? {
                voices[index] = voice;
            }
        }
        Ok(voices)
    })
}

// The index contains timing, not speech. Verify an independent set of dense
// dialogue windows across the entire film before accepting the proposed fit.
fn verify_samples(
    video: &Path,
    audio: &Audio,
    media: &Media,
    times: &[i64],
    reference: &[i64],
    tools: &Tools,
    Task { progress, cancel }: Task<'_>,
) -> Result<Option<Vec<i64>>> {
    const WINDOWS: usize = 12;
    const BODY: i64 = 20_000;
    let mut matches: Vec<_> = times
        .iter()
        .copied()
        .filter(|&x| {
            x >= 2000
                && x < media.duration_ms - 2000
                && (nearest(reference, x as f64) - x).abs() <= 100
        })
        .collect();
    matches.dedup();
    if matches.len() < WINDOWS * 6 {
        return Ok(None);
    }
    let mut windows = Vec::with_capacity(WINDOWS);
    for i in 0..WINDOWS {
        let split = |k: usize| k * (matches.len() / WINDOWS) + k.min(matches.len() % WINDOWS);
        let section = &matches[split(i)..split(i + 1)];
        let mut best = &section[..0];
        for (j, &start) in section.iter().enumerate() {
            let end = section.partition_point(|&x| x < start + BODY);
            if end - j > best.len() {
                best = &section[j..end];
            }
        }
        if best.len() < 4 {
            return Ok(None);
        }
        windows.push(best);
    }
    let filter = audio_filter(
        video,
        audio.index,
        media::audio_channel_count(media, audio),
        tools,
        Task { progress, cancel },
    )?;
    let ranges: Vec<_> = windows
        .iter()
        .map(|starts| starts[0] - 2000..starts[0] + 22_000)
        .collect();
    let Ok(voices) = read_windows(
        video,
        audio.index,
        filter,
        &ranges,
        tools,
        cancel,
        &|fraction| progress(0.03 + 0.90 * fraction, "음성 확인"),
    ) else {
        check_cancel(cancel)?;
        return Ok(None);
    };
    let mut residuals = Vec::new();
    for (quarter, voices) in windows.chunks(3).zip(voices.chunks(3)) {
        let mut scores = [0.0; 91];
        for (starts, voice) in quarter.iter().zip(voices) {
            let origin = starts[0] - 2000;
            let rise = speech_rise(voice);
            for &start in *starts {
                let frame = ((start - origin) / FRAME_MS) as usize;
                if frame + 90 >= voice.len() {
                    return Ok(None);
                }
                let lane = &rise[frame % 2];
                for (score, &v) in scores.iter_mut().zip(&lane[frame / 2 - 45..]) {
                    *score += f64::from(v) / (3 * VOICE_WINDOW * starts.len()) as f64;
                }
            }
        }
        let best = peak(&scores);
        let residual = (best as i64 - 45) * STEP_MS;
        if residual.abs() > MAX_RESIDUAL_MS || scores[best] < 0.12 {
            return Ok(None);
        }
        residuals.push(residual);
    }
    Ok(Some(residuals))
}

fn signals(
    video: &Path,
    media: &Media,
    audio: &Audio,
    tools: &Tools,
    selected: Option<ReferenceTrack>,
    Task { progress, cancel }: Task<'_>,
) -> Result<(Vec<u8>, Vec<Cue>)> {
    let filter = audio_filter(
        video,
        audio.index,
        media::audio_channel_count(media, audio),
        tools,
        Task { progress, cancel },
    )?;
    let read_voice = |subtitle| {
        speech(
            video,
            audio.index,
            media.duration_ms,
            tools,
            filter,
            subtitle,
            Task { progress, cancel },
        )
    };
    let Some(track) = selected else {
        return Ok((read_voice(None)?, Vec::new()));
    };

    let folder = tempfile::tempdir().context("참조 자막을 위한 임시 폴더를 만들지 못했습니다.")?;
    // Keep the absolute container timestamps and avoid decoding/re-encoding the SRT track.
    let srt = folder.path().join("reference.srt");
    let voice = read_voice(Some((track.ordinal, srt.as_path())));
    check_cancel(cancel)?;
    let voice = match voice {
        Ok(voice) => match media::read_srt(&srt) {
            Ok(reference) => return Ok((voice, reference)),
            Err(_) => Some(voice),
        },
        Err(_) => None,
    };

    // A failed subtitle output can stop ffmpeg before it finishes writing audio.
    let fallback = folder.path().join("fallback.srt");
    progress(0.025, "내장 대사 자막 다시 읽는 중");
    let reference = track.extract(video, &fallback, tools, cancel, |fraction| {
        progress(0.025 + 0.05 * fraction, "내장 대사 자막 다시 읽는 중");
    })?;
    let voice = match voice {
        Some(voice) => voice,
        None => read_voice(None)?,
    };
    Ok((voice, reference))
}

fn speech(
    video: &Path,
    ordinal: usize,
    duration_ms: i64,
    tools: &Tools,
    filter: &str,
    subtitle: Option<(usize, &Path)>,
    Task { progress, cancel }: Task<'_>,
) -> Result<Vec<u8>> {
    let mut command = Command::new(&tools.ffmpeg);
    command
        .args(["-v", "error", "-nostdin", "-copyts", "-i"])
        .arg(video)
        .args([
            "-map",
            &format!("0:a:{ordinal}"),
            "-af",
            filter,
            "-ac",
            "1",
            "-f",
            "s16le",
            "-",
        ]);
    let phase = if let Some((ordinal, path)) = subtitle {
        command
            .args([
                "-map",
                &format!("0:s:{ordinal}"),
                "-c:s",
                "copy",
                "-avoid_negative_ts",
                "disabled",
                "-f",
                "srt",
            ])
            .arg(path);
        "음성 구간과 내장 대사 자막 분석 중"
    } else {
        "음성 구간 분석 중"
    };
    progress(0.025, phase);
    run_output(
        &mut command,
        "오디오를 읽을 수 없습니다.",
        cancel,
        move |stdout| {
            let mut last_progress = 0.025;
            read_voice(stdout, cancel, |frames| {
                let fraction = (frames as f64 * FRAME_MS as f64 / duration_ms as f64).min(1.);
                let next = 0.025 + 0.675 * fraction as f32;
                if next > last_progress {
                    progress(next, phase);
                    last_progress = next;
                }
            })
        },
    )
}

fn read_voice(
    stdout: ChildStdout,
    cancel: &AtomicBool,
    mut report: impl FnMut(usize),
) -> Result<Vec<u8>> {
    let mut vad = Vad::new_with_rate_and_mode(SampleRate::Rate16kHz, VadMode::Aggressive);
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut bytes = [0; 320];
    let mut samples = [0; 160];
    // Store only one flag per frame, not the decoded PCM.
    let mut flags = Vec::new();
    loop {
        match reader.read_exact(&mut bytes) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(error).context("오디오 샘플을 읽을 수 없습니다."),
        }
        for (sample, &pair) in samples.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *sample = i16::from_le_bytes(pair);
        }
        let active = vad
            .is_voice_segment(&samples)
            .map_err(|_| anyhow!("음성 분석에 실패했습니다."))?;
        flags.push(u8::from(active));
        if flags.len() % 100 == 0 {
            check_cancel(cancel)?;
            report(flags.len());
        }
    }
    Ok(flags)
}

fn estimate(
    mut times: Vec<i64>,
    voice: &[u8],
    reference: &[i64],
    progress: &Progress,
    cancel: &AtomicBool,
) -> Result<(f64, i64, Vec<i64>)> {
    check_cancel(cancel)?;
    progress(0.70, "음성 시작점 비교 중");
    let rise = speech_rise(voice);
    let mut fit = measure(
        &times,
        &rise,
        0.70,
        0.82,
        "구간별 시간차 계산 중",
        progress,
        cancel,
    )?;
    progress(0.82, "자막 시간 배율 계산 중");
    let scale = drift(&times, &fit, reference, cancel)?;
    if scale != 1.0 {
        for time in &mut times {
            *time = scaled(*time, scale);
        }
        fit = measure(
            &times,
            &rise,
            0.86,
            0.97,
            "배율 보정 후 시간차 확인 중",
            progress,
            cancel,
        )?;
    }
    progress(0.97, "최종 보정값 확인 중");
    let mut shift = fit.shift()?;
    if let Some(refined) = refine_shift(&times, reference, shift) {
        shift = refined;
    }
    let residuals: Vec<_> = fit.local.iter().map(|offset| offset - shift).collect();
    if residuals
        .iter()
        .any(|residual| residual.abs() > MAX_RESIDUAL_MS)
    {
        bail!("최종 보정값과 구간별 음성의 차이가 0.3초를 넘습니다.");
    }
    Ok((scale, shift, residuals))
}

/// The score a cue must lose before leaving it out is better. Dropping a line needs evidence, but
/// less than a true match provides.
const DROP_COST: i32 = VOICE_WINDOW as i32 / 4;

struct Section {
    cues: Range<usize>,
    shift: i64,
    /// Whether its cues match speech nowhere else in the film.
    clear: bool,
    residuals: Vec<i64>,
}

/// Places a cut among the `gap` cues between two runs. The video lacks `missing` ms of the
/// subtitles' footage there, or has extra footage if negative. Returns the end of the cues before
/// the cut and the start of those after it. Cues in between belong to the missing footage.
fn place_cut(
    times: &[i64],
    rise: &[Vec<i8>; 2],
    gap: Range<usize>,
    shift: i64,
    missing: i64,
) -> (usize, usize) {
    let score = |time: i64| {
        let frame = time.div_euclid(FRAME_MS);
        usize::try_from(frame).map_or(0, |frame| {
            rise[frame % 2]
                .get(frame / 2)
                .map_or(0, |&value| i32::from(value))
        })
    };
    let before = |cue: usize| score(times[cue] + shift);
    let after = |cue: usize| score(times[cue] + shift - missing);
    let mut next = gap.start;
    let mut total: i32 = gap.clone().map(after).sum();
    let mut best = (i32::MIN, gap.start, gap.end);
    for end in gap.start..=gap.end {
        if end > gap.start {
            total += before(end - 1);
        }
        // The missing footage starts no earlier than the last cue that is kept.
        let resume = times[end - 1] + missing;
        if times[gap.end] <= resume {
            break;
        }
        while next < gap.end && (next < end || times[next] <= resume) {
            total -= after(next);
            next += 1;
        }
        let score = total - DROP_COST * (next - end) as i32;
        if score > best.0 {
            best = (score, end, next);
        }
    }
    (best.1, best.2)
}

/// Finds the best runs of cues with a constant offset. Cues keep their order in the video, so an
/// offset can only drop by leaving out the cues it would move past, and no search limit is needed.
fn ordered_runs(
    times: &[i64],
    rise: &[Vec<i8>; 2],
    cancel: &AtomicBool,
) -> Option<Vec<(Range<usize>, i64)>> {
    // A new run must explain this many more perfect cues than staying at the old offset.
    const CUT_PENALTY: i32 = 5 * VOICE_WINDOW as i32;
    const UNREACHABLE: i32 = i32::MIN / 2;

    /// The end of a run: its last cue, that cue's position in the video, and its first cue.
    #[derive(Clone, Copy, Default)]
    struct Tail {
        cue: u32,
        position: u32,
        first: u32,
    }

    let grid = |cue: usize| {
        let frame = times[cue].div_euclid(FRAME_MS);
        (frame.div_euclid(2), &rise[frame.rem_euclid(2) as usize])
    };
    let positions = rise[1].len();
    // Scores and run starts for the current cue at every position in the video.
    let mut total: Vec<i32> = grid(0).1[..positions].iter().map(|&x| x.into()).collect();
    let mut first = vec![0u32; positions];
    let mut next_total = vec![0; positions];
    let mut next_first = vec![0; positions];
    // The best run ending at each position. Adding the drop cost of every cue so far makes scores
    // from different cues comparable without updating them.
    let mut ended = vec![(UNREACHABLE, Tail::default()); positions];
    // For each cue, the ends that beat every earlier position. A new run follows the last of them
    // before its own position.
    let mut records: Vec<Vec<Tail>> = vec![Vec::new()];
    for cue in 1..times.len() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let (row, lane) = grid(cue);
        let step = usize::try_from(row - grid(cue - 1).0).ok()?;
        let credit = DROP_COST * cue as i32;
        let mut best = UNREACHABLE;
        let mut record = Vec::new();
        for position in 0..positions {
            let (mut score, mut start) = if position >= step {
                (total[position - step], first[position - step])
            } else {
                (UNREACHABLE, 0)
            };
            let switched = best - credit - CUT_PENALTY;
            if switched > score {
                (score, start) = (switched, cue as u32);
            }
            next_total[position] = (score + i32::from(lane[position])).max(UNREACHABLE);
            next_first[position] = start;

            let end = &mut ended[position];
            if total[position] + credit > end.0 {
                *end = (
                    total[position] + credit,
                    Tail {
                        cue: cue as u32 - 1,
                        position: position as u32,
                        first: first[position],
                    },
                );
            }
            if end.0 > best {
                best = end.0;
                record.push(end.1);
            }
        }
        std::mem::swap(&mut total, &mut next_total);
        std::mem::swap(&mut first, &mut next_first);
        records.push(record);
    }

    let position = peak(&total);
    let mut tail = Tail {
        cue: times.len() as u32 - 1,
        position: position as u32,
        first: *first.get(position)?,
    };
    let mut runs = Vec::new();
    loop {
        let (start, end) = (tail.first as usize, tail.cue as usize);
        let row = i64::from(tail.position) - grid(end).0;
        runs.push((start..end + 1, row * STEP_MS));
        if start == 0 {
            break;
        }
        let position = grid(start).0 + row;
        let earlier = records[start].partition_point(|end| i64::from(end.position) < position);
        tail = records[start][earlier.checked_sub(1)?];
    }
    runs.reverse();
    Some(runs)
}

/// Fits subtitles made for a different edit: constant offsets that change at a few cuts.
/// Most cues must be in sections that match speech nowhere else in the film. Unrelated subtitles
/// have almost none. The other sections are kept as the best fit but marked as unsure.
fn split_fit(times: &[i64], rise: &[Vec<i8>; 2], cancel: &AtomicBool) -> Option<Vec<Section>> {
    // Runs shorter than this can be chance matches or be split between their neighbors.
    const SHORT_CUES: usize = 15;
    const DETOUR_CUES: usize = 60;
    let duration = rise[1].len() as i64 * STEP_MS;

    // Whether speech supports an offset and rules out every other one in the range.
    let clear = |cues: &Range<usize>, shift: i64, shifts: Range<i64>| {
        let low = shift - (shift - shifts.start).max(0) / STEP_MS * STEP_MS;
        let mut scores = vec![0i32; ((shifts.end.max(shift) - low) / STEP_MS + 1) as usize];
        add_scores_from(&times[cues.clone()], rise, low, &mut scores);
        let best = ((shift - low) / STEP_MS) as usize;
        let other = scores
            .iter()
            .enumerate()
            .filter(|(step, _)| step.abs_diff(best) > (500 / STEP_MS) as usize)
            .map(|(_, &score)| score)
            .fold(0, i32::max);
        // Chance scores, and the gaps between the best of them, shrink with the square root of the
        // cue count. A true match keeps its score, so long sections need a smaller lead.
        let perfect = (cues.len() * VOICE_WINDOW) as f64;
        let lead = 0.7 / (cues.len() as f64).sqrt();
        f64::from(scores[best]) >= 0.15 * perfect
            && f64::from(scores[best] - other) >= lead * perfect
    };
    let anywhere = |cues: &Range<usize>| -times[cues.end - 1]..duration - times[cues.start];

    let mut runs: Vec<_> = ordered_runs(times, rise, cancel)?
        .into_iter()
        .map(|(cues, shift)| {
            let anchor = clear(&cues, shift, anywhere(&cues));
            (cues, shift, anchor)
        })
        .collect();
    // No edit adds footage and soon after removes exactly as much. Such a run is a chance match.
    let mut index = 1;
    while index + 1 < runs.len() {
        let (before, after) = (runs[index - 1].1, runs[index + 1].1);
        if runs[index].0.len() < DETOUR_CUES
            && (before - after).abs() <= MAX_RESIDUAL_MS
            && (before - runs[index].1).abs() > MAX_RESIDUAL_MS
        {
            runs.remove(index);
        } else {
            index += 1;
        }
    }
    let anchored: usize = runs
        .iter()
        .filter(|(_, _, anchor)| *anchor)
        .map(|(cues, _, _)| cues.len())
        .sum();
    if anchored * 2 < times.len() {
        return None;
    }

    let mut kept: Vec<(Range<usize>, i64, bool)> = Vec::with_capacity(runs.len());
    for (index, (cues, shift, anchor)) in runs.iter().enumerate() {
        // The neighbors can claim a few cues, or leave out those of a missing scene.
        let inside = index > 0 && index + 1 < runs.len();
        if !anchor && inside && (cues.len() < SHORT_CUES || runs[index + 1].1 < runs[index - 1].1) {
            let low = runs[..index].iter().rfind(|(_, _, anchor)| *anchor);
            let low = low.map_or(0, |(cues, shift, _)| times[cues.end - 1] + shift);
            let high = runs[index + 1..].iter().find(|(_, _, anchor)| *anchor);
            let high = high.map_or(duration, |(cues, shift, _)| times[cues.start] + shift);
            let between = low - times[cues.start]..high - times[cues.end - 1];
            if !clear(cues, *shift, between) {
                continue;
            }
        }
        let Some((before, previous, clear)) = kept.last_mut() else {
            kept.push((cues.clone(), *shift, *anchor));
            continue;
        };
        if shift == previous {
            before.end = cues.end;
            *clear &= *anchor;
            continue;
        }
        let missing = *previous - shift;
        let (end, start) = place_cut(times, rise, before.end..cues.start, *previous, missing);
        before.end = end;
        kept.push((start..cues.end, *shift, *anchor));
    }
    // A single nearby offset was already rejected by the stricter whole-film fit.
    if matches!(kept[..], [(_, shift, _)] if shift.abs() <= SEARCH_MS) {
        return None;
    }

    kept.into_iter()
        .map(|(cues, shift, clear)| {
            // Long sections must hold the same offset throughout.
            let run = &times[cues.clone()];
            let residuals: Vec<_> = if clear {
                run.chunks(run.len().div_ceil((run.len() / 200).max(1)))
                    .map(|part| {
                        let mut scores = vec![0i32; SEARCH_STEPS];
                        add_scores_from(part, rise, shift - SEARCH_MS, &mut scores);
                        offset(peak(&scores))
                    })
                    .collect()
            } else {
                vec![0]
            };
            residuals
                .iter()
                .all(|residual| residual.abs() <= MAX_RESIDUAL_MS)
                .then_some(Section {
                    cues,
                    shift,
                    clear,
                    residuals,
                })
        })
        .collect()
}

fn speech_rise(voice: &[u8]) -> [Vec<i8>; 2] {
    // Keep each search-grid phase contiguous so score accumulation uses unit-stride loads.
    let mut rise = [
        Vec::with_capacity(voice.len().div_ceil(2)),
        Vec::with_capacity(voice.len() / 2),
    ];
    // Compare speech in the 240 ms after a candidate with the preceding 240 ms.
    let mut after: i16 = voice.iter().take(VOICE_WINDOW).map(|&x| i16::from(x)).sum();
    let mut before = 0;
    for (i, &frame) in voice.iter().enumerate() {
        let frame = i16::from(frame);
        before += frame;
        after -= frame;
        if i >= VOICE_WINDOW {
            before -= i16::from(voice[i - VOICE_WINDOW]);
        }
        if let Some(&next) = voice.get(i + VOICE_WINDOW) {
            after += i16::from(next);
        }
        rise[i % 2].push((after - before) as i8);
    }
    // Out-of-bounds starts and the endpoints contribute no evidence.
    if !voice.is_empty() {
        rise[0][0] = 0;
        *rise[(voice.len() - 1) % 2].last_mut().unwrap() = 0;
    }
    rise
}

struct Fit {
    centers: Vec<f64>,
    local: Vec<i64>,
    scores: Vec<f64>,
}

impl Fit {
    fn shift(&self) -> Result<i64> {
        let best = peak(&self.scores);
        let shift = offset(best);
        let other = self
            .scores
            .iter()
            .enumerate()
            .filter(|(i, _)| i.abs_diff(best) > (500 / STEP_MS) as usize)
            .map(|(_, &score)| score)
            .fold(f64::NEG_INFINITY, f64::max);
        if shift.abs() >= 59_800
            || self.scores[best] < 0.12
            || self.scores[best] - other < 0.07
            || self
                .local
                .iter()
                .any(|local| (local - shift).abs() > MAX_RESIDUAL_MS)
        {
            bail!("{UNCLEAR}");
        }
        Ok(shift)
    }
}

fn peak<T: PartialOrd>(values: &[T]) -> usize {
    let mut best = 0;
    for i in 1..values.len() {
        if values[i] > values[best] {
            best = i;
        }
    }
    best
}

fn offset(step: usize) -> i64 {
    step as i64 * STEP_MS - SEARCH_MS
}

/// Adds the speech rise after each cue at every offset in the search range.
fn add_scores(times: &[i64], rise: &[Vec<i8>; 2], scores: &mut [i32]) {
    add_scores_from(times, rise, -SEARCH_MS, scores);
}

/// Adds the speech rise after each cue at offsets from `shift` up, one step per score.
fn add_scores_from(times: &[i64], rise: &[Vec<i8>; 2], shift: i64, scores: &mut [i32]) {
    const FRAME_STEP: i64 = STEP_MS / FRAME_MS;
    const _: () = assert!(FRAME_STEP == 2);
    let steps = scores.len() as i64;
    for &time in times {
        let first = (time + shift).div_euclid(FRAME_MS);
        let lane = &rise[first.rem_euclid(FRAME_STEP) as usize];
        let first = first.div_euclid(FRAME_STEP);
        let low = (-first).clamp(0, steps) as usize;
        let high = (lane.len() as i64 - first).clamp(low as i64, steps) as usize;
        if high > low {
            let index = (first + low as i64) as usize;
            for (score, &value) in scores[low..high]
                .iter_mut()
                .zip(&lane[index..index + high - low])
            {
                *score += i32::from(value);
            }
        }
    }
}

fn measure(
    times: &[i64],
    rise: &[Vec<i8>; 2],
    from: f32,
    to: f32,
    phase: &str,
    progress: &Progress,
    cancel: &AtomicBool,
) -> Result<Fit> {
    let parts = (times.len() / 100).max(2);
    let mut fit = Fit {
        centers: Vec::with_capacity(parts),
        local: Vec::with_capacity(parts),
        scores: vec![0.0; SEARCH_STEPS],
    };
    let mut scores = vec![0i32; SEARCH_STEPS];
    let mut start = 0;
    for part in 0..parts {
        scores.fill(0);
        let count = times.len() / parts + usize::from(part < times.len() % parts);
        let segment = &times[start..start + count];
        fit.centers.push(center(segment));
        add_scores(segment, rise, &mut scores);
        fit.local.push(offset(peak(&scores)));
        let weight = 1.0 / (count * parts * VOICE_WINDOW) as f64;
        for (mean, &score) in fit.scores.iter_mut().zip(&scores) {
            *mean += f64::from(score) * weight;
        }
        start += count;
        check_cancel(cancel)?;
        progress(from + (to - from) * (part + 1) as f32 / parts as f32, phase);
    }
    Ok(fit)
}

fn scaled(time: i64, scale: f64) -> i64 {
    (time as f64 * scale).round_ties_even() as i64
}

fn median(values: &mut [f64]) -> f64 {
    let middle = values.len() / 2;
    let odd = !values.len().is_multiple_of(2);
    let (lower, pivot, _) = values.select_nth_unstable_by(middle, f64::total_cmp);
    if odd {
        *pivot
    } else {
        (lower.iter().copied().fold(f64::NEG_INFINITY, f64::max) + *pivot) * 0.5
    }
}

fn drift(times: &[i64], fit: &Fit, reference: &[i64], cancel: &AtomicBool) -> Result<f64> {
    let local_range = fit.local.iter().max().unwrap() - fit.local.iter().min().unwrap();
    if local_range <= MAX_RESIDUAL_MS {
        return Ok(1.0);
    }
    if fit.centers.len() < 4 {
        bail!("시간 배율을 판단할 구간이 부족합니다.");
    }
    // Theil–Sen fit: take the median slope so a noisy segment has limited influence.
    let mut slopes = Vec::new();
    for (i, &center) in fit.centers.iter().enumerate() {
        check_cancel(cancel)?;
        for j in i + 1..fit.centers.len() {
            let span = fit.centers[j] - center;
            if span > 0.0 {
                slopes.push((fit.local[j] - fit.local[i]) as f64 / span);
            }
        }
    }
    if slopes.is_empty() {
        bail!("자막 시간이 한 지점에 몰려 있습니다.");
    }
    let mut slope = median(&mut slopes);
    let span = times[times.len() - 1] as f64 - times[0] as f64;
    if !reference.is_empty() {
        let mut intercepts: Vec<_> = fit
            .centers
            .iter()
            .zip(&fit.local)
            .map(|(&center, &local)| local as f64 - center * slope)
            .collect();
        let intercept = median(&mut intercepts);
        slope = refine_drift(times, reference, span, slope, intercept, cancel)?;
    }
    let scale = 1.0 + slope;
    if !scale.is_finite() || scale <= 0.0 {
        bail!("{UNCLEAR}");
    }
    if slope.abs() * span < 150.0 {
        Ok(1.0)
    } else {
        Ok((scale * 10_000_000.0).round_ties_even() / 10_000_000.0)
    }
}

fn nearest(reference: &[i64], predicted: f64) -> i64 {
    let right = reference.partition_point(|&r| (r as f64) < predicted);
    match (right.checked_sub(1), reference.get(right)) {
        (Some(left), Some(&r))
            if (reference[left] as f64 - predicted).abs() < (r as f64 - predicted).abs() =>
        {
            reference[left]
        }
        (_, Some(&r)) => r,
        (Some(left), None) => reference[left],
        (None, None) => unreachable!(),
    }
}

fn matching_starts(
    times: &[i64],
    reference: &[i64],
    slope: f64,
    intercept: f64,
    radius: f64,
    matches: &mut Vec<(i64, i64)>,
) {
    matches.clear();
    for &x in times {
        let predicted = x as f64 * (1.0 + slope) + intercept;
        let y = nearest(reference, predicted);
        if (y as f64 - predicted).abs() <= radius {
            matches.push((x, y));
        }
    }
}

fn least_squares(matches: &[(i64, i64)]) -> (f64, f64) {
    let (sum_x, sum_y) = matches.iter().fold((0.0, 0.0), |(sx, sy), &(x, y)| {
        (sx + x as f64, sy + (y as f64 - x as f64))
    });
    let mean_x = sum_x / matches.len() as f64;
    let mean_y = sum_y / matches.len() as f64;
    let (xx, xy) = matches.iter().fold((0.0, 0.0), |(xx, xy), &(x, y)| {
        let dx = x as f64 - mean_x;
        (xx + dx * dx, xy + dx * (y as f64 - x as f64 - mean_y))
    });
    let slope = xy / xx;
    (slope, mean_y - slope * mean_x)
}

fn refine_drift(
    times: &[i64],
    reference: &[i64],
    span: f64,
    mut slope: f64,
    mut intercept: f64,
    cancel: &AtomicBool,
) -> Result<f64> {
    let mut matches = Vec::with_capacity(times.len());
    for radius in [450.0, 200.0, 80.0] {
        matching_starts(times, reference, slope, intercept, radius, &mut matches);
        if matches.len() < 20.max(times.len().div_ceil(10))
            || (matches.last().unwrap().0 as f64 - matches[0].0 as f64) < 0.7 * span
        {
            break;
        }
        (slope, intercept) = least_squares(&matches);
    }

    // Prefer a repeated millisecond offset across the film over a compromise between translations.
    matching_starts(times, reference, slope, intercept, 350.0, &mut matches);
    let mut support = exact_support(times.len());
    if matches.len() < support {
        return Ok(slope);
    }
    let center = (slope * 10_000_000.0).round_ties_even();
    let step = (10_000_000.0 / span).round_ties_even().max(1.0);
    let mut bins = std::collections::HashMap::<i64, (usize, i64, i64)>::new();
    let mut best = slope;
    for delta in std::iter::once(0).chain((1..=100).flat_map(|d| [-d, d])) {
        check_cancel(cancel)?;
        let candidate = (center + f64::from(delta) * step) / 10_000_000.0;
        bins.clear();
        for &(x, y) in &matches {
            let diff = y.saturating_sub(scaled(x, 1.0 + candidate));
            let bin = bins.entry(diff).or_insert((0, x, x));
            bin.0 += 1;
            bin.2 = x;
            if bin.0 >= support && bin.2 as f64 - bin.1 as f64 >= 0.7 * span {
                support = bin.0 + 1;
                best = candidate;
            }
        }
    }
    Ok(best)
}

fn exact_support(count: usize) -> usize {
    8.max((count * 6).div_ceil(100))
}

fn refine_shift(times: &[i64], reference: &[i64], shift: i64) -> Option<i64> {
    if reference.is_empty() {
        return None;
    }
    const RADIUS: i64 = 250;
    let mut counts = [0usize; (2 * RADIUS + 1) as usize];
    for &time in times {
        let predicted = time.saturating_add(shift);
        let right = reference.partition_point(|&r| r < predicted);
        for &start in &reference[right.saturating_sub(1)..(right + 1).min(reference.len())] {
            let delta = start.saturating_sub(predicted);
            if (-RADIUS..=RADIUS).contains(&delta) {
                counts[(delta + RADIUS) as usize] += 1;
            }
        }
    }
    let index = peak(&counts);
    (counts[index] >= exact_support(times.len())).then_some(shift + index as i64 - RADIUS)
}

#[cfg(test)]
mod tests {
    use super::*;

    static PROGRESS: &Progress = &|_, _| {};

    #[test]
    fn stacked_cues_cannot_count_as_independent_audio_checks() -> Result<()> {
        let track = Audio {
            index: 0,
            language: "eng".into(),
            name: String::new(),
            default: true,
        };
        let media = Media {
            duration_ms: 1_200_000,
            audio: vec![],
            tracks: vec![],
            chapters: serde_json::Value::Null,
        };
        let reference: Vec<_> = (1..=12).map(|section| section * 90_000).collect();
        let starts: Vec<_> = reference
            .iter()
            .flat_map(|&time| std::iter::repeat_n(time, 10))
            .collect();
        assert!(
            verify_samples(
                Path::new("unneeded.mkv"),
                &track,
                &media,
                &starts,
                &reference,
                &Tools {
                    ffprobe: String::new(),
                    ..Tools::default()
                },
                Task {
                    progress: PROGRESS,
                    cancel: &AtomicBool::new(false),
                },
            )?
            .is_none()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires ffmpeg"]
    fn indexed_fit_requires_audio_across_the_timeline() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let audio_path = dir.path().join("bursts.wav");
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "aevalsrc=if(lt(mod(t\\,3)\\,0.5)\\,0.6*sin(2*PI*440*t)\\,0):s=16000:d=324",
            ])
            .arg(&audio_path)
            .status()?;
        assert!(status.success());
        let track = Audio {
            index: 0,
            language: "eng".into(),
            name: "Test".into(),
            default: true,
        };
        let media = Media {
            duration_ms: 324000,
            audio: vec![track.clone()],
            tracks: vec![],
            chapters: serde_json::Value::Null,
        };
        let times: Vec<_> = (1..=96).map(|x| x * 3000).collect();
        let check = |offset: i64| {
            let starts: Vec<_> = times.iter().map(|t| t + offset).collect();
            verify_samples(
                &audio_path,
                &track,
                &media,
                &starts,
                &starts,
                &Tools::default(),
                Task {
                    progress: PROGRESS,
                    cancel: &AtomicBool::new(false),
                },
            )
        };
        assert!(check(0)?.is_some());
        assert!(check(700)?.is_none());
        Ok(())
    }

    fn signal_fixture(dir: &Path, tools: &Tools) -> Result<(std::path::PathBuf, Vec<Cue>)> {
        let video = dir.join("두 음성 및 자막.mkv");
        let other = dir.join("other.srt");
        let dialogue = dir.join("dialogue.srt");
        let expected = vec![
            Cue {
                start: 1337,
                end: 1957,
                text: "<i>Reference</i>\nNext line".into(),
            },
            Cue {
                start: 2731,
                end: 3041,
                text: "After the audio ends.".into(),
            },
        ];
        media::write_srt(
            &other,
            &[Cue {
                start: 450,
                end: 700,
                text: "다른 자막".into(),
            }],
        )?;
        media::write_srt(&dialogue, &expected)?;
        let output = Command::new(&tools.ffmpeg)
            .args([
                "-v",
                "error",
                "-itsoffset",
                "0.2",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=16000:cl=mono:d=1",
                "-itsoffset",
                "0.337",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=330:duration=1",
                "-i",
            ])
            .arg(other)
            .arg("-i")
            .arg(dialogue)
            .args([
                "-map",
                "0:a",
                "-map",
                "1:a",
                "-map",
                "2:s",
                "-map",
                "3:s",
                "-metadata:s:a:0",
                "language=jpn",
                "-metadata:s:a:1",
                "language=eng",
                "-metadata:s:s:0",
                "language=kor",
                "-metadata:s:s:1",
                "language=eng",
                "-c:a",
                "pcm_s16le",
                "-c:s",
                "copy",
            ])
            .arg(&video)
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok((video, expected))
    }

    #[test]
    #[ignore = "requires ffmpeg and MKVToolNix"]
    fn single_pass_preserves_selected_streams_and_absolute_timestamps() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tools = Tools {
            ffprobe: dir.path().join("no-ffprobe").to_string_lossy().into_owned(),
            mkvextract: dir
                .path()
                .join("no-mkvextract")
                .to_string_lossy()
                .into_owned(),
            ..Tools::default()
        };
        let (video, expected) = signal_fixture(dir.path(), &tools)?;
        let media = media::inspect(&video, &tools, &AtomicBool::new(false))?;
        let audio = &media.audio[1];
        let selected = media::select_reference(&media, audio)?;
        let cancel = AtomicBool::new(false);
        let task = || Task {
            progress: PROGRESS,
            cancel: &cancel,
        };
        let (combined, reference) = signals(&video, &media, audio, &tools, selected, task())?;
        let (audio_only, none) = signals(&video, &media, audio, &tools, None, task())?;
        assert_eq!(reference, expected);
        assert!(none.is_empty());
        assert_eq!(combined, audio_only);
        assert_eq!(combined.len(), 133);
        assert!(combined[..33].iter().all(|&flag| flag == 0));
        assert!(combined[34..].contains(&1));
        Ok(())
    }

    #[test]
    #[ignore = "requires ffmpeg and MKVToolNix"]
    fn unavailable_subtitle_map_falls_back_to_original_track_id() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tools = Tools::default();
        let (video, expected) = signal_fixture(dir.path(), &tools)?;
        let media = media::inspect(&video, &tools, &AtomicBool::new(false))?;
        let audio = &media.audio[1];
        let mut selected = media::select_reference(&media, audio)?.unwrap();
        selected.ordinal = 9;
        let cancel = AtomicBool::new(false);
        let task = || Task {
            progress: PROGRESS,
            cancel: &cancel,
        };
        let (fallback, reference) = signals(&video, &media, audio, &tools, Some(selected), task())?;
        let (audio_only, _) = signals(&video, &media, audio, &tools, None, task())?;
        assert_eq!(reference, expected);
        assert_eq!(fallback, audio_only);
        Ok(())
    }

    #[test]
    #[ignore = "requires ffmpeg and MKVToolNix"]
    fn cancelled_single_pass_does_not_retry_with_extraction() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tools = Tools {
            mkvextract: dir
                .path()
                .join("no-mkvextract")
                .to_string_lossy()
                .into_owned(),
            ..Tools::default()
        };
        let (video, _) = signal_fixture(dir.path(), &tools)?;
        let media = media::inspect(&video, &tools, &AtomicBool::new(false))?;
        let audio = &media.audio[1];
        let selected = media::select_reference(&media, audio)?;
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let progress = move |fraction, _: &str| {
            if fraction > 0.025 {
                flag.store(true, Ordering::Relaxed);
            }
        };
        let result = signals(
            &video,
            &media,
            audio,
            &tools,
            selected,
            Task {
                progress: &progress,
                cancel: &cancel,
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "분석을 취소했습니다.");
        Ok(())
    }

    #[test]
    fn scoring_matches_frame_grid_at_both_edges_and_parities() -> Result<()> {
        let voice: Vec<_> = (0..57_663).map(|i| u8::from((i * 37) % 107 < 41)).collect();
        let times = [0, 21_219, 43_450, 99_009, 543_099, 576_629];
        let rise = speech_rise(&voice);
        let cancel = AtomicBool::new(false);
        let fit = measure(&times, &rise, 0.0, 1.0, "", PROGRESS, &cancel)?;
        let scalar: Vec<_> = (0..SEARCH_STEPS)
            .map(|step| {
                let score: i32 = times
                    .iter()
                    .map(|&time| {
                        let frame = (time + offset(step)).div_euclid(FRAME_MS);
                        if !(1..voice.len() as i64 - 1).contains(&frame) {
                            return 0;
                        }
                        let frame = frame as usize;
                        let before: i32 = voice[(frame + 1).saturating_sub(VOICE_WINDOW)..=frame]
                            .iter()
                            .map(|&flag| i32::from(flag))
                            .sum();
                        let after: i32 = voice
                            [frame + 1..(frame + VOICE_WINDOW + 1).min(voice.len())]
                            .iter()
                            .map(|&flag| i32::from(flag))
                            .sum();
                        after - before
                    })
                    .sum();
                f64::from(score) / (times.len() * VOICE_WINDOW) as f64
            })
            .collect();
        assert!(
            fit.scores
                .iter()
                .zip(scalar)
                .all(|(a, b)| (a - b).abs() < 1e-12)
        );
        Ok(())
    }

    fn dialogue(scale: f64, shift: i64) -> (Vec<i64>, Vec<u8>, Vec<i64>) {
        let mut rng = 43u32;
        let mut time = 3_000;
        let times: Vec<_> = (0..420)
            .map(|_| {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                time += 900 + i64::from(rng >> 16) % 2_800;
                time
            })
            .collect();
        let starts: Vec<_> = times
            .iter()
            .map(|&time| scaled(time, scale) + shift)
            .collect();
        let mut voice = vec![0; ((starts[starts.len() - 1] + 10_000) / FRAME_MS) as usize];
        for &start in &starts {
            let frame = (start / FRAME_MS) as usize;
            voice[frame..frame + 45].fill(1);
        }
        (times, voice, starts)
    }

    #[test]
    #[ignore = "requires ffmpeg"]
    fn sampled_fit_uses_absolute_time_and_rejects_different_cuts() -> Result<()> {
        const DELAY_MS: i64 = 5_000;
        let mut rng = 7u32;
        let mut time = 70_000;
        let starts: Vec<i64> = (0..900)
            .map(|index| {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                time += 1_000 + i64::from(rng >> 16) % 2_000;
                // Sparse stretches keep the sampled windows below half the film.
                if index % 30 == 0 {
                    time += 45_000;
                }
                time
            })
            .collect();
        let duration_ms = time + 70_000;
        let mut pcm = vec![0u8; ((duration_ms - DELAY_MS) * 32) as usize];
        for start in &starts {
            let first = ((start - DELAY_MS) * 16) as usize;
            for i in 0..8_000 {
                let phase = i as f64 * 440. * std::f64::consts::TAU / 16_000.;
                let sample = (phase.sin() * 20_000.) as i16;
                pcm[(first + i) * 2..][..2].copy_from_slice(&sample.to_le_bytes());
            }
        }
        let dir = tempfile::tempdir()?;
        let raw = dir.path().join("bursts.pcm");
        let video = dir.path().join("delayed.mkv");
        std::fs::write(&raw, pcm)?;
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-itsoffset", "5"])
            .args(["-f", "s16le", "-ar", "16000", "-i"])
            .arg(&raw)
            .args(["-c", "copy"])
            .arg(&video)
            .status()?;
        assert!(status.success());

        let track = Audio {
            index: 0,
            language: "eng".into(),
            name: String::new(),
            default: true,
        };
        let media = Media {
            duration_ms,
            audio: vec![track.clone()],
            tracks: vec![],
            chapters: serde_json::Value::Null,
        };
        let fit = |times: &[i64]| {
            sample_fit(
                &video,
                &track,
                &media,
                times,
                &[],
                &Tools::default(),
                Task {
                    progress: PROGRESS,
                    cancel: &AtomicBool::new(false),
                },
            )
        };

        let shifted: Vec<_> = starts.iter().map(|start| start + 23_140).collect();
        let (scale, shift, _) = fit(&shifted)?.expect("constant offset");
        assert_eq!(scale, 1.0);
        assert!((shift + 23_140).abs() <= 60, "shift {shift}");

        let drifted: Vec<_> = starts.iter().map(|&start| scaled(start, 0.996)).collect();
        let (scale, shift, _) = fit(&drifted)?.expect("constant drift");
        for (&x, &y) in drifted.iter().zip(&starts) {
            assert!((scaled(x, scale) + shift - y).abs() <= 150);
        }

        for (cut, gap) in [(40, 1_000), (40, 4_000), (450, 1_000), (860, 4_000)] {
            let mut recut = shifted.clone();
            for start in &mut recut[cut..] {
                *start += gap;
            }
            assert!(fit(&recut)?.is_none(), "{gap} ms cut at cue {cut}");
        }
        Ok(())
    }

    #[test]
    fn exact_reference_offset_refines_audio_and_recenters_residuals() {
        let (times, voice, reference) = dialogue(1.0, -713);
        let cancel = AtomicBool::new(false);
        let (_, audio_shift, audio_residuals) =
            estimate(times.clone(), &voice, &[], PROGRESS, &cancel).unwrap();
        let (scale, shift, residuals) =
            estimate(times, &voice, &reference, PROGRESS, &cancel).unwrap();
        assert_eq!(scale, 1.0);
        assert_eq!(shift, -713);
        assert_ne!(audio_shift, shift);
        assert_eq!(
            residuals,
            audio_residuals
                .iter()
                .map(|r| r + audio_shift - shift)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn reference_refines_drift_over_full_span() {
        let (times, voice, reference) = dialogue(1.004, 4_281);
        let end = *times.last().unwrap();
        let cancel = AtomicBool::new(false);
        let (scale, shift, residuals) =
            estimate(times, &voice, &reference, PROGRESS, &cancel).unwrap();
        assert!((scaled(end, scale) - scaled(end, 1.004)).abs() <= 1);
        assert!((shift - 4_281).abs() <= 1);
        assert!(residuals.iter().all(|r| r.abs() <= 20));
    }

    fn numbered(times: &[i64]) -> Vec<Cue> {
        times
            .iter()
            .enumerate()
            .map(|(index, &start)| Cue {
                start,
                end: start + 900,
                text: index.to_string(),
            })
            .collect()
    }

    #[test]
    fn split_fit_drops_lines_from_missing_scenes_and_has_no_section_limit() {
        let (times, mut voice, _) = dialogue(1.0, 0);
        let cancel = AtomicBool::new(false);

        // The video lacks everything between cue 200 and cue 210.
        let missing = times[210] - times[200];
        voice.fill(0);
        for (cue, time) in times.iter().enumerate() {
            if !(200..210).contains(&cue) {
                let time = time - if cue < 200 { 0 } else { missing };
                let frame = (time / FRAME_MS) as usize;
                voice[frame..frame + 45].fill(1);
            }
        }
        let sections = split_fit(&times, &speech_rise(&voice), &cancel).unwrap();
        let (cues, cuts, _) = correct_sections(numbered(&times), &sections, i64::MAX).unwrap();
        assert_eq!(cuts.len(), 1);
        assert!((cuts[0].change_ms + missing).abs() <= 40);
        let dropped: Vec<usize> = cuts[0].dropped.iter().map(|s| s.parse().unwrap()).collect();
        assert!((9..=11).contains(&dropped.len()), "{dropped:?}");
        assert!(dropped.iter().all(|cue| (199..=210).contains(cue)));
        assert_eq!(cues.len() + dropped.len(), times.len());
        assert!(cues.windows(2).all(|pair| pair[0].end <= pair[1].start));

        // Twenty added scenes, the way broadcast edits leave a gap at every break.
        let shift = |cue: usize| (cue / 20) as i64 * 2_000;
        voice.fill(0);
        voice.resize(voice.len() + 5_000, 0);
        for (cue, time) in times.iter().enumerate() {
            let frame = ((time + shift(cue)) / FRAME_MS) as usize;
            voice[frame..frame + 45].fill(1);
        }
        let sections = split_fit(&times, &speech_rise(&voice), &cancel).unwrap();
        assert_eq!(sections.len(), 21);
        let (_, cuts, _) = correct_sections(numbered(&times), &sections, i64::MAX).unwrap();
        assert!(
            cuts.iter()
                .all(|cut| cut.change_ms > 0 && cut.dropped.is_empty())
        );
    }

    #[test]
    fn split_fit_follows_scenes_longer_than_a_minute() {
        let (times, _, _) = dialogue(1.0, 0);
        let cancel = AtomicBool::new(false);
        let speak = |shift: &dyn Fn(usize) -> Option<i64>| {
            let mut voice = vec![0; 200_000];
            for (cue, time) in times.iter().enumerate() {
                if let Some(shift) = shift(cue) {
                    let frame = ((time + shift) / FRAME_MS) as usize;
                    voice[frame..frame + 45].fill(1);
                }
            }
            speech_rise(&voice)
        };
        let missing = times[300] - times[250];
        assert!(missing > SEARCH_MS);
        // The video adds a scene at cue 120 and lacks the one between cues 250 and 300.
        let rise = speak(&|cue| match cue {
            0..120 => Some(0),
            120..250 => Some(400_000),
            250..300 => None,
            _ => Some(400_000 - missing),
        });
        let sections = split_fit(&times, &rise, &cancel).unwrap();
        let (cues, cuts, _) = correct_sections(numbered(&times), &sections, i64::MAX).unwrap();
        assert_eq!(cuts.len(), 2);
        assert!((cuts[0].change_ms - 400_000).abs() <= 40);
        assert!((cuts[1].change_ms + missing).abs() <= 40);
        assert!((49..=51).contains(&cuts[1].dropped.len()));
        assert!(cues.windows(2).all(|pair| pair[0].end <= pair[1].start));

        // A longer opening moves every cue by the same amount.
        let sections = split_fit(&times, &speak(&|_| Some(400_000)), &cancel).unwrap();
        assert_eq!(sections.len(), 1);
        assert!((sections[0].shift - 400_000).abs() <= 40);
    }

    #[test]
    fn split_fit_follows_cuts_and_rejects_unrelated_speech() {
        let (times, mut voice, _) = dialogue(1.0, 0);
        let cancel = AtomicBool::new(false);
        let shift_of = |cue: usize| match cue {
            0..150 => 1_060,
            150..180 => 2_900,
            180..350 => 4_840,
            _ => 3_980,
        };
        voice.fill(0);
        voice.resize(voice.len() + 1_000, 0);
        for (cue, time) in times.iter().enumerate() {
            let frame = ((time + shift_of(cue)) / FRAME_MS) as usize;
            voice[frame..frame + 45].fill(1);
        }
        let rise = speech_rise(&voice);
        assert!(estimate(times.clone(), &voice, &[], PROGRESS, &cancel).is_err());
        let sections = split_fit(&times, &rise, &cancel).unwrap();
        assert_eq!(sections.len(), 4);
        let cues = numbered(&times);
        let (cues, cuts, _) = correct_sections(cues, &sections, i64::MAX).unwrap();
        let wrong = cues
            .iter()
            .filter(|cue| {
                let index: usize = cue.text.parse().unwrap();
                (cue.start - times[index] - shift_of(index)).abs() > 40
            })
            .count();
        assert!(wrong <= 3, "{wrong} cues on the wrong side of a cut");
        assert!(cues.windows(2).all(|pair| pair[0].end <= pair[1].start));
        assert_eq!(
            cuts.iter().map(|cut| cut.change_ms > 0).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert!(cuts.iter().all(|cut| cut.dropped.len() <= 1));

        let unrelated: Vec<_> = times.iter().rev().map(|time| times[419] - time).collect();
        assert!(split_fit(&unrelated, &rise, &cancel).is_none());
        voice.fill(0);
        assert!(split_fit(&times, &speech_rise(&voice), &cancel).is_none());
    }

    #[test]
    fn reference_cannot_override_silent_audio() {
        let (times, mut voice, reference) = dialogue(1.0, 480);
        voice.fill(0);
        let result = estimate(times, &voice, &reference, PROGRESS, &AtomicBool::new(false));
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("음성 시작점이 불명확")
        );
    }

    #[test]
    fn correction_rejects_cues_outside_the_video_or_collapsed_by_rounding() {
        let cue = || Cue {
            start: 11,
            end: 12,
            text: "대사".into(),
        };
        assert!(correct_cues(&mut [cue()], 1.0, -12, 100).is_err());
        assert!(correct_cues(&mut [cue()], 1.0, 89, 100).is_err());
        assert!(correct_cues(&mut [cue()], 0.5, 0, 100).is_err());
        let mut cues = [cue()];
        correct_cues(&mut cues, 1.0, -11, 1).unwrap();
        assert_eq!((cues[0].start, cues[0].end), (0, 1));
    }
}
