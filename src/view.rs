use crate::{
    Studio,
    model::Analysis,
    queue::{Entry, Stage},
};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use gpui_kit_assets::IconName as Symbol;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

pub(super) const TEXT: u32 = 0xfafafa;
pub(super) const MUTE: u32 = 0xa1a1aa;
pub(super) const ACCENT: u32 = 0xe4e4e7;
pub(super) const SURFACE: u32 = 0x18181b;
pub(super) const MUTED: u32 = 0x27272a;
pub(super) const BORDER: u32 = 0x3f3f46;
pub(super) const WARN: u32 = 0xffba79;
const ERROR: u32 = 0xff6961;
const BASE: u32 = 0x09090b;
const GREEN: u32 = 0x83e5aa;
pub(super) const HAIR: u32 = 0xffffff1a;
const IDLE: Duration = Duration::from_millis(2200);

pub(super) fn configure_theme(theme: &mut gpui_component::Theme) {
    theme.radius = px(6.);
    theme.radius_lg = px(10.);
    theme.colors.background = rgb(BASE).into();
    theme.colors.foreground = rgb(TEXT).into();
    theme.colors.primary = rgb(ACCENT).into();
    theme.colors.primary_foreground = rgb(SURFACE).into();
    theme.colors.input = rgb(BORDER).into();
    theme.colors.ring = rgb(0x71717a).into();
    theme.colors.border = rgb(MUTED).into();
    theme.colors.muted_foreground = rgb(MUTE).into();
    theme.colors.popover = rgb(SURFACE).into();
    theme.colors.popover_foreground = rgb(TEXT).into();
}

fn scene() -> impl IntoElement {
    static IMAGE: std::sync::LazyLock<std::sync::Arc<Image>> = std::sync::LazyLock::new(|| {
        std::sync::Arc::new(Image::from_bytes(
            ImageFormat::Jpeg,
            include_bytes!("lake.jpg").to_vec(),
        ))
    });
    img(IMAGE.clone())
        .absolute()
        .inset_0()
        .size_full()
        .object_fit(ObjectFit::Cover)
}

pub(super) fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub(super) fn col() -> Div {
    div().flex().flex_col()
}
pub(super) fn label(t: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(MUTE))
        .child(t.into())
}
pub(super) fn heading(t: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(t.into())
}
pub(super) fn glyph(icon: Symbol, n: f32) -> impl IntoElement {
    gpui_component::Icon::default()
        .path(icon.path())
        .size(px(n))
        .flex_none()
}
pub(super) fn button(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    primary: bool,
) -> Stateful<Div> {
    row()
        .id(id)
        .flex_none()
        .justify_center()
        .gap_2()
        .h(px(36.))
        .px_4()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(if primary { ACCENT } else { BORDER }))
        .shadow_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.))
        .cursor_pointer()
        .bg(rgb(if primary { ACCENT } else { SURFACE }))
        .text_color(rgb(if primary { SURFACE } else { TEXT }))
        .hover(move |s| s.bg(rgb(if primary { 0xcccccf } else { MUTED })))
        .active(|s| s.opacity(0.82))
        .when_some(Some(text.into()).filter(|s| !s.is_empty()), |d, t| {
            d.child(t)
        })
}
pub(super) fn quiet(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    row()
        .id(id)
        .justify_center()
        .gap_2()
        .h(px(32.))
        .px_3()
        .rounded(px(6.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(MUTED)).text_color(rgb(TEXT)))
        .active(|s| s.bg(rgb(BORDER)))
        .child(text.into())
}
pub(super) fn group() -> Div {
    row().p(px(3.)).rounded(px(8.)).bg(rgb(MUTED))
}
pub(super) fn segment(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    quiet(id, text)
        .h(px(27.))
        .px_2()
        .rounded(px(6.))
        .border_1()
        .border_color(rgba(0))
        .flex_1()
        .text_color(rgb(MUTE))
        .when(selected, |s| {
            s.bg(rgb(BORDER))
                .border_color(rgba(0xffffff19))
                .text_color(rgb(TEXT))
                .shadow_sm()
                .hover(|s| s.bg(rgb(BORDER)))
        })
}
pub(super) fn tool(id: impl Into<ElementId>, icon: Symbol, tip: &'static str) -> Stateful<Div> {
    row()
        .id(id)
        .flex_none()
        .size(px(32.))
        .rounded(px(6.))
        .justify_center()
        .cursor_pointer()
        .hover(|d| d.bg(rgb(MUTED)).text_color(rgb(TEXT)))
        .active(|d| d.bg(rgb(BORDER)))
        .child(glyph(icon, 16.))
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
}
pub(super) fn reveal(d: Div, id: impl Into<ElementId>, motion: bool) -> AnyElement {
    if !motion {
        return d.into_any_element();
    }
    d.relative()
        .with_animation(
            id,
            Animation::new(Duration::from_millis(165)).with_easing(ease_out_quint()),
            |d, t| d.top(px((1. - t) * 5.)).opacity(0.94 + 0.06 * t),
        )
        .into_any_element()
}
fn clock(s: f64) -> String {
    let t = s.max(0.) as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{:02}:{:02}", t / 60, t % 60)
    }
}
fn bar(f: f32) -> Div {
    div()
        .rounded_full()
        .bg(rgba(0xffffff35))
        .h(px(4.))
        .w_full()
        .child(
            div()
                .rounded_full()
                .h_full()
                .w(relative(f.clamp(0., 1.)))
                .bg(rgb(ACCENT)),
        )
}
fn phase(e: &Entry) -> &str {
    if e.stopping() {
        return "취소 중";
    }
    match e.phase.as_str() {
        "음성 확인" => "대사와 자막 비교 중",
        "자막 비교" => "내장 자막과 비교 중",
        "전체 분석" | "음성 구간 분석 중" | "음성 구간과 내장 대사 자막 분석 중" => {
            "음성 분석 중"
        }
        "" => e.stage.label(),
        s => s,
    }
}
fn correction(analysis: &Analysis, delay: i64) -> String {
    let (scale, shift) = (analysis.scale, analysis.shift_ms + delay);
    if !analysis.cuts.is_empty() {
        let shifts = || {
            std::iter::once(analysis.shift_ms)
                .chain(analysis.cuts.iter().map(|cut| cut.shift_ms))
                .map(|shift| (shift + delay) as f64 / 1000.)
        };
        return format!(
            "{}구간으로 나눠 보정 ({:+.2}~{:+.2}초)",
            analysis.cuts.len() + 1,
            shifts().fold(f64::INFINITY, f64::min),
            shifts().fold(f64::NEG_INFINITY, f64::max),
        );
    }
    let mut parts = Vec::new();
    if scale != 1. {
        let rate = format!("{:.5}", (scale - 1.).abs() * 100.);
        parts.push(format!(
            "{}% {}",
            rate.trim_end_matches('0').trim_end_matches('.'),
            if scale > 1. { "늘림" } else { "줄임" }
        ));
    }
    if shift != 0 {
        parts.push(format!(
            "{}ms {}",
            shift.unsigned_abs(),
            if shift < 0 { "앞당김" } else { "늦춤" }
        ));
    }
    if parts.is_empty() {
        "시간 변경 없음".into()
    } else {
        parts.join(" · ")
    }
}
fn level(time: Option<f32>, compact: bool) -> Div {
    let bars = if compact { 17 } else { 29 };
    row()
        .justify_center()
        .gap(px(if compact { 3. } else { 4. }))
        .h(px(if compact { 50. } else { 72. }))
        .children((0..bars).map(|i| {
            let x = i as f32;
            let falloff = (x / (bars - 1) as f32 * std::f32::consts::PI).sin().max(0.);
            let wave = (x * 1.73).sin().abs() * 0.43 + 0.55;
            let pulse = time.map_or(0.78, |t| {
                0.7 + 0.19 * (t * 3.5 - x * 0.9).cos() + 0.11 * (t * 4.3 + x).sin()
            });
            div()
                .rounded_full()
                .w(px(if compact { 3. } else { 4. }))
                .h(px(
                    4. + falloff * wave * pulse * if compact { 42. } else { 68. }
                ))
                .bg(rgba(0xfffffff0))
        }))
}
fn state_color(e: &Entry) -> u32 {
    match e.stage {
        _ if e.missing_subtitles() => ERROR,
        Stage::Failed | Stage::Missing => WARN,
        Stage::Saved => GREEN,
        _ => 0xd4d5da,
    }
}
fn summary(e: &Entry) -> String {
    if e.stopping() {
        return "취소 중".into();
    }
    if e.stage.running() {
        return format!("{}  {:.0}%", e.stage.label(), e.fraction * 100.);
    }
    if e.stage == Stage::Ready
        && let Some(p) = &e.preview
    {
        return correction(&p.analysis, e.delay);
    }
    e.stage.label().into()
}
impl Studio {
    /// Lists where the video and subtitles differ. Clicking an entry seeks to that part.
    fn issues(&self, e: &Entry, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let issues = e.issues();
        (!issues.is_empty()).then(|| {
            col()
                .id("issues")
                .flex_none()
                .max_h(px(140.))
                .overflow_y_scroll()
                .px_3()
                .pb_2()
                .children(issues.into_iter().enumerate().map(|(i, issue)| {
                    let (title, color) = if issue.missing {
                        ("오류", ERROR)
                    } else {
                        ("경고", WARN)
                    };
                    row()
                        .id(("issue", i))
                        .flex_none()
                        .items_start()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff13)))
                        .child(div().flex_none().text_color(rgb(color)).child(title))
                        .child(div().flex_1().min_w_0().child(issue.text))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            a.seek(issue.seconds - 3.);
                            cx.notify();
                        }))
                }))
        })
    }
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.confirm_close {
            self.confirm_close = false;
        } else {
            self.editor = None;
        }
        cx.notify();
    }
    fn welcome(&self, cx: &mut Context<Self>) -> Div {
        col()
            .size_full()
            .relative()
            .child(scene())
            .child(div().absolute().inset_0().bg(rgba(0x09090b44)))
            .child(
                row()
                    .justify_between()
                    .h(px(70.))
                    .px_6()
                    .child(
                        row()
                            .gap_2()
                            .child(glyph(Symbol::AudioLines, 21.))
                            .child(heading(crate::desktop::NAME)),
                    )
                    .child(
                        row()
                            .rounded(px(7.))
                            .bg(rgb(SURFACE))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .child(
                                tool("prefs", Symbol::Settings, "설정")
                                    .on_click(cx.listener(|a, _, w, cx| a.open_settings(w, cx))),
                            ),
                    ),
            )
            .child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .pb(px(114.))
                    .gap_3()
                    .child(level(
                        self.prefs
                            .motion
                            .then(|| self.motion_start.elapsed().as_secs_f32()),
                        false,
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(35.))
                            .child("자막 싱크 맞추기"),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .text_color(rgb(0xf3f4f9))
                            .child("영상이나 자막을 이 창에 끌어다 놓으세요."),
                    )
                    .child(
                        button("choose", "", true)
                            .mt_4()
                            .h(px(40.))
                            .px_4()
                            .child(glyph(Symbol::FolderOpen, 16.))
                            .child("파일 열기")
                            .child(
                                div()
                                    .ml_2()
                                    .text_size(px(12.))
                                    .text_color(rgb(0x52525b))
                                    .px_1()
                                    .rounded(px(4.))
                                    .bg(rgba(0x0000000d))
                                    .child("Ctrl+O"),
                            )
                            .on_click(cx.listener(|a, _, w, cx| a.pick("", w, cx))),
                    ),
            )
            .child(
                row().h(px(54.)).justify_center().child(
                    label(if self.prefs.auto_save {
                        "같은 이름의 MKV와 SRT를 찾아 새 MKV로 자동 저장합니다."
                    } else {
                        "같은 이름의 MKV와 SRT는 하나만 열어도 됩니다."
                    })
                    .text_color(rgb(0xe1e2e8)),
                ),
            )
    }
    fn sidebar_view(&self, cx: &mut Context<Self>) -> Div {
        let list = col()
            .id("queue")
            .min_h_0()
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_2()
            .gap(px(3.))
            .children(self.entries.iter().enumerate().map(|(i, e)| {
                let selected = i == self.selected;
                let name = e.name();
                let full = name.clone();
                let symbol = match e.stage {
                    _ if e.missing_subtitles() => Symbol::CircleAlert,
                    Stage::Failed | Stage::Missing => Symbol::CircleAlert,
                    Stage::Saved => Symbol::CircleCheck,
                    Stage::Ready => Symbol::FilePlay,
                    _ => Symbol::Film,
                };
                row()
                    .id(("entry", e.id))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .flex_none()
                    .min_h(px(56.))
                    .when(selected, |d| {
                        d.bg(rgb(MUTED)).font_weight(FontWeight::MEDIUM)
                    })
                    .when(!selected, |d| d.hover(|r| r.bg(rgba(0xffffff10))))
                    .child(
                        div()
                            .text_color(rgb(state_color(e)))
                            .child(glyph(symbol, 18.)),
                    )
                    .child(
                        col()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(div().truncate().child(name))
                            .child(
                                label(if e.stopping() {
                                    "취소 중"
                                } else if e.missing_subtitles() {
                                    "자막 누락 확인"
                                } else {
                                    e.stage.label()
                                })
                                .text_color(rgb(state_color(e)))
                                .text_size(px(12.)),
                            ),
                    )
                    .when(e.stage.running(), |d| {
                        d.child(label(format!("{:.0}%", 100. * e.fraction)).text_color(rgb(TEXT)))
                    })
                    .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                    .on_click(cx.listener(move |a, _, w, cx| {
                        a.focus_entry(i, w);
                        cx.notify();
                    }))
            }));
        row()
            .flex_none()
            .bg(rgb(SURFACE))
            .border_r_1()
            .border_color(rgba(HAIR))
            .flex_col()
            .items_start()
            .w(px(226.))
            .h_full()
            .child(
                row()
                    .w_full()
                    .px_4()
                    .h(px(62.))
                    .justify_between()
                    .child(heading("작업"))
                    .child(label(self.entries.len().to_string())),
            )
            .child(list)
            .when(
                self.paused
                    || self
                        .entries
                        .iter()
                        .any(|e| e.stage.pending() || e.stage.running()),
                |d| {
                    d.child(
                        row().w_full().px_3().py_2().child(
                            quiet(
                                "pause",
                                if self.paused {
                                    "대기열 계속"
                                } else {
                                    "대기열 일시 정지"
                                },
                            )
                            .w_full()
                            .child(glyph(
                                if self.paused {
                                    Symbol::Play
                                } else {
                                    Symbol::Pause
                                },
                                14.,
                            ))
                            .on_click(cx.listener(|a, _, _, cx| {
                                a.paused = !a.paused;
                                cx.notify();
                            })),
                        ),
                    )
                },
            )
            .child(
                row()
                    .w_full()
                    .border_t_1()
                    .border_color(rgba(HAIR))
                    .p_3()
                    .child(
                        quiet("append", "파일 추가")
                            .child(glyph(Symbol::Plus, 15.))
                            .tooltip(|w, cx| {
                                Tooltip::new("여러 파일을 이 창에 끌어다 놓을 수도 있습니다.")
                                    .build(w, cx)
                            })
                            .on_click(cx.listener(|a, _, w, cx| a.pick("", w, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        tool("remove", Symbol::Trash, "목록에서 제거")
                            .when(self.current().is_some_and(|e| e.locked()), |d| {
                                d.opacity(0.32).cursor_default()
                            })
                            .on_click(cx.listener(|a, _, w, cx| {
                                a.remove(w);
                                cx.notify();
                            })),
                    ),
            )
    }
    fn toolbar(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let ready = self.entries.iter().filter(|e| e.batch_ready()).count();
        let left = row()
            .p(px(2.))
            .child(
                tool(
                    "list",
                    Symbol::PanelLeft,
                    "작업 목록 표시 또는 숨기기  Ctrl+B",
                )
                .on_click(cx.listener(|a, _, _, cx| {
                    a.sidebar = !a.sidebar;
                    cx.notify();
                })),
            )
            .child(
                tool("add", Symbol::Plus, "파일 추가  Ctrl+O")
                    .on_click(cx.listener(|a, _, w, cx| a.pick("", w, cx))),
            );
        let right = row()
            .p(px(2.))
            .when(e.preview.is_some() || e.stage.running(), |d| {
                d.child(
                    tool(
                        "tracks",
                        if self.details {
                            Symbol::PanelRight
                        } else {
                            Symbol::SlidersHorizontal
                        },
                        if self.details {
                            "미리보기"
                        } else {
                            "파일 및 오디오"
                        },
                    )
                    .when(self.details, |d| d.bg(rgb(MUTED)))
                    .on_click(cx.listener(|a, _, _, cx| {
                        a.play(false);
                        a.details = !a.details;
                        cx.notify();
                    })),
                )
            })
            .child(
                tool("prefs", Symbol::Settings, "설정  Ctrl+,")
                    .on_click(cx.listener(|a, _, w, cx| a.open_settings(w, cx))),
            )
            .when(e.can_save(), |r| {
                r.child(
                    tool(
                        "save-as",
                        Symbol::ArrowDownToLine,
                        "다른 이름으로 저장  Ctrl+Shift+S",
                    )
                    .on_click(cx.listener(|a, _, w, cx| a.save(true, w, cx))),
                )
            })
            .when(ready > 1, |r| {
                r.child(
                    quiet("batch", format!("{ready}개 저장")).on_click(cx.listener(
                        |a, _, _, cx| {
                            a.save_all();
                            cx.notify();
                        },
                    )),
                )
            });
        let mut line = row()
            .flex_none()
            .px_4()
            .gap_3()
            .h(px(64.))
            .border_b_1()
            .border_color(rgba(HAIR))
            .child(left)
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .truncate()
                            .child(e.name()),
                    )
                    .when(e.preview.is_some() || !self.sidebar, |d| {
                        d.child(label(summary(e)).text_size(px(12.)).truncate())
                    }),
            )
            .child(right);
        if e.stage.running() || e.stage.pending() {
            if !e.stopping() {
                line = line.child(button("stop", "취소", false).on_click(cx.listener(
                    |a, _, _, cx| {
                        a.entries[a.selected].cancel();
                        cx.notify();
                    },
                )));
            }
        } else if e.stage == Stage::Saved
            && let Some(path) = e.output.clone()
        {
            line = line.child(
                button("reveal", "폴더에서 보기", true)
                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
            );
        } else if e.can_save() {
            line = line.child(
                button("save", "MKV 저장", true)
                    .on_click(cx.listener(|a, _, w, cx| a.save(false, w, cx))),
            );
        } else if e.files.complete() {
            line = line.child(button("analyze", "싱크 분석", true).on_click(cx.listener(
                |a, _, w, cx| {
                    a.retry(None, w);
                    cx.notify();
                },
            )));
        }
        line
    }
    fn info(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let mut files = col()
            .rounded(px(10.))
            .border_1()
            .border_color(rgba(HAIR))
            .overflow_hidden()
            .bg(rgb(SURFACE));
        for (kind, path) in [("mkv", &e.files.video), ("srt", &e.files.subtitle)] {
            let name = path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "파일 선택".into());
            let full = path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            files = files.child(
                row()
                    .h(px(58.))
                    .gap_3()
                    .px_4()
                    .when(kind == "srt", |d| d.border_t_1().border_color(rgba(HAIR)))
                    .child(glyph(
                        if kind == "mkv" {
                            Symbol::Film
                        } else {
                            Symbol::Captions
                        },
                        18.,
                    ))
                    .child(label(kind.to_uppercase()).w(px(38.)))
                    .child(
                        div()
                            .id(("file", usize::from(kind == "srt")))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(name)
                            .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx)),
                    )
                    .when(!e.locked(), |d| {
                        d.child(
                            button(
                                kind,
                                if path.is_some() { "변경" } else { "연결" },
                                path.is_none(),
                            )
                            .h(px(28.))
                            .on_click(cx.listener(move |a, _, w, cx| a.pick(kind, w, cx))),
                        )
                    }),
            );
        }
        let mut info = col()
            .gap_3()
            .w_full()
            .max_w(px(650.))
            .child(heading("파일"))
            .child(files);
        if let Some(m) = &e.media {
            info = info.child(heading("분석 오디오").mt_3()).child(
                col()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgba(HAIR))
                    .rounded(px(10.))
                    .overflow_hidden()
                    .children(m.audio.iter().enumerate().map(|(i, audio)| {
                        let selected = i == e.audio;
                        row()
                            .id(("audio", i))
                            .gap_3()
                            .px_4()
                            .h(px(48.))
                            .when(i > 0, |d| d.border_t_1().border_color(rgba(HAIR)))
                            .child(
                                row()
                                    .size(px(17.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(rgb(MUTE))
                                    .justify_center()
                                    .when(selected, |d| {
                                        d.bg(rgb(ACCENT))
                                            .border_color(rgb(ACCENT))
                                            .child(div().size(px(7.)).rounded_full().bg(rgb(BASE)))
                                    }),
                            )
                            .child(audio.language.to_uppercase())
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(audio.name.clone()),
                            )
                            .when(audio.default, |r| r.child(label("기본")))
                            .when(!selected && (e.locked() || !e.files.complete()), |r| {
                                r.opacity(0.42)
                            })
                            .when(!selected && !e.locked() && e.files.complete(), |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.bg(rgba(0xffffff13)))
                                    .on_click(cx.listener(move |a, _, w, cx| {
                                        a.retry(Some(i), w);
                                        cx.notify();
                                    }))
                            })
                    })),
            );
        }
        if let Some(p) = &e.preview {
            info = info
                .child(
                    row()
                        .mt_3()
                        .justify_between()
                        .child(heading("보정 결과"))
                        .child(
                            quiet("retry", "다시 분석")
                                .when(e.locked(), |d| d.opacity(0.35).cursor_default())
                                .on_click(cx.listener(|a, _, w, cx| {
                                    a.retry(None, w);
                                    cx.notify();
                                })),
                        ),
                )
                .child(label(format!(
                    "자막 {}개  ·  {}  ·  {}구간",
                    p.analysis.cues.len(),
                    if p.used_reference {
                        "음성 및 내장 자막"
                    } else {
                        "음성"
                    },
                    p.analysis.residuals.len()
                )))
                .child(correction(&p.analysis, e.delay))
                .when_some(self.player.as_ref(), |d, p| {
                    d.child(label(format!("영상 디코더  {}", p.decoder())))
                });
        }
        if e.stage == Stage::Saved
            && let Some(path) = &e.output
        {
            info = info.child(label(path.display().to_string()));
        }
        info
    }
    fn set_level(&mut self, value: i32) {
        self.volume = value.clamp(0, 100);
        if self.volume != 0 {
            self.last_volume = self.volume;
        }
        if let Some(p) = &mut self.player {
            p.volume(self.volume as f64);
        }
    }
    fn slide(&mut self, x: Pixels) {
        let track = if self.seeking {
            self.timeline.get()
        } else {
            self.volume_track.get()
        };
        if track.size.width <= px(0.) {
            return;
        }
        let fraction = ((x - track.origin.x) / track.size.width).clamp(0., 1.);
        if self.seeking
            && let Some(m) = self.current().and_then(|e| e.media.as_ref())
        {
            self.seek(fraction as f64 * m.duration_ms as f64 / 1000.);
        } else if self.volume_drag {
            self.set_level((fraction * 100.).round() as i32);
        }
    }
    fn slider(&self, seek: bool, fraction: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let slot: Rc<Cell<_>> = if seek {
            self.timeline.clone()
        } else {
            self.volume_track.clone()
        };
        row()
            .id(if seek { "seek" } else { "volume" })
            .relative()
            .cursor_pointer()
            .h(px(20.))
            .when(seek, |d| d.flex_1())
            .when(!seek, |d| d.w(px(64.)))
            .child(
                canvas(
                    move |b, _, _| slot.set(b),
                    move |b, _, w, _| {
                        let center = b.center().y;
                        let left = b.origin.x;
                        let width = b.size.width;
                        let fill_width = width * fraction.clamp(0., 1.);
                        for (span, color) in
                            [(width, rgba(0xffffff45)), (fill_width, rgb(0xffffff))]
                        {
                            w.paint_quad(
                                fill(
                                    Bounds::new(point(left, center - px(2.)), size(span, px(4.))),
                                    color,
                                )
                                .corner_radii(px(2.)),
                            );
                        }
                        w.paint_quad(
                            fill(
                                Bounds::new(
                                    point(left + fill_width - px(5.), center - px(5.)),
                                    size(px(10.), px(10.)),
                                ),
                                rgb(0xffffff),
                            )
                            .corner_radii(px(5.)),
                        );
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |a, ev: &MouseDownEvent, _, cx| {
                    a.seeking = seek;
                    a.volume_drag = !seek;
                    a.slide(ev.position.x);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
    }
    /// Follows the pointer across the whole window, even over elements that block the mouse.
    fn track_pointer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                let released = view.clone();
                w.on_mouse_event(move |ev: &MouseMoveEvent, phase, w, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    // GPUI ignores the pointer after a key press until the mouse moves, but a file
                    // dragged in from another window does not count as a move.
                    if cx.has_active_drag() && w.last_input_was_keyboard() {
                        let ev = ev.clone();
                        w.defer(cx, move |w, cx| {
                            w.dispatch_event(PlatformInput::MouseMove(ev), cx);
                        });
                    }
                    let _ = view.update(cx, |a, cx| {
                        if a.seeking || a.volume_drag {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                a.slide(ev.position.x);
                            } else {
                                a.seeking = false;
                                a.volume_drag = false;
                            }
                            cx.notify();
                        }
                    });
                });
                w.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        let _ = released.update(cx, |a, cx| {
                            if a.seeking || a.volume_drag {
                                a.seeking = false;
                                a.volume_drag = false;
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
    fn transport(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let seconds = e.media.as_ref().unwrap().duration_ms as f64 / 1000.;
        let mut controls = row()
            .flex_none()
            .rounded(px(10.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .flex_col()
            .items_stretch()
            .w_full()
            .max_w(px(575.))
            .px_5()
            .py_3()
            .gap_1();
        let mut volume = row().gap_1().child(
            tool(
                "mute",
                if self.volume == 0 {
                    Symbol::VolumeX
                } else {
                    Symbol::Volume2
                },
                "음소거",
            )
            .on_click(cx.listener(|a, _, _, cx| {
                a.set_level(if a.volume == 0 { a.last_volume } else { 0 });
                cx.notify();
            })),
        );
        volume = volume.child(self.slider(false, self.volume as f32 / 100., cx));
        let buttons = row()
            .gap_2()
            .child(
                tool("back", Symbol::ChevronsLeft, "5초 뒤로").on_click(cx.listener(
                    |a, _, _, cx| {
                        a.seek(a.entries[a.selected].position - 5.);
                        cx.notify();
                    },
                )),
            )
            .child(
                row()
                    .id("play")
                    .justify_center()
                    .rounded(px(6.))
                    .size(px(36.))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(MUTED)))
                    .active(|d| d.opacity(0.6))
                    .child(glyph(
                        if self.playing {
                            Symbol::Pause
                        } else {
                            Symbol::Play
                        },
                        21.,
                    ))
                    .tooltip(|w, cx| Tooltip::new("재생 또는 일시 정지  Space").build(w, cx))
                    .on_click(cx.listener(|a, _, _, cx| {
                        a.play(!a.playing);
                        cx.notify();
                    })),
            )
            .child(
                tool("ahead", Symbol::ChevronsRight, "5초 앞으로").on_click(cx.listener(
                    |a, _, _, cx| {
                        a.seek(a.entries[a.selected].position + 5.);
                        cx.notify();
                    },
                )),
            );
        let mut jumps = row();
        let cues = &e.preview.as_ref().unwrap().analysis.cues;
        for (i, text) in ["초반", "중반", "후반"].into_iter().enumerate() {
            let at = cues[(cues.len() - 1) * [1, 50, 97][i] / 100].start + e.delay;
            jumps = jumps.child(quiet(("jump", i), text).px_2().on_click(cx.listener(
                move |a, _, _, cx| {
                    a.seek(at as f64 / 1000. - 1.);
                    a.play(true);
                    cx.notify();
                },
            )));
        }
        controls = controls
            .child(
                row()
                    .justify_between()
                    .child(volume.w(px(130.)))
                    .child(buttons)
                    .child(jumps),
            )
            .child(
                row()
                    .gap_4()
                    .child(label(clock(e.position)).text_color(rgb(TEXT)))
                    .child(self.slider(true, (e.position / seconds) as f32, cx))
                    .child(label(clock(seconds)).text_color(rgb(TEXT))),
            );
        controls
    }
    fn monitor(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        // Keep the picture stationary when the transport fades. A top overlay
        // leaves the lower subtitle-safe area and the scrub target unobstructed.
        let visible = !self.playing
            || self.controls_hover
            || self.seeking
            || self.volume_drag
            || self.controls_seen.elapsed() < IDLE;
        let mut area = col().relative().flex_1().min_h_0().bg(rgb(0x070708)).child(
            row()
                .id("screen")
                .relative()
                .w_full()
                .min_h_0()
                .flex_1()
                .justify_center()
                .overflow_hidden()
                .when_some(self.frame.clone(), |d, f| {
                    d.child(img(f).size_full().object_fit(ObjectFit::Contain))
                })
                .when(self.frame.is_none(), |d| {
                    d.child(label(if self.player_error.is_some() {
                        "미리보기 불가"
                    } else {
                        "불러오는 중"
                    }))
                })
                .on_click(cx.listener(|a, _, _, cx| {
                    a.play(!a.playing);
                    cx.notify();
                })),
        );
        if let Some(error) = &self.player_error {
            area = area.child(
                row()
                    .absolute()
                    .bottom_4()
                    .left_4()
                    .right_4()
                    .gap_2()
                    .child(
                        label(error.clone())
                            .flex_1()
                            .line_clamp(2)
                            .text_color(rgb(WARN)),
                    )
                    .child(button("try", "다시 열기", false).on_click(cx.listener(
                        |a, _, w, cx| {
                            a.clear_player(w);
                            cx.notify();
                        },
                    ))),
            );
        } else if visible {
            area = area.child(
                row()
                    .absolute()
                    .left_3()
                    .right_3()
                    .top(px(15.))
                    .justify_center()
                    .child(
                        self.transport(e, cx)
                            .id("transport")
                            // The picture underneath toggles playback on click, which would undo
                            // the play button.
                            .occlude()
                            .on_hover(cx.listener(|a, inside: &bool, _, cx| {
                                a.controls_hover = *inside;
                                a.controls_seen = Instant::now();
                                cx.notify();
                            }))
                            .when(self.prefs.motion, |d| {
                                d.opacity(
                                    if self.playing
                                        && !self.controls_hover
                                        && !self.seeking
                                        && !self.volume_drag
                                    {
                                        ((IDLE.as_secs_f32()
                                            - self.controls_seen.elapsed().as_secs_f32())
                                            / 0.22)
                                            .clamp(0., 1.)
                                    } else {
                                        1.
                                    },
                                )
                            }),
                    ),
            );
        }
        area
    }
    fn delay_controls(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let mut stepper = row()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(SURFACE))
            .overflow_hidden();
        for (i, step) in [-50, 0, 50].into_iter().enumerate() {
            let text = match step {
                -50 => "−".into(),
                0 => format!("{:+} ms", e.delay),
                _ => "+".into(),
            };
            stepper = stepper.child(
                quiet(("adjust", i), text)
                    .rounded(px(0.))
                    .when(i == 1, |d| d.border_x_1().border_color(rgb(BORDER)))
                    .h(px(30.))
                    .px_2()
                    .w(px(if step == 0 { 80. } else { 30. }))
                    .text_size(px(if step == 0 { 13. } else { 18. }))
                    .tooltip(move |w, cx| {
                        Tooltip::new(["50ms 앞당김", "초기화", "50ms 늦춤"][i]).build(w, cx)
                    })
                    .on_click(cx.listener(move |a, _, _, cx| {
                        let item = &mut a.entries[a.selected];
                        if item.locked() {
                            return;
                        }
                        let delay = if step == 0 { 0 } else { item.delay + step };
                        if delay == item.delay {
                            return;
                        }
                        item.delay = delay;
                        item.output = None;
                        item.stage = Stage::Ready;
                        item.error = None;
                        if let Some(p) = &mut a.player {
                            p.delay(delay as f64 / 1000.);
                        }
                        cx.notify();
                    })),
            );
        }
        row()
            .h(px(52.))
            .px_5()
            .justify_between()
            .child(
                row()
                    .gap_2()
                    .child(glyph(Symbol::Captions, 18.))
                    .child("자막 미세 조정"),
            )
            .child(stepper)
    }
    fn workspace(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let mut body = col().flex_1().min_w_0().h_full().child(self.toolbar(e, cx));
        if self.details || (!e.stage.running() && e.preview.is_none()) {
            body = body.child(
                col()
                    .id(("info", e.id))
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .overflow_y_scroll()
                    .p_5()
                    .child(self.info(e, cx)),
            );
        } else if e.preview.is_some() {
            body = body.child(self.monitor(e, cx));
            if !e.locked() {
                body = body.child(self.delay_controls(e, cx));
            }
        } else {
            body = body.child(
                col()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .pb_8()
                    .gap_3()
                    .child(level(
                        self.prefs
                            .motion
                            .then(|| self.motion_start.elapsed().as_secs_f32()),
                        true,
                    ))
                    .child(heading(phase(e).to_owned()))
                    .child(div().w(px(310.)).mt_2().child(bar(e.displayed)))
                    .child(label(format!(
                        "{:.0}%   ·   {}",
                        e.fraction * 100.,
                        clock(e.started.elapsed().as_secs_f64())
                    ))),
            );
        }
        if e.stage.running() && (e.preview.is_some() || self.details) {
            body = body.child(
                row()
                    .h(px(48.))
                    .px_5()
                    .gap_3()
                    .child(label(phase(e).to_owned()))
                    .child(div().flex_1().child(bar(e.displayed)))
                    .child(label(format!("{:.0}%", 100. * e.fraction))),
            );
        }
        body = body.children(self.issues(e, cx));
        if let Some(err) = &e.error {
            body = body.child(
                div()
                    .id("error")
                    .max_h(px(76.))
                    .overflow_y_scroll()
                    .text_color(rgb(WARN))
                    .px_5()
                    .py_2()
                    .child(err.clone()),
            );
        }
        body
    }
    fn dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.confirm_close {
            Some(
                col()
                    .w(px(408.))
                    .p_6()
                    .gap_4()
                    .child(heading("작업을 중단하고 종료할까요?"))
                    .child(label(
                        "진행 중인 작업과 저장하지 않은 보정 결과가 사라집니다. 원본은 유지됩니다.",
                    ))
                    .child(
                        row().gap_2().justify_end().child(cancel_button(cx)).child(
                            button("exit", "작업 중단 후 종료", true)
                                .bg(rgb(0xb91c1c))
                                .border_color(rgb(0xb91c1c))
                                .text_color(rgb(TEXT))
                                .hover(|s| s.bg(rgb(0x991b1b)))
                                .on_click(cx.listener(|a, _, w, cx| a.quit(w, cx))),
                        ),
                    ),
            )
        } else if self.closing {
            Some(col().p_5().child("임시 파일 정리 중"))
        } else {
            self.editor.as_ref().map(|e| e.render(&self.load, cx))
        }
    }
}
pub(super) fn cancel_button(cx: &mut Context<Studio>) -> Stateful<Div> {
    button("dismiss", "취소", false).on_click(cx.listener(|a, _, _, cx| a.dismiss(cx)))
}
impl Render for Studio {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.dialog(cx);
        if dialog.is_none() && !self.workspace_focus.is_focused(w) {
            self.workspace_focus.focus(w, cx);
        }
        if dialog.is_none()
            && self.prefs.motion
            && w.is_window_active()
            && self
                .current()
                .is_none_or(|e| !self.details && e.preview.is_none() && e.stage.running())
        {
            w.request_animation_frame();
        }
        if self.prefs.motion
            && self.playing
            && !self.controls_hover
            && self.controls_seen.elapsed() < IDLE
            && self.controls_seen.elapsed() > IDLE - Duration::from_millis(230)
        {
            w.request_animation_frame();
        }
        let root = col()
            .id("studio")
            .relative()
            .size_full()
            .bg(rgb(BASE))
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .track_focus(&self.workspace_focus)
            .capture_key_down(cx.listener(|a, ev, w, cx| a.keys(ev, w, cx)))
            .on_mouse_move(cx.listener(|a, ev: &MouseMoveEvent, _, cx| {
                if ev.position != a.last_pointer {
                    a.last_pointer = ev.position;
                    if a.playing {
                        a.controls_seen = Instant::now();
                        cx.notify();
                    }
                }
            }))
            .child(self.track_pointer(cx))
            .drag_over::<ExternalPaths>(|d, _, _, _| d.border_2().border_color(rgb(ACCENT)))
            .on_drop(cx.listener(|a, paths: &ExternalPaths, w, cx| {
                if a.editor.is_none() && !a.confirm_close {
                    a.add(paths.paths(), w);
                    cx.notify();
                }
            }));
        let root = if let Some(e) = self.current() {
            root.child(
                div()
                    .flex()
                    .size_full()
                    .when(self.sidebar, |d| d.child(self.sidebar_view(cx)))
                    .child(self.workspace(e, cx)),
            )
        } else {
            root.child(self.welcome(cx))
        };
        root.when_some(self.notice.clone(), |d, msg| {
            d.child(
                row()
                    .absolute()
                    .bottom_4()
                    .left_4()
                    .right_4()
                    .justify_center()
                    .child(
                        row()
                            .occlude()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .shadow_lg()
                            .px_4()
                            .py_1()
                            .bg(rgb(SURFACE))
                            .gap_3()
                            .max_w(px(625.))
                            .child(div().min_w_0().line_clamp(3).text_ellipsis().child(msg))
                            .child(tool("notice", Symbol::X, "닫기").on_click(cx.listener(
                                |a, _, _, cx| {
                                    a.notice = None;
                                    cx.notify();
                                },
                            ))),
                    ),
            )
        })
        .when_some(dialog, |d, body| {
            d.child(
                col()
                    .id("modal")
                    .absolute()
                    .inset_0()
                    .justify_center()
                    .items_center()
                    .bg(rgba(0x00000077))
                    .occlude()
                    .track_focus(&self.dialog_focus)
                    .on_key_down(cx.listener(|a, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            a.dismiss(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(reveal(
                        body.rounded(px(10.))
                            .border_1()
                            .border_color(rgb(MUTED))
                            .shadow_lg()
                            .overflow_hidden()
                            .bg(rgb(BASE)),
                        "modal-in",
                        self.prefs.motion,
                    )),
            )
        })
    }
}
