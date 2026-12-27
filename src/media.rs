use crate::model::*;
use anyhow::{Context, Result, bail, ensure};
use encoding_rs::{EUC_KR, UTF_16BE, UTF_16LE};
use serde_json::Value;
use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

const CANCEL_POLL: Duration = Duration::from_millis(25);

struct RunningChild {
    child: Child,
    reaped: bool,
}

impl Drop for RunningChild {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        // Kill the tool's group before reaping it. A wrapper can exit while its
        // descendants still hold the stdout pipe open.
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).context("파일의 절대 경로를 확인하지 못했습니다.")
}

fn run_captured<T: Send>(
    command: &mut Command,
    failure: &str,
    cancel: &AtomicBool,
    read_stdout: impl FnOnce(ChildStdout) -> Result<T> + Send,
) -> Result<(T, ExitStatus, File)> {
    cancelled(cancel)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        #[cfg(target_os = "linux")]
        {
            let parent = std::process::id() as libc::pid_t;
            // Stop writers before they can continue filling a deleted output.
            // Only async-signal-safe syscalls run between fork and exec.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        return Err(io::Error::from_raw_os_error(libc::ECANCELED));
                    }
                    Ok(())
                });
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let diagnostics = tempfile::tempfile().context("도구 로그 파일을 만들지 못했습니다.")?;
    let log = diagnostics
        .try_clone()
        .context("도구 로그 파일을 열지 못했습니다.")?;
    let (value, status) = std::thread::scope(|scope| -> Result<_> {
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .with_context(|| format!("{failure}: {}", command.get_program().to_string_lossy()))?;
        let mut running = RunningChild {
            child,
            reaped: false,
        };
        let stdout = running.child.stdout.take().expect("piped stdout");
        let (send, receive) = mpsc::sync_channel(1);
        scope.spawn(move || {
            let _ = send.send(read_stdout(stdout));
        });
        let value = loop {
            cancelled(cancel)?;
            match receive.recv_timeout(CANCEL_POLL) {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("도구 출력 읽기가 중단되었습니다.")
                }
            }
        };
        let status = loop {
            cancelled(cancel)?;
            match running
                .child
                .try_wait()
                .context("도구의 종료 상태를 확인하지 못했습니다.")?
            {
                Some(status) => break status,
                None => std::thread::sleep(CANCEL_POLL),
            }
        };
        // try_wait already reaped the tool. Its PID may now be reused.
        running.reaped = true;
        Ok((value, status))
    })?;
    Ok((value, status, diagnostics))
}

fn check_status(
    status: ExitStatus,
    mut diagnostics: File,
    failure: &str,
    fallback: &[u8],
) -> Result<()> {
    if !status.success() {
        let mut stderr = Vec::new();
        if diagnostics.rewind().is_ok() {
            let _ = diagnostics.take(8192).read_to_end(&mut stderr);
        }
        let message = String::from_utf8_lossy(&stderr);
        if message.trim().is_empty() {
            bail!(
                "{failure} ({status}): {}",
                String::from_utf8_lossy(fallback).trim()
            );
        }
        bail!("{failure} ({status}): {}", message.trim());
    }
    Ok(())
}

pub(crate) fn run_output<T: Send>(
    command: &mut Command,
    failure: &str,
    cancel: &AtomicBool,
    read_stdout: impl FnOnce(ChildStdout) -> Result<T> + Send,
) -> Result<T> {
    let (value, status, diagnostics) = run_captured(command, failure, cancel, read_stdout)?;
    check_status(status, diagnostics, failure, &[])?;
    Ok(value)
}

fn read_all(mut stdout: ChildStdout) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    stdout.read_to_end(&mut output)?;
    Ok(output)
}

fn run(command: &mut Command, phase: &str, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let (output, status, diagnostics) = run_captured(command, phase, cancel, read_all)?;
    check_status(status, diagnostics, phase, &output)?;
    Ok(output)
}

// mkvmerge leaves out everything it could not read from the file.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Identification {
    container: Value,
    tracks: Vec<Value>,
    chapters: Value,
    errors: Vec<Value>,
}

fn identify(video: &Path, tools: &Tools, cancel: &AtomicBool) -> Result<Identification> {
    let failure = "영상 정보를 읽지 못했습니다.";
    let (json, status, diagnostics) = run_captured(
        Command::new(&tools.mkvmerge).arg("-J").arg(video),
        failure,
        cancel,
        read_all,
    )?;
    let info = serde_json::from_slice::<Identification>(&json);
    if let Ok(info) = &info {
        ensure!(
            info.errors.is_empty(),
            "영상 파일을 읽을 수 없습니다. 파일이 손상되었거나 읽기 권한이 없습니다."
        );
    }
    check_status(status, diagnostics, failure, &json)?;
    let info = info.context("영상 정보의 형식이 올바르지 않습니다.")?;
    ensure!(
        info.container["supported"] == true,
        "영상 파일을 인식할 수 없습니다. MKV가 아니거나 손상된 파일입니다."
    );
    Ok(info)
}

fn flag(track: &Value, name: &str, default: bool) -> bool {
    track["properties"][name].as_bool().unwrap_or(default)
}

fn text_property<'a>(track: &'a Value, name: &str) -> Option<&'a str> {
    track["properties"][name]
        .as_str()
        .filter(|text| !text.is_empty())
}

fn track_id(track: &Value) -> Result<u64> {
    track["id"]
        .as_u64()
        .context("영상 트랙 번호를 확인하지 못했습니다.")
}

fn audio_tracks(tracks: &[Value]) -> impl Iterator<Item = &Value> {
    tracks.iter().filter(|track| track["type"] == "audio")
}

pub fn inspect(video: &Path, tools: &Tools, cancel: &AtomicBool) -> Result<Media> {
    cancelled(cancel)?;
    let video = absolute(video)?;
    ensure!(
        video.is_file(),
        "일반 영상 파일을 선택하세요: {}",
        video.display()
    );
    let Identification {
        container,
        tracks,
        chapters,
        ..
    } = identify(&video, tools, cancel)?;
    let duration_ms = match container["properties"]["duration"]
        .as_i64()
        .map(|ns| ns / 1_000_000)
    {
        Some(ms) if ms > 0 => ms,
        _ => {
            let raw = run(
                Command::new(&tools.ffprobe)
                    .args([
                        "-v",
                        "error",
                        "-show_entries",
                        "format=duration",
                        "-of",
                        "default=nw=1:nk=1",
                    ])
                    .arg(&video),
                "영상 길이를 읽지 못했습니다.",
                cancel,
            )?;
            let ms = String::from_utf8_lossy(&raw)
                .trim()
                .parse::<f64>()
                .context("영상 길이의 형식이 올바르지 않습니다.")?
                * 1_000.0;
            ensure!(
                (1.0..i64::MAX as f64).contains(&ms),
                "영상 길이를 확인할 수 없습니다."
            );
            ms as i64
        }
    };
    let audio: Vec<_> = audio_tracks(&tracks)
        .enumerate()
        .map(|(index, track)| Audio {
            name: text_property(track, "track_name")
                .or_else(|| track["codec"].as_str())
                .unwrap_or("")
                .to_owned(),
            language: text_property(track, "language")
                .or_else(|| text_property(track, "language_ietf"))
                .unwrap_or("und")
                .to_owned(),
            default: flag(track, "default_track", true),
            index,
        })
        .collect();
    Ok(Media {
        duration_ms,
        audio,
        tracks,
        chapters,
    })
}

fn primary(tag: &str) -> &str {
    tag.split_once('-').map_or(tag, |(language, _)| language)
}

fn korean(tag: &str) -> bool {
    let lang = primary(tag);
    lang.eq_ignore_ascii_case("ko") || lang.eq_ignore_ascii_case("kor")
}

fn known_language(tag: &str) -> bool {
    let lang = primary(tag);
    !lang.is_empty()
        && !korean(tag)
        && !["und", "mis", "mul", "zxx", "x"]
            .iter()
            .any(|code| lang.eq_ignore_ascii_case(code))
}

fn reference_track<'a>(tracks: &'a [Value], audio: &Audio) -> Option<(usize, &'a Value)> {
    let source = audio_tracks(tracks).nth(audio.index)?;
    let modern = text_property(source, "language_ietf");
    let legacy = text_property(source, "language").unwrap_or(&audio.language);
    if modern.is_some_and(korean) || korean(legacy) {
        return None;
    }
    let modern = modern.filter(|tag| known_language(tag));
    tracks
        .iter()
        .filter(|track| track["type"] == "subtitles")
        .enumerate()
        .filter_map(|(ordinal, track)| {
            if track["properties"]["codec_id"] != "S_TEXT/UTF8"
                || flag(track, "forced_track", false)
                || !flag(track, "enabled_track", true)
            {
                return None;
            }
            let tag = text_property(track, "language_ietf");
            let lang = text_property(track, "language");
            if tag.is_some_and(korean) || lang.is_some_and(korean) {
                return None;
            }
            let rank = match (modern, tag.filter(|tag| known_language(tag))) {
                (Some(left), Some(right)) => {
                    if left.eq_ignore_ascii_case(right) {
                        0
                    } else if primary(left).eq_ignore_ascii_case(primary(right)) {
                        1
                    } else {
                        return None;
                    }
                }
                _ if known_language(legacy)
                    && lang.is_some_and(|lang| legacy.eq_ignore_ascii_case(lang)) =>
                {
                    2
                }
                _ => return None,
            };
            Some((
                (
                    rank,
                    flag(track, "flag_hearing_impaired", false),
                    !flag(track, "default_track", true),
                ),
                (ordinal, track),
            ))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, selected)| selected)
}

pub fn audio_channel_count(media: &Media, audio: &Audio) -> Option<u64> {
    audio_tracks(&media.tracks).nth(audio.index)?["properties"]["audio_channels"].as_u64()
}

fn extract(
    video: &Path,
    id: u64,
    path: &Path,
    tools: &Tools,
    cancel: &AtomicBool,
    progress: impl Fn(f32) + Send,
) -> Result<Vec<Cue>> {
    let mut target = OsString::from(format!("{id}:"));
    target.push(path);
    run_tool(
        Command::new(&tools.mkvextract)
            .arg("--gui-mode")
            .arg(video)
            .arg("tracks")
            .arg(target),
        progress,
        cancel,
    )
    .context("내장 자막을 추출하지 못했습니다.")?;
    read_srt(path)
}

pub struct ReferenceTrack {
    pub ordinal: usize,
    id: u64,
}

impl ReferenceTrack {
    pub fn indexed_starts(&self, video: &Path, media: &Media) -> Option<Vec<i64>> {
        let props = &media
            .tracks
            .iter()
            .find(|t| t["id"].as_u64() == Some(self.id))?["properties"];
        let starts = crate::index::starts(video, props["number"].as_u64()?)?;
        if let Some(count) = props["tag_number_of_frames"]
            .as_str()
            .and_then(|v| v.parse::<usize>().ok())
            && starts.len() != count
        {
            return None;
        }
        Some(starts)
    }

    pub fn extract(
        &self,
        video: &Path,
        path: &Path,
        tools: &Tools,
        cancel: &AtomicBool,
        progress: impl Fn(f32) + Send,
    ) -> Result<Vec<Cue>> {
        extract(&absolute(video)?, self.id, path, tools, cancel, progress)
    }
}

pub fn select_reference(media: &Media, audio: &Audio) -> Result<Option<ReferenceTrack>> {
    reference_track(&media.tracks, audio)
        .map(|(ordinal, track)| {
            Ok(ReferenceTrack {
                ordinal,
                id: track_id(track)?,
            })
        })
        .transpose()
}

fn decode_srt(bytes: &[u8]) -> Result<Cow<'_, str>> {
    for (bom, encoding) in [(&[0xff, 0xfe][..], UTF_16LE), (&[0xfe, 0xff][..], UTF_16BE)] {
        if let Some(bytes) = bytes.strip_prefix(bom) {
            return encoding
                .decode_without_bom_handling_and_without_replacement(bytes)
                .context("UTF-16 자막을 읽지 못했습니다.");
        }
    }
    if let Some(bytes) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Ok(Cow::Borrowed(
            std::str::from_utf8(bytes).context("UTF-8 자막을 읽지 못했습니다.")?,
        ));
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(Cow::Borrowed(text));
    }
    EUC_KR
        .decode_without_bom_handling_and_without_replacement(bytes)
        .context("자막 인코딩을 읽지 못했습니다. UTF-8, UTF-16 또는 CP949로 저장하세요.")
}

fn parse_timestamp(timestamp: &str) -> Option<i64> {
    let (hours, tail) = timestamp.split_once(':')?;
    let (minutes, tail) = tail.split_once(':')?;
    let (seconds, ms) = tail.split_once([',', '.'])?;
    if minutes.len() != 2 || seconds.len() != 2 || ms.len() != 3 {
        return None;
    }
    fn number(text: &str) -> Option<i64> {
        if text.bytes().all(|byte| byte.is_ascii_digit()) {
            text.parse().ok()
        } else {
            None
        }
    }
    let (hours, minutes, seconds, ms) = (
        number(hours)?,
        number(minutes)?,
        number(seconds)?,
        number(ms)?,
    );
    if minutes >= 60 || seconds >= 60 {
        return None;
    }
    hours
        .checked_mul(3_600_000)?
        .checked_add(minutes * 60_000 + seconds * 1_000 + ms)
}

fn cue_times(line: &str) -> Option<(i64, i64)> {
    let (start, end) = line.split_once("-->")?;
    Some((
        parse_timestamp(start.trim())?,
        parse_timestamp(end.split_ascii_whitespace().next()?)?,
    ))
}

fn parse_srt(text: &str) -> Result<Vec<Cue>> {
    let mut lines = text.lines().enumerate().peekable();
    let mut cues = Vec::new();
    while let Some((mut line_number, mut line)) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        if line.trim().bytes().all(|byte| byte.is_ascii_digit()) {
            (line_number, line) = lines
                .next()
                .context("자막 번호 뒤에 표시 시간이 없습니다.")?;
        }
        let (start, end) = cue_times(line)
            .filter(|(start, end)| start < end)
            .with_context(|| {
                format!(
                    "자막 {}번째 줄의 표시 시간이 올바르지 않습니다.",
                    line_number + 1
                )
            })?;
        let mut text = String::new();
        while let Some(&(line_number, line)) = lines.peek() {
            if line.trim().is_empty() {
                break;
            }
            ensure!(
                !line.contains('\0'),
                "자막 {}번째 줄에 널 문자가 있습니다.",
                line_number + 1
            );
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(line);
            lines.next();
        }
        ensure!(
            !text.is_empty(),
            "자막 {}번째 줄 뒤에 표시할 내용이 없습니다.",
            line_number + 1
        );
        cues.push(Cue { start, end, text });
    }
    ensure!(!cues.is_empty(), "파일에 표시할 자막이 없습니다.");
    Ok(cues)
}

pub fn read_srt(path: &Path) -> Result<Vec<Cue>> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("자막 파일을 열지 못했습니다: {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file(),
        "일반 자막 파일을 선택하세요: {}",
        path.display()
    );
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(usize::try_from(metadata.len())?)
        .context("자막 파일이 너무 큽니다.")?;
    file.read_to_end(&mut bytes)
        .with_context(|| format!("자막 파일을 읽지 못했습니다: {}", path.display()))?;
    let text = decode_srt(&bytes)?;
    let text = if text
        .as_bytes()
        .iter()
        .enumerate()
        .any(|(i, byte)| *byte == b'\r' && text.as_bytes().get(i + 1) != Some(&b'\n'))
    {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        text
    };
    parse_srt(&text).with_context(|| format!("자막 파일을 확인하세요: {}", path.display()))
}

fn timestamp(out: &mut impl Write, ms: i64) -> io::Result<()> {
    write!(
        out,
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}

fn write_cues(out: &mut impl Write, cues: &[Cue]) -> io::Result<()> {
    for (i, cue) in cues.iter().enumerate() {
        writeln!(out, "{}", i + 1)?;
        timestamp(out, cue.start)?;
        out.write_all(b" --> ")?;
        timestamp(out, cue.end)?;
        writeln!(out)?;
        for line in cue.text.lines() {
            writeln!(out, "{line}")?;
        }
        writeln!(out)?;
    }
    out.flush()
}

fn validate_cues(cues: &[Cue]) -> Result<()> {
    ensure!(!cues.is_empty(), "저장할 자막이 없습니다.");
    for (i, cue) in cues.iter().enumerate() {
        ensure!(
            cue.start >= 0 && cue.end > cue.start,
            "자막 {}번의 표시 시간이 올바르지 않습니다.",
            i + 1
        );
        ensure!(
            !cue.text.contains(['\r', '\0'])
                && !cue.text.split('\n').any(|line| line.trim().is_empty()),
            "자막 {}번에 빈 줄이나 지원하지 않는 문자가 있습니다.",
            i + 1
        );
    }
    Ok(())
}

pub fn write_srt(path: &Path, cues: &[Cue]) -> Result<()> {
    validate_cues(cues)?;
    let file = File::create_new(path)
        .with_context(|| format!("자막 파일을 만들지 못했습니다: {}", path.display()))?;
    write_cues(&mut BufWriter::new(file), cues)
        .with_context(|| format!("자막 파일을 저장하지 못했습니다: {}", path.display()))
}

pub(crate) fn preview_stream(cues: &[Cue]) -> Result<std::ffi::CString> {
    validate_cues(cues)?;
    let mut stream = b"memory://".to_vec();
    write_cues(&mut stream, cues)?;
    Ok(std::ffi::CString::new(stream)?)
}

fn cancelled(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "작업을 취소했습니다.");
    Ok(())
}

fn check_output(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(_) => bail!("결과 파일이 이미 있습니다: {}", path.display()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error)
            .with_context(|| format!("결과 경로를 확인하지 못했습니다: {}", path.display())),
    }
}

fn mux_progress(line: &str) -> Option<f32> {
    let value = line
        .strip_prefix("#GUI#progress ")
        .or_else(|| line.strip_prefix("#GUI#progress#percent="))
        .or_else(|| line.strip_prefix("Progress: "))?;
    let percent: u8 = value.trim().trim_end_matches('%').parse().ok()?;
    (percent <= 100).then_some(f32::from(percent) / 100.0)
}

fn run_tool(
    command: &mut Command,
    progress: impl Fn(f32) + Send,
    cancel: &AtomicBool,
) -> Result<()> {
    let failure = format!("{} 실행 실패", command.get_program().to_string_lossy());
    let (last_line, status, diagnostics) =
        run_captured(command, &failure, cancel, move |stdout| {
            let mut reader = BufReader::new(stdout);
            let mut line = Vec::new();
            let mut diagnostic = String::new();
            let mut reported = 0.0;
            loop {
                line.clear();
                if reader.read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                let decoded = String::from_utf8_lossy(&line);
                let line = decoded.trim();
                if let Some(fraction) = mux_progress(line) {
                    if fraction > reported {
                        reported = fraction;
                        progress(fraction);
                    }
                } else {
                    let message = line.strip_prefix("#GUI#error ").unwrap_or(line);
                    if !message.is_empty() && !message.starts_with("#GUI#") {
                        diagnostic.clear();
                        diagnostic.push_str(message);
                    }
                }
            }
            Ok(diagnostic)
        })?;
    check_status(status, diagnostics, &failure, last_line.as_bytes())
}

fn same_track(before: &Value, after: &Value) -> bool {
    before["type"] == after["type"]
        && ["codec_id", "language", "track_name"]
            .iter()
            .all(|name| text_property(before, name) == text_property(after, name))
        && text_property(before, "language_ietf").is_none_or(|language| {
            text_property(after, "language_ietf")
                .is_some_and(|actual| language.eq_ignore_ascii_case(actual))
        })
        && [
            ("default_track", true),
            ("forced_track", false),
            ("enabled_track", true),
            ("flag_hearing_impaired", false),
            ("flag_visual_impaired", false),
            ("flag_text_descriptions", false),
            ("flag_original", false),
            ("flag_commentary", false),
        ]
        .iter()
        .all(|(name, default)| flag(before, name, *default) == flag(after, name, *default))
}

fn language_matches(track: &Value, language: &str) -> bool {
    // ISO 639-2 has distinct bibliographic and terminological codes for these languages.
    const ALIASES: [(&str, &str); 20] = [
        ("alb", "sqi"),
        ("arm", "hye"),
        ("baq", "eus"),
        ("bur", "mya"),
        ("chi", "zho"),
        ("cze", "ces"),
        ("dut", "nld"),
        ("fre", "fra"),
        ("geo", "kat"),
        ("ger", "deu"),
        ("gre", "ell"),
        ("ice", "isl"),
        ("mac", "mkd"),
        ("mao", "mri"),
        ("may", "msa"),
        ("per", "fas"),
        ("rum", "ron"),
        ("slo", "slk"),
        ("tib", "bod"),
        ("wel", "cym"),
    ];
    ["language", "language_ietf"]
        .into_iter()
        .filter_map(|name| text_property(track, name))
        .any(|actual| {
            actual.eq_ignore_ascii_case(language)
                || (!language.contains('-') && primary(actual).eq_ignore_ascii_case(language))
                || ALIASES.iter().any(|(a, b)| {
                    (actual.eq_ignore_ascii_case(a) && language.eq_ignore_ascii_case(b))
                        || (actual.eq_ignore_ascii_case(b) && language.eq_ignore_ascii_case(a))
                })
        })
}

pub fn merge(
    video: &Path,
    output: &Path,
    media: &Media,
    cues: &[Cue],
    meta: &Metadata,
    tools: &Tools,
    Task { progress, cancel }: Task<'_>,
) -> Result<()> {
    cancelled(cancel)?;
    let video = absolute(video)?;
    let output = absolute(output)?;
    check_output(&output)?;
    ensure!(
        cues.iter().all(|cue| cue.end <= media.duration_ms),
        "영상이 끝난 뒤에 표시되는 자막이 있습니다."
    );
    let parent = output
        .parent()
        .context("결과 파일의 폴더를 확인하지 못했습니다.")?;
    let folder = crate::scratch::Workspace::new(parent)?;
    let corrected = folder.path().join("corrected.srt");
    progress(0.0, "보정 자막 저장 중");
    write_srt(&corrected, cues)?;
    let result = tempfile::Builder::new()
        .suffix(".mkv")
        .tempfile_in(folder.path())
        .context("임시 영상 파일을 만들지 못했습니다.")?
        .into_temp_path();
    let mut order = String::new();
    for track in &media.tracks {
        use std::fmt::Write;
        write!(order, "0:{},", track_id(track)?).expect("writing to String");
    }
    order.push_str("1:0");
    let yes_no = |flag| if flag { "0:yes" } else { "0:no" };
    let language = if meta.language.trim().is_empty() {
        "und"
    } else {
        meta.language.trim()
    };
    let mut command = Command::new(&tools.mkvmerge);
    command
        .args([
            "--gui-mode",
            "--ui-language",
            "en_US",
            "--normalize-language-ietf",
            "off",
            "--track-order",
        ])
        .arg(order)
        .arg("-o")
        .arg(&result)
        .arg(&video)
        .arg("--language")
        .arg(format!("0:{language}"))
        .args([
            "--default-track-flag",
            yes_no(meta.default),
            "--forced-display-flag",
            yes_no(meta.forced),
            "--hearing-impaired-flag",
            yes_no(meta.sdh),
            "--sub-charset",
            "0:UTF-8",
        ]);
    if !meta.name.is_empty() {
        command.arg("--track-name").arg(format!("0:{}", meta.name));
    }
    command.arg(&corrected);
    cancelled(cancel)?;
    progress(0.05, "영상과 자막 합치는 중");
    run_tool(
        &mut command,
        |f| progress(0.05 + f * 0.83, "영상과 자막 합치는 중"),
        cancel,
    )?;
    cancelled(cancel)?;
    progress(0.90, "트랙과 챕터 확인 중");
    let merged = identify(&result, tools, cancel)?;
    let (new, existing) = merged
        .tracks
        .split_last()
        .context("결과 파일에 트랙이 없습니다.")?;
    ensure!(
        existing.len() == media.tracks.len()
            && media
                .tracks
                .iter()
                .zip(existing)
                .all(|(a, b)| same_track(a, b))
            && merged.chapters == media.chapters,
        "합친 파일에서 기존 트랙이나 챕터가 달라졌습니다."
    );
    ensure!(
        new["type"] == "subtitles"
            && new["properties"]["codec_id"] == "S_TEXT/UTF8"
            && language_matches(new, language)
            && text_property(new, "track_name").unwrap_or("") == meta.name
            && flag(new, "default_track", true) == meta.default
            && flag(new, "forced_track", false) == meta.forced
            && flag(new, "flag_hearing_impaired", false) == meta.sdh,
        "새 자막 트랙의 설정이 일치하지 않습니다."
    );
    cancelled(cancel)?;
    progress(0.95, "내장 자막 내용과 시간 확인 중");
    // The index cannot reveal blocks it omits, so the muxer's own frame count must agree too.
    let complete = match text_property(new, "tag_number_of_frames") {
        Some(count) => count.parse().ok(),
        None => new["properties"]["uid"]
            .as_u64()
            .and_then(|uid| crate::index::frame_count(&result, uid)),
    } == Some(cues.len());
    let verified = complete
        && new["properties"]["number"]
            .as_u64()
            .and_then(|number| crate::index::subtitles(&result, number))
            .is_some_and(|actual| actual == cues);
    if !verified {
        // Extraction scans the whole file but settles anything the index leaves in doubt.
        let actual = extract(
            &result,
            track_id(new)?,
            &folder.path().join("verify.srt"),
            tools,
            cancel,
            |f| progress(0.95 + f * 0.04, "내장 자막 내용과 시간 확인 중"),
        )?;
        ensure!(
            actual == cues,
            "내장한 자막의 내용이나 표시 시간이 달라졌습니다."
        );
    }
    cancelled(cancel)?;
    publish(result, &output)?;
    progress(1.0, "합치기 완료");
    Ok(())
}

fn publish(result: tempfile::TempPath, output: &Path) -> Result<()> {
    match result.persist_noclobber(output) {
        Ok(()) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            bail!("결과 파일이 이미 있습니다: {}", output.display())
        }
        Err(error) => Err(error)
            .with_context(|| format!("결과 파일을 저장하지 못했습니다: {}", output.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn cancelling_a_tool_closes_stdout_inherited_by_its_descendants() -> Result<()> {
        use std::time::Instant;

        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        let result = run_output(
            Command::new("/bin/sh").args(["-c", "sleep 5 & printf ready; exit 0"]),
            "tool failed",
            &cancel,
            |mut stdout| {
                let mut ready = [0; 5];
                stdout.read_exact(&mut ready)?;
                assert_eq!(&ready, b"ready");
                cancel.store(true, Ordering::Relaxed);
                assert_eq!(stdout.read(&mut [0])?, 0);
                Ok(())
            },
        );
        assert!(result.unwrap_err().to_string().contains("취소"));
        assert!(start.elapsed() < Duration::from_secs(4));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn subtitle_writer_does_not_follow_existing_symlinks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source.srt");
        let link = dir.path().join("corrected.srt");
        fs::write(&source, b"original")?;
        std::os::unix::fs::symlink(&source, &link)?;
        let result = write_srt(
            &link,
            &[Cue {
                start: 100,
                end: 200,
                text: "replacement".into(),
            }],
        );
        assert!(result.is_err());
        assert_eq!(fs::read(source)?, b"original");
        Ok(())
    }

    #[test]
    #[ignore = "requires ffmpeg and MKVToolNix"]
    fn mux_round_trip_with_custom_metadata() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let video = dir.path().join("테스트 영상.mkv");
        let output = dir.path().join("결과.mkv");
        let tools = Tools::default();
        let cancel = AtomicBool::new(false);
        run(
            Command::new(&tools.ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=s=128x96:d=3",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=d=3",
                    "-c:v",
                    "ffv1",
                    "-c:a",
                    "flac",
                ])
                .arg(&video),
            "테스트 영상 생성 실패",
            &cancel,
        )?;
        let media = inspect(&video, &tools, &cancel)?;
        let cue = |start, end, text: &str| Cue {
            start,
            end,
            text: text.into(),
        };
        let cues = vec![
            cue(250, 1250, "<i>보정한 자막</i>\n두 번째 줄"),
            cue(250, 1900, "같은 시작"),
            cue(2001, 2999, "끝"),
        ];
        let meta = Metadata {
            language: "kor".into(),
            name: "한국어 · 전체".into(),
            default: true,
            forced: true,
            sdh: true,
        };
        let save = |output: &Path, tools: &Tools| {
            merge(
                &video,
                output,
                &media,
                &cues,
                &meta,
                tools,
                Task {
                    progress: &|_, _| {},
                    cancel: &cancel,
                },
            )
        };
        // The index alone must be enough to verify an ordinary result.
        let index_only = Tools {
            mkvextract: dir
                .path()
                .join("no-mkvextract")
                .to_string_lossy()
                .into_owned(),
            ..Tools::default()
        };
        save(&output, &index_only)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let muxer = |name: &str, script: &str| -> Result<String> {
                let path = dir.path().join(name);
                fs::write(
                    &path,
                    format!(
                        "#!/bin/sh\nif [ \"$1\" != -J ]; then\n{script}\nfi\nexec mkvmerge \"$@\"\n"
                    ),
                )?;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
                Ok(path.to_string_lossy().into_owned())
            };
            let unindexed = muxer("unindexed", "set -- \"$@\" --no-cues")?;
            let fallback = dir.path().join("색인 없음.mkv");
            assert!(
                save(
                    &fallback,
                    &Tools {
                        mkvmerge: unindexed.clone(),
                        ..index_only.clone()
                    }
                )
                .is_err()
            );
            assert!(!fallback.exists());
            save(
                &fallback,
                &Tools {
                    mkvmerge: unindexed,
                    ..Tools::default()
                },
            )?;

            for (name, edit) in [
                ("text", "s/끝/끗/"),
                ("start", "s/00:00:02,001/00:00:02,002/"),
                ("end", "s/00:00:01,900/00:00:01,901/"),
            ] {
                let script = format!("for srt; do :; done\nsed -i '{edit}' \"$srt\"");
                let output = dir.path().join(format!("{name}.mkv"));
                let error = save(
                    &output,
                    &Tools {
                        mkvmerge: muxer(name, &script)?,
                        ..Tools::default()
                    },
                )
                .unwrap_err();
                assert!(error.to_string().contains("달라졌습니다"), "{error:#}");
                assert!(!output.exists());
            }
        }
        let result = inspect(&output, &tools, &cancel)?;
        assert_eq!(result.tracks.len(), 3);
        assert_eq!(result.tracks[2]["properties"]["track_name"], meta.name);
        let uid = result.tracks[2]["properties"]["uid"].as_u64().unwrap();
        assert_eq!(crate::index::frame_count(&output, uid), Some(cues.len()));
        assert_eq!(crate::index::frame_count(&output, 0), None);
        assert_eq!(
            extract(
                &output,
                2,
                &dir.path().join("check.srt"),
                &tools,
                &cancel,
                |_| {}
            )?,
            cues
        );
        Ok(())
    }

    #[test]
    fn padded_bom_and_crlf_cues_round_trip_without_losing_text() {
        let folder = tempfile::tempdir().unwrap();
        let input = folder.path().join("input.srt");
        let output = folder.path().join("output.srt");
        fs::write(&input, "\u{feff}\r\n90\r\n00:00:00,010 --> 00:00:02,543 X1:100 X2:200\r\n<b>안녕</b>\r\n두 번째 줄\r\n\r\n104:00:00.001 --> 104:00:00.002\r\n끝").unwrap();
        let cues = read_srt(&input).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(
            (cues[0].start, cues[0].end, cues[0].text.as_str()),
            (10, 2543, "<b>안녕</b>\n두 번째 줄")
        );
        assert_eq!((cues[1].start, cues[1].end), (374_400_001, 374_400_002));
        write_srt(&output, &cues).unwrap();
        let reparsed = read_srt(&output).unwrap();
        assert_eq!(reparsed[0].text, cues[0].text);
        assert_eq!(
            (
                reparsed[1].start,
                reparsed[1].end,
                reparsed[1].text.as_str()
            ),
            (374_400_001, 374_400_002, "끝")
        );
    }

    #[test]
    fn reads_cp949_and_utf16_without_replacement_characters() {
        let input = "1\n00:00:00,000 --> 00:00:01,000\n안녕하세요\n";
        let (cp949, _, _) = EUC_KR.encode(input);
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend(input.encode_utf16().flat_map(u16::to_le_bytes));
        for bytes in [cp949.as_ref(), &utf16] {
            assert_eq!(
                parse_srt(&decode_srt(bytes).unwrap()).unwrap()[0].text,
                "안녕하세요"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_regular_subtitle_inputs() {
        assert!(
            read_srt(Path::new("/dev/null"))
                .unwrap_err()
                .to_string()
                .contains("일반 자막 파일")
        );
    }

    #[test]
    fn rejects_invalid_ranges_and_missing_dialogue() {
        assert!(parse_srt("1\n00:00:10,000 --> 00:00:01,000\n안녕\n").is_err());
        assert!(parse_srt("1\n00:75:00,000 --> 01:30:01,000\n안녕\n").is_err());
        assert!(parse_srt("1\n00:00:00,000 --> 00:00:01,000\n\n").is_err());
        assert!(parse_srt("1\n00:00:00,000 --> 00:00:01,000\nHi\0there\n").is_err());
    }

    #[test]
    #[ignore = "requires MKVToolNix"]
    fn unreadable_videos_are_explained_without_tool_output() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let video = dir.path().join("bad.mkv");
        for (bytes, expected) in [
            (&b""[..], "인식할 수 없습니다"),
            (b"not a video", "인식할 수 없습니다"),
            // An EBML header cut off after its size.
            (b"\x1a\x45\xdf\xa3\xa3", "읽을 수 없습니다"),
        ] {
            fs::write(&video, bytes)?;
            let error = inspect(&video, &Tools::default(), &AtomicBool::new(false))
                .expect_err("a damaged video must be rejected");
            let text = format!("{error:#}");
            assert!(text.contains(expected), "{text}");
            assert!(!text.contains(['{', '`', '\n']), "{text}");
        }
        Ok(())
    }

    #[test]
    fn picks_dialogue_for_the_selected_audio_not_korean_or_forced_tracks() {
        let mut tracks = vec![
            json!({"id": 8, "type": "video"}),
            json!({"id": 9, "type": "audio", "properties": {"language": "jpn"}}),
            json!({"id": 13, "type": "audio", "properties": {"language": "eng", "language_ietf": "en-US"}}),
        ];
        let subtitle = |id, language, language_ietf, forced, sdh| {
            json!({"id": id, "type": "subtitles",
            "properties": {"codec_id": "S_TEXT/UTF8", "language": language, "language_ietf": language_ietf,
                "forced_track": forced, "flag_hearing_impaired": sdh}})
        };
        tracks.extend([
            subtitle(16, "kor", "ko", false, false),
            subtitle(19, "eng", "en-US", true, false),
            subtitle(20, "eng", "en-US", false, true),
            subtitle(21, "eng", "en-GB", false, false),
            subtitle(22, "eng", "en-US", false, false),
            subtitle(23, "jpn", "ja", false, false),
        ]);
        let audio = |index, language: &str| Audio {
            name: String::new(),
            language: language.to_owned(),
            default: true,
            index,
        };
        let (ordinal, selected) = reference_track(&tracks, &audio(1, "eng")).unwrap();
        assert_eq!((ordinal, track_id(selected).unwrap()), (4, 22));
        let (ordinal, selected) = reference_track(&tracks, &audio(0, "jpn")).unwrap();
        assert_eq!((ordinal, track_id(selected).unwrap()), (5, 23));
        tracks[1]["properties"]["language"] = json!("kor");
        assert!(reference_track(&tracks, &audio(0, "kor")).is_none());
    }

    #[test]
    fn publishing_never_replaces_a_result_created_during_muxing() {
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("output.mkv");
        check_output(&output).unwrap();
        let mut verified = tempfile::NamedTempFile::new_in(folder.path()).unwrap();
        verified.write_all(b"verified").unwrap();
        fs::write(&output, b"existing").unwrap();
        assert!(publish(verified.into_temp_path(), &output).is_err());
        assert_eq!(fs::read(output).unwrap(), b"existing");
    }

    #[test]
    fn track_verification_preserves_existing_default_and_accessibility_flags() {
        let input = json!({"type": "subtitles", "properties": {"codec_id": "S_TEXT/UTF8", "language": "eng",
            "default_track": false, "flag_hearing_impaired": true}});
        let mut output = input.clone();
        output["properties"]["language_ietf"] = json!("en");
        assert!(same_track(&input, &output));
        output["properties"]["default_track"] = json!(true);
        assert!(!same_track(&input, &output));
        output["properties"]["default_track"] = json!(false);
        output["properties"]["flag_hearing_impaired"] = json!(false);
        assert!(!same_track(&input, &output));
    }
}
