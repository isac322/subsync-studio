use crate::{
    model::Analysis,
    queue::{Entry, Stage},
    Studio,
};
use gpui::{prelude::*, *};
use gpui_component::{tooltip::Tooltip, Icon, IconName};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

pub const BASE: u32 = 0x141418;
pub const PANEL: u32 = 0x202025;
pub const WARN: u32 = 0xffaa87;
const ERROR: u32 = 0xff6b6b;
pub const ACCENT: u32 = 0xff9466;
const TEXT: u32 = 0xf5f3f0;
pub(super) const MUTE: u32 = 0xaaa8af;
const SOFT: u32 = 0x2c2b31;
const GREEN: u32 = 0x84d5af;
static ART: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        include_bytes!("cover.svg").to_vec(),
    ))
});

pub fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col()
}
pub fn label(t: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(MUTE))
        .child(t.into())
}
pub fn heading(t: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(t.into())
}
pub fn button(
    id: impl Into<ElementId>,
    t: impl Into<SharedString>,
    primary: bool,
) -> Stateful<Div> {
    row()
        .id(id)
        .flex_none()
        .h(px(36.))
        .px_4()
        .gap_2()
        .justify_center()
        .rounded(px(10.))
        .border_1()
        .border_color(rgba(if primary { 0xffc49d9a } else { 0xffffff18 }))
        .shadow_sm()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if primary { 0x251509 } else { TEXT }))
        .bg(if primary {
            linear_gradient(
                180.,
                linear_color_stop(rgb(0xffad84), 0.),
                linear_color_stop(rgb(0xff895a), 1.),
            )
        } else {
            linear_gradient(
                180.,
                linear_color_stop(rgb(0x36363e), 0.),
                linear_color_stop(rgb(0x2b2b32), 1.),
            )
        })
        .hover(move |s| {
            s.bg(rgb(if primary { 0xffac83 } else { 0x414149 }))
                .border_color(rgba(0xffffff45))
        })
        .active(move |s| s.bg(rgb(if primary { 0xeb8054 } else { 0x232329 })))
        .child(t.into())
}
pub(super) fn quiet(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    row()
        .id(id)
        .px_3()
        .h(px(34.))
        .rounded_lg()
        .justify_center()
        .gap_2()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xc6c5ce))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0xffffff10)).text_color(rgb(TEXT)))
        .active(|s| s.bg(rgba(0xffffff1c)))
        .child(text.into())
}
pub(super) fn segment(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    quiet(id, text).h(px(31.)).flex_1().when(selected, |b| {
        b.bg(rgb(0x404048))
            .text_color(rgb(TEXT))
            .shadow_sm()
            .hover(|s| s.bg(rgb(0x46464f)))
    })
}
pub(super) fn group() -> Div {
    row()
        .p(px(3.))
        .rounded(px(11.))
        .bg(rgb(0x151519))
        .border_1()
        .border_color(rgba(0xffffff12))
}
pub(super) fn nav(
    id: impl Into<ElementId>,
    icon: IconName,
    text: &'static str,
    selected: bool,
) -> Stateful<Div> {
    row()
        .id(id)
        .gap_3()
        .h(px(37.))
        .px_3()
        .rounded_lg()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if selected { 0xffb391 } else { 0xc4c3cc }))
        .when(selected, |r| r.bg(rgb(0x3a2e2b)))
        .when(!selected, |r| {
            r.hover(|s| s.bg(rgb(0x2d2d34)).text_color(rgb(TEXT)))
        })
        .child(Icon::new(icon).size(px(16.)))
        .child(text)
}
pub(super) fn dialog_title(title: &'static str, icon: IconName, cx: &mut Context<Studio>) -> Div {
    row()
        .h(px(66.))
        .flex_none()
        .px_5()
        .gap_3()
        .border_b_1()
        .border_color(rgba(0xffffff10))
        .child(
            row()
                .size(px(34.))
                .rounded_lg()
                .bg(rgb(0x423029))
                .justify_center()
                .child(Icon::new(icon).text_color(rgb(ACCENT)).size(px(19.))),
        )
        .child(heading(title).flex_1())
        .child(
            tool("close-dialog", IconName::Close, "닫기")
                .on_click(cx.listener(|a, _, _, cx| a.dismiss(cx))),
        )
}
pub(super) fn dialog_footer() -> Div {
    row()
        .px_5()
        .h(px(68.))
        .flex_none()
        .border_t_1()
        .border_color(rgba(0xffffff14))
        .gap_2()
        .bg(rgb(0x1d1d22))
}
pub(super) fn cancel_button(cx: &mut Context<Studio>) -> Stateful<Div> {
    quiet("cancel-dialog", "취소").on_click(cx.listener(|a, _, _, cx| a.dismiss(cx)))
}
pub(super) fn tool(id: impl Into<ElementId>, icon: IconName, tip: &'static str) -> Stateful<Div> {
    row()
        .id(id)
        .size(px(32.))
        .justify_center()
        .rounded_lg()
        .text_color(rgb(MUTE))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SOFT)).text_color(rgb(TEXT)))
        .child(Icon::new(icon).size(px(17.)))
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
}
fn clock(s: f64) -> String {
    let t = s.max(0.) as i64;
    if t < 3600 {
        format!("{:02}:{:02}", t / 60, t % 60)
    } else {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    }
}
fn bar(v: f32) -> Div {
    div()
        .h(px(4.))
        .w_full()
        .rounded_full()
        .bg(rgb(0x414047))
        .child(
            div()
                .rounded_full()
                .bg(rgb(ACCENT))
                .h_full()
                .w(relative(v.clamp(0., 1.))),
        )
}
fn tone(e: &Entry) -> u32 {
    match e.stage {
        _ if e.missing_subtitles() => ERROR,
        Stage::Ready | Stage::Saved => GREEN,
        Stage::Failed | Stage::Missing => WARN,
        s if s.running() => ACCENT,
        _ => MUTE,
    }
}
fn phase(e: &Entry) -> &str {
    if e.stopping() {
        return "취소 중";
    }
    match e.phase.as_str() {
        "음성 확인" => "대사와 자막이 맞는지 확인 중",
        "자막 비교" => "내장 자막과 시작 시간 비교 중",
        "전체 분석" | "음성 구간 분석 중" | "음성 구간과 내장 대사 자막 분석 중" => {
            "영상 전체에서 대사 찾는 중"
        }
        "" => state_text(e),
        text => text,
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
    let offset = match shift {
        0 => String::new(),
        n => format!(
            "{:.3}초 {}",
            n.unsigned_abs() as f64 / 1000.,
            if n < 0 { "앞당김" } else { "늦춤" }
        ),
    };
    if scale == 1. {
        return if shift == 0 {
            "원래 자막 시간 유지".into()
        } else {
            format!("자막 {offset}")
        };
    }
    let rate = format!("{:.5}", (scale - 1.).abs() * 100.);
    let direction = if scale > 1. { "늘림" } else { "줄임" };
    let timing = format!(
        "자막 시간 {}% {direction}",
        rate.trim_end_matches('0').trim_end_matches('.')
    );
    if shift == 0 {
        timing
    } else {
        format!("{timing} · {offset}")
    }
}

fn mark() -> Div {
    row().gap(px(3.)).children(
        [11., 21., 16., 25., 10.]
            .into_iter()
            .map(|h| div().w(px(3.)).h(px(h)).rounded_full().bg(rgb(ACCENT))),
    )
}
fn tint(color: u32, a: f32) -> Rgba {
    Rgba { a, ..rgb(color) }
}
fn art(time: Option<f32>) -> Div {
    const HEIGHTS: &[u8] = &[
        1, 2, 4, 2, 8, 5, 3, 1, 5, 10, 18, 13, 7, 21, 27, 16, 10, 15, 6, 2, 3, 1, 5, 11, 19, 13,
        30, 38, 24, 33, 19, 11, 16, 8, 4, 2, 6, 13, 26, 39, 45, 27, 35, 20, 14, 23, 10, 6, 2, 3, 7,
        16, 11, 26, 31, 21, 12, 20, 8, 5, 9, 3, 1, 3, 7, 12, 17, 9, 5, 8, 4, 1, 3, 2, 1,
    ];
    div()
        .relative()
        .w(px(408.))
        .h(px(197.))
        .flex_none()
        .child(img(ART.clone()).size_full().object_fit(ObjectFit::Contain))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let center = bounds.origin.y + px(87.5);
                    let sweep = time.map_or(-1., |t| (t / 4.2).fract() * 1.6 - 0.3);
                    for (i, &height) in HEIGHTS.iter().enumerate() {
                        let x = i as f32 / (HEIGHTS.len() - 1) as f32;
                        let edge = (2. * x - 1.).abs();
                        let highlight = (1. - ((sweep - x) * 5.).powi(2)).max(0.);
                        let gain = time.map_or(1., |t| {
                            0.86 + 0.14 * (t * 3.8 - x * 19.).sin()
                                + 0.10 * (t * 6.2 + x * 38.).cos()
                                + 0.25 * highlight
                        });
                        let half = px((height as f32 * gain * 0.85).max(0.75));
                        let mut color = rgb(0x817779)
                            .blend(tint(ACCENT, (1.5 - edge * 1.9).clamp(0., 1.)))
                            .blend(tint(
                                0xffebcf,
                                (0.58 - edge * 1.7).max(0.) + highlight * 0.42,
                            ));
                        color.a = ((1. - edge) * 5.).clamp(0.12, 1.);
                        let origin =
                            point(bounds.origin.x + px(11.25 + i as f32 * 5.1), center - half);
                        window.paint_quad(
                            fill(Bounds::new(origin, size(px(3.), half * 2.)), color)
                                .corner_radii(px(1.5)),
                        );
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

pub(super) fn reveal(element: Div, id: impl Into<ElementId>, enabled: bool) -> AnyElement {
    if !enabled {
        return element.into_any_element();
    }
    element
        .relative()
        .with_animation(
            id,
            Animation::new(Duration::from_millis(225)).with_easing(ease_out_quint()),
            |d, t| d.opacity(0.32 + 0.68 * t).top(px((1. - t) * 9.)),
        )
        .into_any_element()
}
fn state_text(e: &Entry) -> &'static str {
    if e.stopping() {
        "취소 중"
    } else if e.missing_subtitles() {
        "자막 누락 확인"
    } else {
        e.stage.label()
    }
}

impl Studio {
    /// Lists where the video and subtitles differ. Clicking an entry plays that part.
    fn issues(&self, e: &Entry, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let issues = e.issues();
        (!issues.is_empty()).then(|| {
            col()
                .id("issues")
                .flex_none()
                .max_h(px(108.))
                .overflow_y_scroll()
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
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(SOFT)))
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
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let ready = self.entries.iter().filter(|e| e.batch_ready()).count();
        row()
            .h(px(60.))
            .flex_none()
            .px_5()
            .justify_between()
            .border_b_1()
            .border_color(rgb(0x2b2a2f))
            .child(
                row().gap_3().child(mark()).child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(20.))
                        .child(crate::desktop::NAME),
                ),
            )
            .child(
                row()
                    .gap_2()
                    .when(ready > 1, |r| {
                        r.child(
                            button("save-all", format!("{ready}개 저장"), false).on_click(
                                cx.listener(|a, _, _, cx| {
                                    a.save_all();
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .when(!self.entries.is_empty(), |r| {
                        r.child(
                            button("add", "파일 추가", false)
                                .child(Icon::new(IconName::Plus))
                                .on_click(cx.listener(|a, _, w, cx| a.pick("", w, cx))),
                        )
                    })
                    .child(
                        tool("prefs", IconName::Settings, "설정").on_click(cx.listener(
                            |a, _, w, cx| {
                                a.open_settings(w, cx);
                            },
                        )),
                    ),
            )
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let list = col()
            .id("queue")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_2()
            .gap_1()
            .children(self.entries.iter().enumerate().map(|(i, e)| {
                let selected = self.selected == i;
                let running = e.stage.running();
                let name = e.name();
                let full = name.clone();
                let item = col()
                    .id(("item", e.id))
                    .flex_none()
                    .px_3()
                    .py_3()
                    .gap_1()
                    .rounded_lg()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(0x343035)))
                    .when(!selected, |d| d.hover(|s| s.bg(rgb(0x27272d))))
                    .child(
                        row()
                            .gap_2()
                            .child(
                                Icon::new(if e.stage == Stage::Saved {
                                    IconName::CircleCheck
                                } else if e.stage == Stage::Failed {
                                    IconName::TriangleAlert
                                } else {
                                    IconName::Frame
                                })
                                .text_color(rgb(if selected { ACCENT } else { tone(e) }))
                                .size(px(16.)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name),
                            ),
                    )
                    .child(
                        row()
                            .pl(px(24.))
                            .gap_2()
                            .justify_between()
                            .child(label(state_text(e)).text_color(rgb(tone(e))))
                            .when(running, |d| d.child(div().flex_1().child(bar(e.displayed))))
                            .child(label(if running {
                                format!("{:.0}%", e.fraction * 100.)
                            } else if let Some(m) = &e.media {
                                clock(m.duration_ms as f64 / 1000.)
                            } else {
                                String::new()
                            })),
                    )
                    .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx))
                    .on_click(cx.listener(move |a, _, w, cx| {
                        a.focus_entry(i, w);
                        cx.notify();
                    }));
                if self.prefs.motion {
                    item.with_animation(
                        ("queue-in", e.id),
                        Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                        |d, t| {
                            d.relative()
                                .left(px(-12. * (1. - t)))
                                .opacity(0.25 + 0.75 * t)
                        },
                    )
                    .into_any_element()
                } else {
                    item.into_any_element()
                }
            }));
        col()
            .w(px(252.))
            .flex_none()
            .bg(rgb(0x1b1b20))
            .border_r_1()
            .border_color(rgb(0x2a292f))
            .child(
                row()
                    .h(px(58.))
                    .px_4()
                    .justify_between()
                    .child(label(format!("작업  {}", self.entries.len())))
                    .when(
                        self.paused
                            || self
                                .entries
                                .iter()
                                .any(|e| e.stage.pending() || e.stage.running()),
                        |r| {
                            r.child(
                                quiet(
                                    "pause",
                                    if self.paused {
                                        "계속"
                                    } else {
                                        "일시 정지"
                                    },
                                )
                                .text_color(rgb(if self.paused { ACCENT } else { MUTE }))
                                .tooltip(|w, cx| {
                                    Tooltip::new("새 작업 시작만 일시 정지").build(w, cx)
                                })
                                .on_click(cx.listener(
                                    |a, _, _, cx| {
                                        a.paused = !a.paused;
                                        cx.notify();
                                    },
                                )),
                            )
                        },
                    ),
            )
            .child(list)
            .child(div().p_3().child(self.drop_zone(true, cx)))
    }
    fn drop_zone(&self, compact: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        row()
            .id("drop-zone")
            .flex_none()
            .justify_center()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_dashed()
            .border_color(rgb(0x956248))
            .bg(rgb(0x272123))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(ACCENT)).bg(rgb(0x362923)))
            .when(compact, |d| d.w_full().h(px(48.)).text_size(px(13.)))
            .when(!compact, |d| d.mt_6().px_5().h(px(76.)).gap_3())
            .child(
                Icon::new(IconName::ArrowDown)
                    .text_color(rgb(ACCENT))
                    .size(px(18.)),
            )
            .child(if compact {
                "파일을 끌어다 놓으세요"
            } else {
                "MKV 또는 SRT를 여기로 끌어다 놓으세요"
            })
            .when(!compact, |d| {
                d.child(
                    button("browse-files", "파일 선택", true)
                        .ml_2()
                        .child(Icon::new(IconName::FolderOpen).size(px(16.))),
                )
            })
            .on_click(cx.listener(|a, _, w, cx| a.pick("", w, cx)))
    }
    fn welcome(&self, cx: &mut Context<Self>) -> Div {
        col()
            .size_full()
            .items_center()
            .justify_center()
            .pb(px(54.))
            .child(art(self
                .prefs
                .motion
                .then(|| self.motion_start.elapsed().as_secs_f32())))
            .child(
                div()
                    .mt_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(25.))
                    .child("영상 속 대사에 자막 싱크 맞추기"),
            )
            .child(
                label("같은 폴더에 이름이 같은 영상과 자막이 있으면 하나만 넣어도 됩니다.").mt_2(),
            )
            .child(
                label(if self.prefs.auto_save {
                    "분석이 끝나면 자막을 넣은 새 MKV를 자동으로 저장합니다."
                } else {
                    "보정한 자막을 미리 보고 새 MKV로 저장하세요."
                })
                .mt_1(),
            )
            .child(self.drop_zone(false, cx))
    }
    fn info(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let mut files = col().gap_3();
        for (kind, path) in [("mkv", &e.files.video), ("srt", &e.files.subtitle)] {
            let name = path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "선택 안 함".into());
            let full = path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            files = files.child(
                row()
                    .gap_3()
                    .child(label(kind.to_uppercase()).w(px(50.)))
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
                                if path.is_some() { "변경" } else { "선택" },
                                path.is_none(),
                            )
                            .on_click(cx.listener(move |a, _, w, cx| a.pick(kind, w, cx))),
                        )
                    }),
            );
        }
        let mut info = col().gap_5().w_full().max_w(px(680.)).child(files);
        if let Some(m) = &e.media {
            info = info.child(label("오디오")).child(col().gap_1().children(
                m.audio.iter().enumerate().map(|(i, audio)| {
                    let selected = e.audio == i;
                    row()
                        .id(("track", i))
                        .gap_3()
                        .px_3()
                        .h(px(45.))
                        .rounded_lg()
                        .bg(rgb(if selected { 0x352b29 } else { PANEL }))
                        .child(label(format!("{:02}", i + 1)))
                        .child(audio.language.to_uppercase())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(audio.name.clone()),
                        )
                        .when(audio.default, |d| d.child(label("기본")))
                        .when(selected, |d| {
                            d.child(Icon::new(IconName::Check).text_color(rgb(ACCENT)))
                        })
                        .when(!selected && (e.locked() || !e.files.complete()), |d| {
                            d.opacity(0.45)
                        })
                        .when(!selected && !e.locked() && e.files.complete(), |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(rgb(SOFT)))
                                .on_click(cx.listener(move |a, _, w, cx| {
                                    a.retry(Some(i), w);
                                    cx.notify();
                                }))
                        })
                }),
            ));
        }
        if let Some(p) = &e.preview {
            let result = &p.analysis;
            info = info.child(label("보정 결과")).child(
                row()
                    .gap_5()
                    .child(format!("자막 {}개", result.cues.len()))
                    .child(format!("{:.7}배", result.scale))
                    .child(format!("{:+} ms", result.shift_ms + e.delay))
                    .child(label(format!(
                        "{} · {}구간",
                        if p.used_reference {
                            "음성 + 내장 자막"
                        } else {
                            "음성"
                        },
                        result.residuals.len()
                    )))
                    .when_some(self.player.as_ref(), |d, p| {
                        d.child(label(p.decoder().to_owned()))
                    }),
            );
        }
        if e.stage == Stage::Saved {
            if let Some(path) = &e.output {
                info = info.child(label(path.display().to_string()));
            }
        }
        info
    }
    fn activity(&self, e: &Entry) -> Div {
        let elapsed = e.started.elapsed().as_secs_f64();
        col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .child(art(self
                .prefs
                .motion
                .then(|| self.motion_start.elapsed().as_secs_f32())))
            .child(
                col()
                    .w(px(390.))
                    .mt_3()
                    .gap_3()
                    .child(
                        row()
                            .justify_between()
                            .child(heading(phase(e).to_owned()))
                            .child(
                                heading(format!("{:.0}%", 100. * e.fraction))
                                    .text_color(rgb(ACCENT)),
                            ),
                    )
                    .child(bar(e.displayed))
                    .child(
                        row()
                            .justify_between()
                            .child(label(if e.prefs.auto_save {
                                "완료 후 자동 저장"
                            } else {
                                "완료 후 미리보기"
                            }))
                            .child(label(clock(elapsed))),
                    ),
            )
    }
    fn monitor(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let duration = e.media.as_ref().unwrap().duration_ms as f64 / 1000.;
        let timeline = self.timeline.clone();
        let mut panel = col().flex_1().min_h_0().gap_3().child(
            row()
                .id("screen")
                .flex_1()
                .min_h_0()
                .w_full()
                .justify_center()
                .overflow_hidden()
                .rounded_lg()
                .bg(rgb(0x070709))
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
            return panel.child(
                row()
                    .gap_2()
                    .child(
                        label(error.clone())
                            .flex_1()
                            .line_clamp(2)
                            .text_color(rgb(WARN)),
                    )
                    .child(
                        button("retry-player", "다시 열기", false).on_click(cx.listener(
                            |a, _, w, cx| {
                                a.clear_player(w);
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        panel = panel.child(
            row()
                .gap_3()
                .child(label(clock(e.position)))
                .child(
                    row()
                        .id("seek")
                        .flex_1()
                        .relative()
                        .h(px(18.))
                        .cursor_pointer()
                        .child(bar((e.position / duration) as f32))
                        .child(
                            canvas(move |b, _, _| timeline.set(b), |_, _, _, _| {})
                                .absolute()
                                .size_full(),
                        )
                        .on_click(cx.listener(move |a, event: &ClickEvent, _, cx| {
                            let b = a.timeline.get();
                            let fraction = (event.position().x - b.origin.x) / b.size.width;
                            a.seek(fraction as f64 * duration);
                            cx.notify();
                        })),
                )
                .child(label(clock(duration))),
        );
        let play = button("play", if self.playing { "Ⅱ" } else { "▶" }, false)
            .w(px(38.))
            .h(px(38.))
            .rounded_full()
            .bg(rgb(TEXT))
            .text_color(rgb(BASE))
            .hover(|s| s.bg(rgb(ACCENT)))
            .tooltip(|w, cx| Tooltip::new("재생 / 일시 정지").build(w, cx))
            .on_click(cx.listener(|a, _, _, cx| {
                a.play(!a.playing);
                cx.notify();
            }));
        let play = if self.prefs.motion {
            play.with_animation(
                ("play-state", usize::from(self.playing)),
                Animation::new(Duration::from_millis(240)),
                |d, t| {
                    let pulse = (std::f32::consts::PI * t).sin().max(0.);
                    d.bg(rgb(TEXT).blend(tint(ACCENT, pulse)))
                        .text_size(px(13. + 3. * pulse))
                },
            )
            .into_any_element()
        } else {
            play.into_any_element()
        };
        let mut jumps = group();
        let cues = &e.preview.as_ref().unwrap().analysis.cues;
        for (i, title) in ["초반", "중반", "후반"].into_iter().enumerate() {
            let at = cues[(cues.len() - 1) * [1, 50, 97][i] / 100].start + e.delay;
            jumps = jumps.child(quiet(("jump", i), title).h(px(30.)).on_click(cx.listener(
                move |a, _, _, cx| {
                    a.seek(at as f64 / 1000. - 1.);
                    a.play(true);
                    cx.notify();
                },
            )));
        }
        let transport = row().gap_3().child(play).child(jumps);
        let mut adjust = group();
        for (i, delta) in [-50, 0, 50].into_iter().enumerate() {
            let text = match delta {
                -50 => "−".to_owned(),
                0 => format!("{:+} ms", e.delay),
                _ => "+".to_owned(),
            };
            adjust = adjust.child(
                quiet(("shift", i), text)
                    .h(px(30.))
                    .px_2()
                    .when(i == 1, |d| d.w(px(82.)).text_color(rgb(ACCENT)))
                    .when(i != 1, |d| d.w(px(30.)).text_size(px(17.)))
                    .tooltip(move |w, cx| {
                        Tooltip::new(["50ms 앞당김", "초기화", "50ms 늦춤"][i]).build(w, cx)
                    })
                    .when(!e.locked(), |d| {
                        d.on_click(cx.listener(move |a, _, _, cx| {
                            let item = &mut a.entries[a.selected];
                            if item.locked() {
                                return;
                            }
                            let delay = if delta == 0 { 0 } else { item.delay + delta };
                            if item.delay == delay {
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
                        }))
                    }),
            );
        }
        let volume = row()
            .gap_1()
            .child(
                tool("vol-down", IconName::Minus, "음량 줄이기")
                    .on_click(cx.listener(|a, _, _, cx| a.volume_by(-10, cx))),
            )
            .child(label(format!("음량 {}%", self.volume)))
            .child(
                tool("vol-up", IconName::Plus, "음량 높이기")
                    .on_click(cx.listener(|a, _, _, cx| a.volume_by(10, cx))),
            );
        panel.child(
            row()
                .justify_between()
                .child(transport)
                .when(!e.locked(), |d| {
                    d.child(row().gap_2().child(label("자막")).child(adjust))
                })
                .child(volume),
        )
    }
    fn volume_by(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.volume = (self.volume + delta).clamp(0, 100);
        if let Some(p) = &mut self.player {
            p.volume(self.volume as f64);
        }
        cx.notify();
    }
    fn workspace(&self, e: &Entry, cx: &mut Context<Self>) -> Div {
        let preview = e.preview.is_some();
        let show_info = self.details || (!preview && !e.stage.running());
        let mut top = row()
            .gap_2()
            .h(px(36.))
            .flex_none()
            .child(heading(e.name()).flex_1().min_w_0().truncate());
        if preview || e.stage.running() {
            top = top.child(
                tool(
                    "info",
                    if show_info {
                        IconName::ChevronLeft
                    } else {
                        IconName::Settings2
                    },
                    if show_info {
                        "돌아가기"
                    } else {
                        "파일 및 트랙"
                    },
                )
                .on_click(cx.listener(|a, _, _, cx| {
                    a.play(false);
                    a.details = !a.details;
                    cx.notify();
                })),
            );
        }
        if !e.locked() {
            top = top.child(tool("remove", IconName::Close, "목록에서 제거").on_click(
                cx.listener(|a, _, w, cx| {
                    a.remove(w);
                    cx.notify();
                }),
            ));
        }
        let mut body = col().size_full().gap_3().child(top);
        body = if show_info {
            body.child(
                col()
                    .id(("info", e.id))
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .pt_6()
                    .child(self.info(e, cx)),
            )
        } else if preview {
            body.child(self.monitor(e, cx))
        } else {
            body.child(self.activity(e))
        };
        body = body.children(self.issues(e, cx));
        if let Some(error) = &e.error {
            body = body.child(
                div()
                    .id("error")
                    .max_h(px(72.))
                    .overflow_y_scroll()
                    .text_color(rgb(WARN))
                    .child(error.clone()),
            );
        }
        let mut footer = row().flex_none().h(px(48.)).gap_2().justify_end();
        if e.stage.pending() || e.stage.running() {
            if e.stage.running() && (preview || show_info) {
                footer = footer
                    .child(label(phase(e).to_owned()))
                    .child(div().flex_1().child(bar(e.displayed)))
                    .child(label(format!("{:.0}%", 100. * e.fraction)));
            }
            if !e.stopping() {
                footer = footer.child(button("cancel", "취소", false).on_click(cx.listener(
                    |a, _, _, cx| {
                        a.entries[a.selected].cancel();
                        cx.notify();
                    },
                )));
            }
        } else if let Some(p) = e.preview.as_ref().filter(|_| !show_info) {
            let result = &p.analysis;
            let summary = if e.stage == Stage::Saved {
                "자막을 넣은 새 MKV를 저장했습니다.".to_owned()
            } else {
                correction(result, e.delay)
            };
            footer = footer.child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_color(rgb(GREEN)).truncate().child(summary))
                    .when(
                        e.stage == Stage::Ready && self.player_error.is_none(),
                        |d| d.child(label("초반·중반·후반을 재생해 싱크를 확인하세요.")),
                    ),
            );
            footer = footer.child(
                quiet("as", "다른 이름으로")
                    .on_click(cx.listener(|a, _, w, cx| a.save(true, w, cx))),
            );
            if e.stage == Stage::Saved {
                let file = e.output.clone().unwrap();
                footer = footer.child(
                    button("reveal", "폴더에서 보기", true)
                        .on_click(move |_, _, cx| cx.reveal_path(&file)),
                );
            } else {
                footer = footer.child(
                    button("save", "자막 넣어 저장", true)
                        .child(Icon::new(IconName::ArrowDown))
                        .on_click(cx.listener(|a, _, w, cx| a.save(false, w, cx))),
                );
            }
        } else if e.files.complete() {
            footer = footer.child(
                button(
                    "retry",
                    if preview {
                        "다시 분석"
                    } else {
                        "싱크 분석"
                    },
                    true,
                )
                .on_click(cx.listener(|a, _, w, cx| {
                    a.retry(None, w);
                    cx.notify();
                })),
            );
        }
        body.child(footer)
    }
}
impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = col()
            .size_full()
            .bg(rgb(BASE))
            .text_color(rgb(TEXT))
            .text_size(px(14.));
        let dialog = if self.confirm_close {
            Some(col().w(px(440.)).child(dialog_title("작업을 중단하고 종료할까요?",IconName::TriangleAlert,cx))
                .child(div().p_5().child("진행 중인 작업과 저장하지 않은 보정 결과가 사라집니다. 원본 파일은 유지됩니다."))
                .child(dialog_footer().justify_end().child(cancel_button(cx))
                    .child(button("exit","작업 중단 후 종료",true).on_click(cx.listener(|a,_,w,cx|a.quit(w,cx))))))
        } else if self.closing {
            Some(col().p_5().child("임시 파일 정리 중"))
        } else {
            self.editor
                .as_ref()
                .map(|editor| editor.render(&self.load, cx))
        };
        if dialog.is_none() && !self.workspace_focus.is_focused(window) {
            self.workspace_focus.focus(window);
        }
        if dialog.is_none()
            && self.prefs.motion
            && window.is_window_active()
            && self
                .current()
                .is_none_or(|e| !self.details && e.preview.is_none() && e.stage.running())
        {
            window.request_animation_frame();
        }
        let mut right = col().flex_1().min_w_0().px_5().pt_3().pb_2().gap_2();
        if let Some(msg) = &self.notice {
            right = right.child(
                row()
                    .child(
                        label(msg.clone())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(rgb(WARN)),
                    )
                    .child(
                        tool("dismiss", IconName::Close, "닫기").on_click(cx.listener(
                            |a, _, _, cx| {
                                a.notice = None;
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        let (key, content) = if let Some(e) = self.current() {
            (
                e.id * 4 + usize::from(e.preview.is_some()) + 2 * usize::from(self.details),
                self.workspace(e, cx),
            )
        } else {
            (0, self.welcome(cx))
        };
        let content = col().flex_1().min_h_0().child(content);
        right = right.child(reveal(content, ("workspace", key), self.prefs.motion));
        root.id("studio")
            .relative()
            .track_focus(&self.workspace_focus)
            .capture_key_down(cx.listener(|a, e, w, cx| a.keys(e, w, cx)))
            .border_1()
            .border_color(rgb(BASE))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_color(rgb(ACCENT)))
            .on_drop(cx.listener(|a, paths: &ExternalPaths, w, cx| {
                if a.editor.is_none() && !a.confirm_close {
                    a.add(paths.paths(), w);
                }
                cx.notify();
            }))
            .child(self.header(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!self.entries.is_empty(), |d| d.child(self.sidebar(cx)))
                    .child(right),
            )
            .when_some(dialog, |root, body| {
                let panel = body
                    .rounded(px(18.))
                    .overflow_hidden()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgba(0xffffff22))
                    .shadow_2xl();
                root.child(
                    col()
                        .id("modal")
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .bg(rgba(0x06060ac4))
                        .occlude()
                        .track_focus(&self.dialog_focus)
                        .on_key_down(cx.listener(|a, e: &KeyDownEvent, _, cx| {
                            if e.keystroke.key == "escape" {
                                a.dismiss(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(reveal(panel, "dialog-enter", self.prefs.motion)),
                )
            })
            .into_any_element()
    }
}
