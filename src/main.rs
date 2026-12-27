#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod desktop;
mod fit;
mod index;
mod load;
mod media;
mod model;
mod player;
mod project;
mod queue;
mod scratch;
mod settings;
mod sync;
mod view;
mod work;

use gpui::{prelude::*, *};
use gpui_component::{Root, Theme, ThemeMode};
use player::Player;
use project::{Files, Settings};
use queue::{Entry, Stage};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

struct Studio {
    prefs: Settings,
    editor: Option<settings::Editor>,
    last_dir: Option<PathBuf>,
    dialog_focus: FocusHandle,
    workspace_focus: FocusHandle,
    confirm_close: bool,
    #[cfg(target_os = "linux")]
    session: Option<desktop::Session>,
    entries: Vec<Entry>,
    selected: usize,
    next_id: usize,
    load: load::Load,
    paused: bool,
    closing: bool,
    notice: Option<String>,
    player: Option<Player>,
    player_id: Option<usize>,
    details: bool,
    player_error: Option<String>,
    frame: Option<Arc<RenderImage>>,
    volume: i32,
    playing: bool,
    timeline: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    refreshed: Instant,
    motion_start: Instant,
    sidebar: bool,
    controls_seen: Instant,
    last_pointer: Point<Pixels>,
    controls_hover: bool,
    seeking: bool,
    volume_drag: bool,
    volume_track: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    last_volume: i32,
}

impl Studio {
    fn new(
        launch: desktop::Launch,
        #[cfg(target_os = "linux")] session: Option<desktop::Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Settings::load();
        let error = settings
            .as_ref()
            .err()
            .map(|e| format!("기본 설정을 사용합니다. {e}"));
        let mut app = Self {
            prefs: settings.unwrap_or_default(),
            editor: None,
            last_dir: None,
            dialog_focus: cx.focus_handle(),
            workspace_focus: cx.focus_handle(),
            confirm_close: false,
            #[cfg(target_os = "linux")]
            session,
            entries: Vec::new(),
            selected: 0,
            next_id: 1,
            load: Default::default(),
            paused: false,
            closing: false,
            notice: error,
            player: None,
            player_id: None,
            player_error: None,
            frame: None,
            volume: 70,
            playing: false,
            timeline: Default::default(),
            scroll: ScrollHandle::new(),
            refreshed: Instant::now(),
            motion_start: Instant::now(),
            sidebar: true,
            controls_seen: Instant::now(),
            last_pointer: window.mouse_position(),
            controls_hover: false,
            seeking: false,
            volume_drag: false,
            volume_track: Default::default(),
            last_volume: 70,
            details: false,
        };
        // Wayland does not propagate the initial titlebar option to the compositor.
        window.set_window_title(desktop::NAME);
        cx.observe_window_activation(window, |_, _, cx| cx.notify())
            .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            view.update(cx, |app, cx| app.request_close(w, cx))
                .unwrap_or(true)
        });
        app.workspace_focus.focus(window, cx);
        app.launch(launch, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut interval = 20;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(interval))
                    .await;
                let Ok(ms) = this.update_in(cx, |app, w, cx| app.tick(w, cx)) else {
                    break;
                };
                interval = ms;
            }
        })
        .detach();
        app
    }
    fn launch(&mut self, launch: desktop::Launch, w: &mut Window, cx: &mut Context<Self>) {
        if !launch.paths.is_empty() {
            self.add(&launch.paths, w);
        }
        if launch.settings {
            self.open_settings(w, cx);
        } else if launch.picker && self.editor.is_none() {
            self.pick("", w, cx);
        }
    }
    fn open_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.play(false);
        self.dialog_focus.focus(w, cx);
        if self.editor.is_none() {
            self.editor = Some(settings::Editor::new(&self.prefs, w, cx));
        }
        cx.notify();
    }
    fn request_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.entries.iter().any(|e| {
            e.stage.running()
                || e.stage.pending()
                || (e.preview.is_some() && e.stage != Stage::Saved)
        }) {
            self.play(false);
            self.confirm_close = true;
            self.dialog_focus.focus(w, cx);
            cx.notify();
            false
        } else {
            desktop::remember(w);
            true
        }
    }
    fn quit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        desktop::remember(w);
        self.closing = true;
        self.confirm_close = false;
        for e in &mut self.entries {
            e.cancel();
        }
        if self.active() == 0 {
            w.remove_window();
        } else {
            cx.notify();
        }
    }
    fn keys(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let ctrl = key.modifiers.control || (cfg!(target_os = "macos") && key.modifiers.platform);
        if self.confirm_close || self.editor.is_some() || self.closing || key.modifiers.alt {
            return;
        }
        if event.is_held && !matches!(key.key.as_str(), "left" | "right" | "up" | "down") {
            return;
        }
        match (ctrl, key.key.as_str()) {
            (true, "b") => self.sidebar = !self.sidebar,
            (true, "o") => self.pick("", w, cx),
            (true, ",") => self.open_settings(w, cx),
            (true, "s") if self.current().is_some_and(Entry::can_save) => {
                self.save(key.modifiers.shift, w, cx)
            }
            (true, "q") => {
                if self.request_close(w, cx) {
                    w.remove_window();
                }
            }
            (false, "space") if !self.details => self.play(!self.playing),
            (false, "left" | "right") if !self.details => {
                if let Some(e) = self.current() {
                    self.seek(e.position + if key.key == "left" { -5. } else { 5. });
                }
            }
            (false, "down") => self.focus_entry(self.selected + 1, w),
            (false, "up") => self.focus_entry(self.selected.saturating_sub(1), w),
            (false, "delete") => self.remove(w),
            (false, "escape") => {
                self.details = false;
                self.notice = None;
            }
            (false, "f1" | "F1") => {
                self.open_settings(w, cx);
                if let Some(editor) = &mut self.editor {
                    editor.about();
                }
            }
            _ => return,
        }
        cx.notify();
        cx.stop_propagation();
    }
    fn current(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }
    fn active(&self) -> usize {
        self.entries.iter().filter(|e| e.stage.running()).count()
    }
    fn capacity(&self) -> usize {
        let n = self.load.capacity();
        if self.prefs.parallel_limit == 0 {
            n
        } else {
            n.min(self.prefs.parallel_limit)
        }
    }
    fn clear_player(&mut self, w: &mut Window) {
        self.player = None;
        self.player_id = None;
        self.player_error = None;
        self.playing = false;
        self.details = false;
        self.controls_hover = false;
        self.seeking = false;
        self.volume_drag = false;
        self.controls_seen = Instant::now();
        if let Some(f) = self.frame.take() {
            let _ = w.drop_image(f);
        }
    }
    fn focus_entry(&mut self, i: usize, w: &mut Window) {
        if i >= self.entries.len() {
            return;
        }
        if i != self.selected {
            self.clear_player(w);
            self.selected = i;
        }
        self.scroll.scroll_to_item(i);
    }
    fn add(&mut self, paths: &[PathBuf], w: &mut Window) {
        if self.closing || paths.is_empty() {
            return;
        }
        let (files, errors) = Files::batch(paths);
        self.sidebar = true;
        let mut duplicates = 0;
        let mut focus = None;
        for f in files {
            let found = self.entries.iter().position(|e| {
                e.files == f
                    || ((!e.files.complete() || !f.complete())
                        && ((f.video.is_some() && f.video == e.files.video)
                            || (f.subtitle.is_some() && f.subtitle == e.files.subtitle)))
            });
            if let Some(i) = found {
                if !self.entries[i].files.complete() && f.complete() && !self.entries[i].locked() {
                    self.replace(i, f, w);
                } else {
                    duplicates += 1;
                }
                focus.get_or_insert(i);
                continue;
            }
            focus.get_or_insert(self.entries.len());
            self.entries.push(Entry::new(self.next_id, f, &self.prefs));
            self.next_id += 1;
        }
        if let Some(i) = focus
            && !self.playing
            && self
                .current()
                .is_none_or(|e| e.preview.is_none() && !e.locked())
        {
            self.focus_entry(i, w);
        }
        self.notice = if !errors.is_empty() {
            Some(format!(
                "{}개 파일을 추가할 수 없습니다. MKV와 SRT를 선택하세요.  {}",
                errors.len(),
                errors[0]
            ))
        } else if duplicates > 0 {
            Some(format!(
                "이미 목록에 있는 {}개 작업은 그대로 두었습니다.",
                duplicates
            ))
        } else {
            None
        };
    }
    fn replace(&mut self, i: usize, f: Files, w: &mut Window) {
        if self.entries[i].locked() {
            self.notice = Some("작업을 취소한 뒤 파일을 변경하세요.".into());
            return;
        }
        if self
            .entries
            .iter()
            .enumerate()
            .any(|(j, e)| j != i && e.files == f)
        {
            self.notice = Some("이미 목록에 있는 조합입니다.".into());
            return;
        }
        if i == self.selected {
            self.clear_player(w);
        }
        self.entries[i] = Entry::new(self.next_id, f, &self.prefs);
        self.next_id += 1;
    }
    fn remove(&mut self, w: &mut Window) {
        if self.current().is_none_or(|e| e.locked()) {
            return;
        }
        self.clear_player(w);
        self.entries.remove(self.selected);
        self.selected = self.selected.min(self.entries.len().saturating_sub(1));
        self.notice = None;
    }
    fn retry(&mut self, track: Option<usize>, w: &mut Window) {
        if let Some(entry) = self.entries.get_mut(self.selected)
            && entry.reanalyze(&self.prefs, track)
        {
            self.clear_player(w);
        }
    }
    fn apply(&mut self, prefs: Settings, w: &mut Window) {
        if prefs.tools.mpv != self.prefs.tools.mpv {
            self.clear_player(w);
        }
        for e in &mut self.entries {
            if matches!(e.stage, Stage::Waiting | Stage::Idle | Stage::Missing) {
                if !e.manual_track
                    && let Some(m) = &e.media
                {
                    e.audio = prefs.choose(&m.audio);
                }
                if e.stage == Stage::Idle && prefs.auto_analyze {
                    e.stage = Stage::Waiting;
                }
                if e.stage == Stage::Waiting && e.media.is_some() && !prefs.auto_analyze {
                    e.stage = Stage::Idle;
                }
                e.prefs = prefs.clone();
            }
        }
        self.prefs = prefs;
        self.editor = None;
    }
    fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) -> u64 {
        #[cfg(target_os = "linux")]
        if !self.closing
            && !self.confirm_close
            && self.editor.is_none()
            && let Some(request) = self.session.as_ref().and_then(desktop::Session::next)
        {
            w.activate_window();
            self.launch(request, w, cx);
            cx.notify();
        }
        let mut changed = false;
        let mut notice = None;
        for entry in &mut self.entries {
            let prior = entry.stage;
            changed |= entry.poll(self.prefs.motion);
            if prior != entry.stage {
                notice = match entry.stage {
                    Stage::Failed => Some("처리하지 못한 작업이 있습니다."),
                    Stage::Ready if entry.missing_subtitles() => {
                        Some("영상에 자막이 없는 구간이 있을 수 있습니다.")
                    }
                    Stage::Saved if notice.is_none() => Some("새 MKV를 저장했습니다."),
                    Stage::Ready if notice.is_none() => Some("자막 싱크를 확인할 수 있습니다."),
                    _ => notice,
                };
            }
        }
        let active = self.active();
        if self.closing {
            if active == 0 {
                w.remove_window();
            }
            return 50;
        }
        let busy = active > 0 || self.entries.iter().any(|e| e.stage.pending());
        if busy || self.editor.is_some() {
            self.load.refresh(
                self.entries
                    .iter()
                    .filter(|e| matches!(e.stage, Stage::Analyzing | Stage::Saving))
                    .count(),
                self.playing,
            );
        }
        let capacity = if self.paused || self.confirm_close {
            0
        } else {
            self.capacity()
        };
        if busy && !self.confirm_close {
            changed |= queue::schedule(&mut self.entries, capacity);
        }
        #[cfg(target_os = "linux")]
        if let Some(session) = &mut self.session {
            let mut n = 0;
            let mut sum = 0.;
            for e in &self.entries {
                if e.stage.running() {
                    n += 1;
                    sum += e.fraction;
                }
            }
            session.update(
                n,
                (sum * 100. / n.max(1) as f32) as usize,
                notice.filter(|_| self.prefs.notifications && !w.is_window_active()),
            );
        }
        if (busy || self.editor.is_some()) && self.refreshed.elapsed() >= Duration::from_secs(1) {
            self.refreshed = Instant::now();
            changed = true;
        }
        if changed {
            cx.notify();
        }
        if self.editor.is_some() || self.confirm_close {
            return 100;
        }
        let Some(entry) = self.entries.get_mut(self.selected) else {
            return 180;
        };
        if self.player_id != Some(entry.id)
            && let Some(p) = &entry.preview
        {
            self.player_id = Some(entry.id);
            match Player::new(
                entry.files.video.as_ref().unwrap(),
                &p.analysis.cues,
                entry.audio,
                &self.prefs.tools,
            ) {
                Ok(mut player) => {
                    player.volume(self.volume as f64);
                    player.delay(entry.delay as f64 / 1000.);
                    player.seek(entry.position);
                    self.player = Some(player);
                }
                Err(e) => self.player_error = Some(format!("미리보기 오류 · {e:#}")),
            }
            cx.notify();
        }
        if let Some(p) = &mut self.player {
            let checking = p.decoder() == "확인 중";
            match p.tick() {
                Ok(next) => {
                    if let Some((bytes, width, height)) = next
                        && let Some(buffer) = image::RgbaImage::from_raw(width, height, bytes)
                    {
                        let frame = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                        if let Some(old) = self.frame.replace(frame) {
                            let _ = w.drop_image(old);
                        }
                        cx.notify();
                    }
                    if checking != (p.decoder() == "확인 중")
                        || (p.position() - entry.position).abs() > 0.05
                        || self.playing != p.playing()
                    {
                        entry.position = p.position();
                        self.playing = p.playing();
                        cx.notify();
                    }
                }
                Err(e) => {
                    self.player_error = Some(format!("미리보기 오류 · {e:#}"));
                    self.player = None;
                    self.playing = false;
                    cx.notify();
                }
            }
        }
        if self.playing {
            16
        } else if active > 0 {
            60
        } else {
            140
        }
    }
    fn seek(&mut self, seconds: f64) {
        if let (Some(p), Some(e)) = (&mut self.player, self.entries.get_mut(self.selected))
            && let Some(m) = &e.media
        {
            e.position = seconds.clamp(0., m.duration_ms as f64 / 1000.);
            p.seek(e.position);
        }
    }
    fn play(&mut self, play: bool) {
        self.controls_seen = Instant::now();
        if play && self.player.as_ref().is_some_and(Player::ended) {
            self.seek(0.);
        }
        if let Some(p) = &mut self.player {
            p.play(play);
            self.playing = play;
        }
    }
    fn pick(&mut self, kind: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.play(false);
        let entry = self.current();
        let dir = entry
            .and_then(|e| e.files.video.as_ref().or(e.files.subtitle.as_ref()))
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .or_else(|| self.last_dir.clone());
        let target = entry.map(|e| e.id);
        let dialog = rfd::AsyncFileDialog::new();
        cx.spawn_in(window, async move |this, cx| {
            let mut dialog = dialog.set_title("영상 또는 자막 선택");
            if let Some(dir) = dir {
                dialog = dialog.set_directory(dir);
            }
            let paths: Vec<PathBuf> = if kind.is_empty() {
                dialog
                    .add_filter("MKV · SRT", &["mkv", "srt", "MKV", "SRT"])
                    .pick_files()
                    .await
                    .unwrap_or_default()
            } else {
                dialog
                    .add_filter(kind, &[kind, &kind.to_uppercase()])
                    .pick_file()
                    .await
                    .into_iter()
                    .collect()
            }
            .into_iter()
            .map(|file| file.path().to_owned())
            .collect();
            let Some(first) = paths.first() else { return };
            let _ = this.update_in(cx, |app, w, cx| {
                app.last_dir = first.parent().map(PathBuf::from);
                if kind.is_empty() {
                    app.add(&paths, w);
                } else if let Some(i) = app.entries.iter().position(|e| Some(e.id) == target) {
                    if first
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case(kind))
                    {
                        let mut files = app.entries[i].files.clone();
                        if kind == "mkv" {
                            files.video = Some(first.clone());
                        } else {
                            files.subtitle = Some(first.clone());
                        }
                        app.replace(i, files, w);
                    } else {
                        app.notice = Some(format!("{} 파일을 선택하세요.", kind.to_uppercase()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_all(&mut self) {
        self.play(false);
        for entry in &mut self.entries {
            if entry.batch_ready() {
                entry.save(
                    self.prefs.output(entry.files.video.as_ref().unwrap()),
                    &self.prefs,
                );
            }
        }
    }
    fn save(&mut self, choose: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.play(false);
        let Some(entry) = self.entries.get_mut(self.selected) else {
            return;
        };
        if !entry.can_save() {
            return;
        }
        let output = self.prefs.output(entry.files.video.as_ref().unwrap());
        if !choose && !output.exists() {
            entry.save(output, &self.prefs);
            cx.notify();
            return;
        }
        let id = entry.id;
        let dialog = rfd::AsyncFileDialog::new();
        cx.spawn_in(window, async move |this, cx| {
            let Some(file) = dialog
                .set_title("다른 이름으로 저장")
                .set_directory(output.parent().unwrap())
                .set_file_name(output.file_name().unwrap().to_string_lossy())
                .add_filter("Matroska", &["mkv"])
                .save_file()
                .await
            else {
                return;
            };
            let mut path = file.path().to_owned();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mkv"))
            {
                path.as_mut_os_string().push(".mkv");
            }
            let _ = this.update_in(cx, |app, _, cx| {
                if let Some(entry) = app.entries.iter_mut().find(|e| e.id == id) {
                    entry.save(path, &app.prefs);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
fn main() {
    #[cfg(not(test))]
    if scratch::run_if_requested() {
        return;
    }
    let Some(launch) = desktop::Launch::parse() else {
        return;
    };
    #[cfg(target_os = "linux")]
    let session = match desktop::Session::connect(&launch) {
        Ok(None) => return,
        Ok(s) => s,
        Err(err) => {
            eprintln!("Desktop integration unavailable: {err}");
            None
        }
    };
    scratch::recover();
    gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            view::configure_theme(Theme::global_mut(cx));
            cx.on_window_closed(|cx, _| {
                // X11 holds the event loop borrow until the close callback returns.
                cx.spawn(async |cx| {
                    cx.update(|cx| {
                        if cx.windows().is_empty() {
                            cx.quit();
                        }
                    });
                })
                .detach();
            })
            .detach();
            let bounds = desktop::bounds(cx);
            cx.open_window(
                WindowOptions {
                    app_id: Some(desktop::ID.into()),
                    window_bounds: Some(bounds),
                    window_min_size: Some(size(px(900.), px(620.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(desktop::NAME.into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |w, cx| {
                    let view = cx.new(|cx| {
                        Studio::new(
                            launch,
                            #[cfg(target_os = "linux")]
                            session,
                            w,
                            cx,
                        )
                    });
                    cx.new(|cx| Root::new(view, w, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
