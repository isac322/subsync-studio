use crate::{
    media::{self, run_output, ReferenceTrack},
    model::{Analysis, Audio, Cue, Media, Progress, Task, Tools},
};
use anyhow::{anyhow, bail, Context, Result};
use std::io::{BufReader, Read};
use std::path::Path;
use std::process::{ChildStdout, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use webrtc_vad::{SampleRate, Vad, VadMode};

const FRAME_MS: i64 = 10;
const SEARCH_MS: i64 = 60_000;
const STEP_MS: i64 = 20;
const MAX_RESIDUAL_MS: i64 = 300;
const SEARCH_STEPS: usize = (2 * SEARCH_MS / STEP_MS + 1) as usize;
const VOICE_WINDOW: usize = 24;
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
        if let Some(reference) = selected
            .as_ref()
            .and_then(|track| track.indexed_starts(video, media))
        {
            progress(0.015, "자막 비교");
            if let Some((scale, shift_ms)) = crate::fit::align(&times, &reference, cancel) {
                let scale = (scale * 10_000_000.).round_ties_even() / 10_000_000.;
                let corrected: Vec<_> = times
                    .iter()
                    .map(|&x| scaled(x, scale).saturating_add(shift_ms))
                    .collect();
                if let Some(residuals) = verify_samples(
                    video,
                    audio,
                    media,
                    &corrected,
                    &reference,
                    tools,
                    Task { progress, cancel },
                )? {
                    correct_cues(&mut cues, scale, shift_ms, media.duration_ms)?;
                    check_cancel(cancel)?;
                    progress(0.99, "분석 완료");
                    return Ok((
                        Analysis {
                            cues,
                            scale,
                            shift_ms,
                            residuals,
                        },
                        true,
                    ));
                }
                check_cancel(cancel)?;
                progress(0., "전체 분석");
            }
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

    let (scale, shift_ms, residuals) = estimate(times, &voice, &reference, progress, cancel)?;
    correct_cues(&mut cues, scale, shift_ms, media.duration_ms)?;
    check_cancel(cancel)?;
    progress(0.99, "자막 시간 보정 완료");
    Ok((
        Analysis {
            cues,
            scale,
            shift_ms,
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
    let mut residuals = Vec::new();
    for (group, quarter) in windows.as_chunks::<3>().0.iter().enumerate() {
        let mut scores = [0.0; 91];
        for (j, starts) in quarter.iter().enumerate() {
            check_cancel(cancel)?;
            progress(
                0.03 + 0.90 * (group * 3 + j) as f32 / WINDOWS as f32,
                "음성 확인",
            );
            let origin = starts[0] - 2000;
            let mut command = Command::new(&tools.ffmpeg);
            command
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-ss",
                    &format!("{:.3}", origin as f64 / 1000.),
                    "-t",
                    "24",
                    "-i",
                ])
                .arg(video)
                .args([
                    "-map",
                    &format!("0:a:{}", audio.index),
                    "-af",
                    filter,
                    "-ac",
                    "1",
                    "-f",
                    "s16le",
                    "-",
                ]);
            let voice = match run_output(&mut command, "구간 확인 실패", cancel, |out| {
                read_voice(out, cancel, |_| {})
            }) {
                Ok(v) => v,
                Err(_) => {
                    check_cancel(cancel)?;
                    return Ok(None);
                }
            };
            let rise = speech_rise(&voice);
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
        fit.centers
            .push((segment[count / 2] as f64 + segment[(count - 1) / 2] as f64) * 0.5);
        const FRAME_STEP: i64 = STEP_MS / FRAME_MS;
        const _: () = assert!(FRAME_STEP == 2);
        for &time in segment {
            let first = time.div_euclid(FRAME_MS) - SEARCH_MS / FRAME_MS;
            let lane = &rise[first.rem_euclid(FRAME_STEP) as usize];
            let first = first.div_euclid(FRAME_STEP);
            let low = (-first).clamp(0, SEARCH_STEPS as i64) as usize;
            let high = (lane.len() as i64 - first).clamp(low as i64, SEARCH_STEPS as i64) as usize;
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
        assert!(verify_samples(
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
        .is_none());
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
        assert!(fit
            .scores
            .iter()
            .zip(scalar)
            .all(|(a, b)| (a - b).abs() < 1e-12));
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

    #[test]
    fn reference_cannot_override_silent_audio() {
        let (times, mut voice, reference) = dialogue(1.0, 480);
        voice.fill(0);
        let result = estimate(times, &voice, &reference, PROGRESS, &AtomicBool::new(false));
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("음성 시작점이 불명확"));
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
