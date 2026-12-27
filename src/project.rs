use crate::model::*;
use anyhow::{Context, Result, bail};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Files {
    pub video: Option<PathBuf>,
    pub subtitle: Option<PathBuf>,
}

fn is(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
}

fn sibling(path: &Path, ext: &str) -> Option<PathBuf> {
    let exact = path.with_extension(ext);
    if exact.is_file() {
        return Some(exact);
    }
    let mut matches = fs::read_dir(path.parent()?)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_stem() == path.file_stem() && is(p, ext) && p.is_file());
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

impl Files {
    pub fn complete(&self) -> bool {
        self.video.is_some() && self.subtitle.is_some()
    }

    pub fn batch(paths: &[PathBuf]) -> (Vec<Self>, Vec<String>) {
        use std::collections::{HashMap, HashSet};
        let mut groups = Vec::<Self>::new();
        let mut slots = HashMap::new();
        let mut errors = Vec::new();
        let mut seen = HashSet::new();
        for p in paths {
            if !seen.insert(p) {
                continue;
            }
            if !p.is_file() || !(is(p, "mkv") || is(p, "srt")) {
                errors.push(p.display().to_string());
                continue;
            }
            let key = p.with_extension("");
            let idx = *slots.entry(key).or_insert_with(|| {
                groups.push(Self::default());
                groups.len() - 1
            });
            let slot = if is(p, "mkv") {
                &mut groups[idx].video
            } else {
                &mut groups[idx].subtitle
            };
            if slot.is_none() {
                *slot = Some(p.clone());
            } else {
                errors.push(p.display().to_string());
            }
        }
        // Prefer an explicit pair. If two different stems both have siblings,
        // they are independent movies, even when a video and an SRT were dropped.
        for group in &mut groups {
            match (&group.video, &group.subtitle) {
                (Some(v), None) => group.subtitle = sibling(v, "srt"),
                (None, Some(s)) => group.video = sibling(s, "mkv"),
                _ => (),
            }
        }
        if groups.len() == 2
            && groups.iter().all(|f| !f.complete())
            && groups[0].video.is_some() != groups[1].video.is_some()
        {
            let other = groups.pop().unwrap();
            let first = &mut groups[0];
            first.video = first.video.take().or(other.video);
            first.subtitle = first.subtitle.take().or(other.subtitle);
        }
        (groups, errors)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum AudioMode {
    #[default]
    Default,
    First,
    Language,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub tools: Tools,
    pub meta: Metadata,
    pub mode: AudioMode,
    pub language: String,
    pub use_reference: bool,
    pub auto_analyze: bool,
    pub auto_save: bool,
    pub parallel_limit: usize,
    pub motion: bool,
    pub notifications: bool,
    pub suffix: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            tools: Tools::default(),
            meta: Metadata::default(),
            mode: AudioMode::Default,
            language: "eng".into(),
            use_reference: true,
            auto_analyze: true,
            auto_save: false,
            parallel_limit: 0,
            motion: true,
            notifications: true,
            suffix: ".ko".into(),
        }
    }
}
impl Settings {
    pub fn choose(&self, audio: &[Audio]) -> usize {
        let default = audio.iter().position(|a| a.default).unwrap_or(0);
        match self.mode {
            AudioMode::Default => default,
            AudioMode::First => 0,
            AudioMode::Language => audio
                .iter()
                .position(|a| a.language.eq_ignore_ascii_case(&self.language))
                .unwrap_or(default),
        }
    }
    fn path() -> Result<PathBuf> {
        Ok(ProjectDirs::from("com", "bhyoo", "subsync-studio")
            .context("설정 폴더를 찾을 수 없습니다.")?
            .config_dir()
            .join("settings.json"))
    }
    pub fn load() -> Result<Self> {
        Self::read(&Self::path()?)
    }
    fn read(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result
                .with_context(|| format!("설정 파일을 읽을 수 없습니다: {}", path.display()))?,
        };
        serde_json::from_slice(&bytes)
            .with_context(|| format!("설정 파일이 손상되었습니다: {}", path.display()))
    }
    pub fn save(&self) -> Result<()> {
        if self.meta.language.is_empty()
            || self.suffix.is_empty()
            || self.suffix.contains(['/', '\\', ':'])
            || (self.mode == AudioMode::Language && self.language.is_empty())
        {
            bail!("언어 코드와 파일명 접미사를 확인하세요.")
        }
        let path = Self::path()?;
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let workspace = crate::scratch::Workspace::new(dir)?;
        let tmp = tempfile::NamedTempFile::new_in(workspace.path())?;
        serde_json::to_writer_pretty(tmp.as_file(), self)?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn output(&self, video: &Path) -> PathBuf {
        let mut stem = video.file_stem().unwrap().to_owned();
        stem.push(&self.suffix);
        stem.push(".mkv");
        video.with_file_name(stem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_batch_resolves_both_directions_without_duplicates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let [v, s, v2, s2, orphan, other] = [
            "영화.1.MKV",
            "영화.1.sRt",
            "2.mkv",
            "2.srt",
            "missing.srt",
            "custom.mkv",
        ]
        .map(|n| dir.path().join(n));
        for p in [&v, &s, &v2, &s2, &orphan, &other] {
            fs::write(p, [])?;
        }
        let (files, err) = Files::batch(&[s.clone(), v2.clone(), s.clone(), orphan.clone()]);
        assert!(err.is_empty());
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].video.as_ref(), Some(&v));
        assert_eq!(files[1].subtitle.as_ref(), Some(&s2));
        assert!(files[2].video.is_none());
        assert_eq!(Files::batch(&[v, s, v2, s2]).0, files[..2]);
        assert!(Files::batch(&[orphan, other]).0[0].complete());
        Ok(())
    }
    #[test]
    fn broken_settings_name_the_file_without_parser_output() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::read(&path)?.suffix, ".ko");
        for text in ["", "{\"suffix\": ", "{\"parallel_limit\": \"many\"}"] {
            fs::write(&path, text)?;
            let error = Settings::read(&path).expect_err("broken settings must be reported");
            assert_eq!(
                error.to_string(),
                format!("설정 파일이 손상되었습니다: {}", path.display())
            );
        }
        // A folder cannot be read as a file, even by root.
        let error = Settings::read(dir.path()).expect_err("a folder is not a settings file");
        assert_eq!(
            error.to_string(),
            format!("설정 파일을 읽을 수 없습니다: {}", dir.path().display())
        );
        Ok(())
    }
    #[test]
    fn default_and_preferred_audio() {
        let mut prefs = Settings::default();
        let mut a = ["jpn", "eng", "kor"].map(|l| Audio {
            name: l.into(),
            language: l.into(),
            default: false,
            index: 0,
        });
        assert_eq!(prefs.choose(&a), 0);
        a[1].default = true;
        a[2].default = true;
        assert_eq!(prefs.choose(&a), 1);
        prefs.mode = AudioMode::Language;
        prefs.language = "kor".into();
        assert_eq!(prefs.choose(&a), 2);
        prefs.language = "spa".into();
        assert_eq!(prefs.choose(&a), 1);
    }
}
