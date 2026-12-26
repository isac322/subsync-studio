use std::{
    borrow::Cow,
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
};

const SECTIONS: usize = 12;
const BUCKET_MS: i64 = 16;
const PEAKS: usize = 4;

/// Finds a single affine transform supported by repeated millisecond matches throughout both cuts.
/// The inputs contain subtitle starts in ascending order; matching does not use subtitle text.
pub fn align(times: &[i64], reference: &[i64], cancel: &AtomicBool) -> Option<(f64, i64)> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let times = unique(times);
    let reference = unique(reference);
    let timeline = Timeline::new(&times)?;
    let target = Timeline::new(&reference)?;
    let scale = target.span as f64 / timeline.span as f64;
    // The extent ratio sets the search order, not the returned timing.
    let fit = find_fit(&times, &reference, timeline, target, scale, 0.008, cancel)
        .or_else(|| find_fit(&times, &reference, timeline, target, scale, 0.15, cancel))?;
    supported_run(&times, &reference, timeline, fit, cancel).then_some((fit.scale, fit.shift))
}

fn find_fit(
    times: &[i64],
    reference: &[i64],
    timeline: Timeline,
    target: Timeline,
    scale: f64,
    spread: f64,
    cancel: &AtomicBool,
) -> Option<Fit> {
    let mut early = Vec::new();
    let mut late = Vec::new();
    let slopes = (scale * (1.0 - spread), scale * (1.0 + spread));
    for (e, l) in [(1, 7), (2, 6)] {
        early.extend(local_peaks(
            times, reference, timeline, target, slopes, e, cancel,
        ));
        late.extend(local_peaks(
            times, reference, timeline, target, slopes, l, cancel,
        ));
    }

    let mut best = None::<Fit>;
    let mut rival = None::<Fit>;
    let mut pairs = Vec::new();
    let edge = 12_000_u64.max(target.span as u64 / 12);
    for a in &early {
        for b in &late {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let slope = (b.y - a.y) / (b.x - a.x) as f64;
            if !(0.85 * scale..=1.15 * scale).contains(&slope)
                || (a.slope - slope).abs() > 0.025 * scale
                || (b.slope - slope).abs() > 0.025 * scale
            {
                continue;
            }
            let line = Line {
                scale: slope,
                y: a.y - (a.x - timeline.start) as f64 * slope,
            };
            let Some(candidate) = refine(times, reference, timeline, line, &mut pairs) else {
                continue;
            };
            if candidate.map(timeline.start).abs_diff(target.start) > edge
                || candidate
                    .map(timeline.start + timeline.span)
                    .abs_diff(target.start + target.span)
                    > edge
            {
                continue;
            }
            if let Some(previous) = best {
                let distinct = previous.distinct(candidate, timeline);
                if candidate.support > previous.support {
                    if distinct {
                        rival = Some(previous);
                    }
                    best = Some(candidate);
                } else if distinct && rival.is_none_or(|other| candidate.support > other.support) {
                    rival = Some(candidate);
                }
            } else {
                best = Some(candidate);
            }
        }
    }

    let fit = best?;
    if rival
        .is_some_and(|other| fit.distinct(other, timeline) && other.support * 5 >= fit.support * 4)
    {
        return None;
    }
    Some(fit)
}

fn unique(starts: &[i64]) -> Cow<'_, [i64]> {
    if starts.windows(2).any(|pair| pair[0] == pair[1]) {
        let mut starts = starts.to_vec();
        starts.dedup();
        Cow::Owned(starts)
    } else {
        Cow::Borrowed(starts)
    }
}

#[derive(Clone, Copy)]
struct Timeline {
    start: i64,
    span: i64,
}

impl Timeline {
    fn new(starts: &[i64]) -> Option<Self> {
        let (&start, &end) = (starts.first()?, starts.last()?);
        // Leave room for signed arithmetic and sub-millisecond floating-point precision.
        let span = end.checked_sub(start)?;
        (starts.len() >= 4 * SECTIONS
            && span > SECTIONS as i64
            && start.unsigned_abs() < 1 << 44
            && end.unsigned_abs() < 1 << 44)
            .then_some(Self { start, span })
    }

    fn section(self, x: i64) -> usize {
        (((x - self.start) * SECTIONS as i64 / self.span) as usize).min(SECTIONS - 1)
    }
}

#[derive(Clone, Copy)]
struct Anchor {
    x: i64,
    y: f64,
    slope: f64,
    votes: u8,
}

fn local_peaks(
    times: &[i64],
    reference: &[i64],
    timeline: Timeline,
    target: Timeline,
    slopes: (f64, f64),
    eighth: i64,
    cancel: &AtomicBool,
) -> Vec<Anchor> {
    let x = timeline.start + timeline.span * eighth / 8;
    let center = target.start + target.span * eighth / 8;
    let center_index = times.partition_point(|&t| t < x);
    let window = 240_000_i64.min(timeline.span / 16);
    let start = times
        .partition_point(|&t| t < x - window)
        .max(center_index.saturating_sub(40));
    let end = times
        .partition_point(|&t| t <= x + window)
        .min(center_index + 40);
    let local = &times[start..end];
    if local.len() < 6 {
        return Vec::new();
    }
    let (low_slope, high_slope) = slopes;
    let radius = (target.span * 8 / 100).clamp(12_000, 1_200_000);
    let margin = (window as f64 * high_slope).ceil() as i64;
    let lower = center - radius;
    let upper = center + radius;
    let search = &reference[reference.partition_point(|&t| t < lower - margin)
        ..reference.partition_point(|&t| t <= upper + margin)];
    if search.len() > 1024 {
        return Vec::new();
    }
    let bins = ((upper - lower) / BUCKET_MS + 1) as usize;
    let mut counts = vec![0_u8; bins];
    let mut used = Vec::with_capacity(bins.min(local.len() * search.len()));
    let extent = (x - local[0]).max(local[local.len() - 1] - x) as f64;
    // Aim for half a bucket between adjacent trials; cap work for broad searches.
    let steps = ((high_slope - low_slope) * extent / (BUCKET_MS as f64 / 2.0))
        .ceil()
        .clamp(1.0, 4096.0) as u32;
    let min_votes = 4.max(local.len().div_ceil(12)) as u8;
    let mut peaks: Vec<Anchor> = Vec::with_capacity(PEAKS);
    for step in 0..=steps {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let slope = low_slope + (high_slope - low_slope) * f64::from(step) / f64::from(steps);
        for &time in local {
            let delta = ((time - x) as f64 * slope).round_ties_even() as i64;
            let first = search.partition_point(|&r| r < lower + delta);
            let mut previous = usize::MAX;
            for &r in &search[first..] {
                let y = r - delta;
                if y > upper {
                    break;
                }
                let bin = ((y - lower) / BUCKET_MS) as usize;
                if bin != previous {
                    if counts[bin] == 0 {
                        used.push(bin);
                    }
                    counts[bin] += 1;
                    previous = bin;
                }
            }
        }
        for bin in used.drain(..) {
            let votes = std::mem::take(&mut counts[bin]);
            if votes < min_votes {
                continue;
            }
            let y = (lower + bin as i64 * BUCKET_MS + BUCKET_MS / 2) as f64;
            let anchor = Anchor { x, y, slope, votes };
            if let Some(previous) = peaks.iter_mut().find(|peak| (peak.y - y).abs() <= 48.0) {
                if votes > previous.votes {
                    *previous = anchor;
                }
            } else if peaks.len() < PEAKS {
                peaks.push(anchor);
            } else if let Some(weakest) = peaks.iter_mut().min_by_key(|peak| peak.votes) {
                if votes > weakest.votes {
                    *weakest = anchor;
                }
            }
        }
    }
    peaks
}

#[derive(Clone, Copy)]
struct Line {
    scale: f64,
    y: f64,
}

#[derive(Clone, Copy)]
struct Fit {
    scale: f64,
    shift: i64,
    support: usize,
}

impl Fit {
    fn map(self, t: i64) -> i64 {
        (t as f64 * self.scale).round_ties_even() as i64 + self.shift
    }

    fn distinct(self, other: Self, timeline: Timeline) -> bool {
        [timeline.start, timeline.start + timeline.span]
            .iter()
            .any(|&x| self.map(x).abs_diff(other.map(x)) > 3)
    }
}

fn refine(
    times: &[i64],
    reference: &[i64],
    timeline: Timeline,
    mut line: Line,
    pairs: &mut Vec<(f64, f64)>,
) -> Option<Fit> {
    for radius in [26.0, 6.0, 2.0] {
        pairs.clear();
        let mut remaining = reference;
        let mut section_support = [0; SECTIONS];
        for &time in times {
            let x = (time - timeline.start) as f64;
            let predicted = x * line.scale + line.y;
            while remaining
                .get(1)
                .is_some_and(|&next| next as f64 <= predicted)
            {
                remaining = &remaining[1..];
            }
            let left = remaining[0] as f64;
            let y = remaining.get(1).map_or(left, |&r| {
                if (r as f64 - predicted).abs() < (left - predicted).abs() {
                    r as f64
                } else {
                    left
                }
            });
            if (y - predicted).abs() <= radius {
                pairs.push((x, y));
                section_support[timeline.section(time)] += 1;
            }
        }
        if section_support.iter().any(|&count| count < 3) || pairs.len() * 10 < times.len() {
            return None;
        }
        let (sx, sy) = pairs
            .iter()
            .fold((0.0, 0.0), |(sx, sy), &(x, y)| (sx + x, sy + y));
        let mx = sx / pairs.len() as f64;
        let my = sy / pairs.len() as f64;
        let (xx, xy) = pairs.iter().fold((0.0, 0.0), |(xx, xy), &(x, y)| {
            let dx = x - mx;
            (xx + dx * dx, xy + dx * (y - my))
        });
        let scale = xy / xx;
        line = Line {
            scale,
            y: my - scale * mx,
        };
    }

    let mut totals = [0_usize; SECTIONS];
    for &time in times {
        totals[timeline.section(time)] += 1;
    }
    let mut best = None::<Fit>;
    // Search around the regression at sub-millisecond increments across the timeline. A
    // candidate's integer residual histogram must have the same peak in every section.
    let resolution = 1.0 / timeline.span as f64;
    let scales = std::iter::once(1.0)
        .filter(|&scale| (scale - line.scale).abs() <= resolution)
        .chain((0..=32).map(|i| {
            let step = if i % 2 == 0 { i / 2 } else { -(i + 1) / 2 };
            line.scale + f64::from(step) * resolution / 16.0
        }));
    for candidate_scale in scales {
        let intercept = line.y + (line.scale - candidate_scale) * (timeline.span as f64 / 2.0)
            - candidate_scale * timeline.start as f64;
        let center_shift = intercept.round_ties_even() as i64;
        let mut counts = [[0; SECTIONS]; 5];
        for &(x, y) in &*pairs {
            let time = x as i64 + timeline.start;
            let residual =
                y as i64 - (time as f64 * candidate_scale).round_ties_even() as i64 - center_shift;
            if (-2..=2).contains(&residual) {
                counts[(residual + 2) as usize][timeline.section(time)] += 1;
            }
        }
        for (bin, sections) in counts.iter().enumerate() {
            if sections
                .iter()
                .zip(totals)
                .any(|(&exact, total)| exact < 3.max(total.div_ceil(16)))
            {
                continue;
            }
            let support = sections.iter().sum::<usize>();
            if support * 10 >= times.len() && best.is_none_or(|fit| support > fit.support) {
                best = Some(Fit {
                    scale: candidate_scale,
                    shift: center_shift + bin as i64 - 2,
                    support,
                });
            }
        }
    }
    best
}

// Other languages can omit entire scenes. Bound the unsupported gaps and distinguish
// those omissions from passages that match strongly at a different offset.
fn supported_run(
    times: &[i64],
    reference: &[i64],
    timeline: Timeline,
    fit: Fit,
    cancel: &AtomicBool,
) -> bool {
    let mut remaining = reference;
    let mut start = 0;
    let mut offsets = HashMap::new();
    for (index, &time) in times.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let y = fit.map(time);
        while remaining.first().is_some_and(|&r| r < y - 1) {
            remaining = &remaining[1..];
        }
        if remaining.first().is_some_and(|&r| r <= y + 1) {
            if !supported_gap(
                &times[start..index],
                time,
                reference,
                timeline,
                fit,
                &mut offsets,
            ) {
                return false;
            }
            remaining = &remaining[1..];
            start = index + 1;
        }
    }
    supported_gap(
        &times[start..],
        times[times.len() - 1],
        reference,
        timeline,
        fit,
        &mut offsets,
    )
}

fn supported_gap(
    gap: &[i64],
    end: i64,
    reference: &[i64],
    timeline: Timeline,
    fit: Fit,
    offsets: &mut HashMap<i64, [usize; 2]>,
) -> bool {
    let Some(&first) = gap.first() else {
        return true;
    };
    if gap.len() >= 56 || end - first > timeline.span / 14 {
        return false;
    }
    if gap.len() < 8 {
        return true;
    }
    offsets.clear();
    for (index, &time) in gap.iter().enumerate() {
        let y = fit.map(time);
        let from = reference.partition_point(|&r| r < y - 10_000);
        let half = usize::from(index >= gap.len() / 2);
        for &r in reference[from..].iter().take_while(|&&r| r <= y + 10_000) {
            let count = offsets.entry(r - y).or_default();
            count[half] += 1;
            if count[0] >= 3 && count[1] >= 3 && count[0] + count[1] >= gap.len().div_ceil(3) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts(mut seed: u32) -> Vec<i64> {
        let mut t = 20_000;
        (0..900)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                t += 900 + i64::from(seed % 9500);
                t
            })
            .collect()
    }

    fn translate(times: &[i64], scale: f64, shift: i64) -> Vec<i64> {
        let mut reference: Vec<_> = times
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 3 != 1)
            .map(|(_, &t)| (t as f64 * scale).round_ties_even() as i64 + shift)
            .collect();
        reference.extend(starts(2).into_iter().skip(80).step_by(3));
        reference.sort_unstable();
        reference
    }

    fn assert_fit(times: &[i64], scale: f64, shift: i64) {
        let (fitted, delay) = align(
            times,
            &translate(times, scale, shift),
            &AtomicBool::new(false),
        )
        .unwrap();
        for &t in [times.first().unwrap(), times.last().unwrap()] {
            assert!((t as f64 * (fitted - scale) + (delay - shift) as f64).abs() < 0.6);
        }
    }

    #[test]
    fn finds_constant_offset_in_different_subtitle_edits() {
        assert_fit(&starts(1), 1.0, -7834);
    }

    #[test]
    fn finds_arbitrary_drift_in_either_direction() {
        let times = starts(1);
        assert_fit(&times, 1.037_217, 951);
        assert_fit(&times, 0.972_376, -2010);
    }

    #[test]
    fn rejects_unrelated_starts() {
        assert!(align(&starts(1), &starts(2), &AtomicBool::new(false)).is_none());
    }

    #[test]
    fn rejects_middle_discontinuity_even_with_matching_ends() {
        let times = starts(1);
        let mut reference = times.clone();
        // Short enough to leave a majority of correct cues in the surrounding section.
        for t in &mut reference[365..390] {
            *t += 1400;
        }
        reference.sort_unstable();
        assert!(align(&times, &reference, &AtomicBool::new(false)).is_none());
    }
}
