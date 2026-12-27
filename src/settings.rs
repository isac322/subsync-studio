use crate::{
    Studio,
    project::{AudioMode, Settings},
    view::*,
};
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputState};
use gpui_kit_assets::IconName;

pub struct Editor {
    draft: Settings,
    fields: Vec<Entity<InputState>>,
    tab: usize,
    last_toggle: Option<usize>,
    error: Option<String>,
}
impl Editor {
    pub fn about(&mut self) {
        self.tab = 4;
    }
    pub fn new(prefs: &Settings, w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let t = &prefs.tools;
        let fields = [
            &prefs.meta.name,
            &prefs.meta.language,
            &prefs.suffix,
            &prefs.language,
            &t.ffmpeg,
            &t.ffprobe,
            &t.mkvmerge,
            &t.mkvextract,
            &t.mpv,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .default_value(s.clone())
                    .placeholder(if i == 8 {
                        "시스템에서 자동 검색"
                    } else if i == 0 {
                        "트랙 이름 생략"
                    } else {
                        ""
                    })
            })
        })
        .collect();
        Self {
            draft: prefs.clone(),
            fields,
            tab: 0,
            last_toggle: None,
            error: None,
        }
    }
    fn values(&self, cx: &App) -> Settings {
        let value = |i: usize| self.fields[i].read(cx).value().trim().to_string();
        let mut prefs = self.draft.clone();
        prefs.meta.name = value(0);
        prefs.meta.language = value(1);
        prefs.suffix = value(2);
        prefs.language = value(3);
        let t = &mut prefs.tools;
        for (i, field) in [
            &mut t.ffmpeg,
            &mut t.ffprobe,
            &mut t.mkvmerge,
            &mut t.mkvextract,
            &mut t.mpv,
        ]
        .into_iter()
        .enumerate()
        {
            let v = value(i + 4);
            *field = if v.is_empty() {
                ["ffmpeg", "ffprobe", "mkvmerge", "mkvextract", ""][i].into()
            } else {
                v
            };
        }
        prefs
    }
    fn input(&self, i: usize, title: &'static str, cx: &mut Context<Studio>) -> Div {
        row()
            .gap_3()
            .child(div().w(px(145.)).child(title))
            .child(
                div().flex_1().child(
                    Input::new(&self.fields[i])
                        .h(px(36.))
                        .bg(rgb(0x121214))
                        .rounded(px(6.)),
                ),
            )
            .when(i >= 4, |d| {
                d.child(
                    tool(("browse", i), IconName::FolderOpen, "파일 찾기").on_click(cx.listener(
                        move |app, _, w, cx| {
                            let field = app.editor.as_ref().unwrap().fields[i].clone();
                            cx.spawn_in(w, async move |_, cx| {
                                if let Some(f) = rfd::AsyncFileDialog::new().pick_file().await {
                                    let _ = field.update_in(cx, |state, w, cx| {
                                        state.set_value(
                                            f.path().to_string_lossy().into_owned(),
                                            w,
                                            cx,
                                        )
                                    });
                                }
                            })
                            .detach();
                        },
                    )),
                )
            })
    }
    fn toggle(&self, i: usize, text: &'static str, enabled: bool, cx: &mut Context<Studio>) -> Div {
        let knob = div()
            .size(px(16.))
            .rounded_full()
            .shadow_sm()
            .bg(rgb(if enabled { 0x18181b } else { TEXT }));
        let knob = if self.draft.motion && self.last_toggle == Some(i) {
            knob.with_animation(
                ("switch", i * 2 + usize::from(enabled)),
                Animation::new(std::time::Duration::from_millis(175)).with_easing(ease_out_quint()),
                move |d, t| d.ml(px(16. * if enabled { t } else { 1. - t })),
            )
            .into_any_element()
        } else {
            knob.when(enabled, |d| d.ml(px(16.))).into_any_element()
        };
        row().justify_between().child(text).child(
            row()
                .id(("toggle", i))
                .w(px(36.))
                .h(px(20.))
                .p(px(2.))
                .rounded_full()
                .cursor_pointer()
                .bg(rgb(if enabled { ACCENT } else { BORDER }))
                .child(knob)
                .on_click(cx.listener(move |a, _, _, cx| {
                    let editor = a.editor.as_mut().unwrap();
                    editor.last_toggle = Some(i);
                    let d = &mut editor.draft;
                    let b = match i {
                        0 => &mut d.auto_analyze,
                        1 => &mut d.use_reference,
                        2 => &mut d.meta.default,
                        3 => &mut d.meta.forced,
                        4 => &mut d.meta.sdh,
                        5 => &mut d.auto_save,
                        6 => &mut d.motion,
                        _ => &mut d.notifications,
                    };
                    *b = !*b;
                    cx.notify();
                })),
        )
    }
    pub fn render(&self, load: &crate::load::Load, cx: &mut Context<Studio>) -> Div {
        let d = &self.draft;
        let pages = [
            ("오디오", IconName::AudioLines),
            ("자막", IconName::Captions),
            ("도구", IconName::SquareTerminal),
            ("일반", IconName::Settings),
            ("정보", IconName::Info),
        ];
        let mut body = col().gap_4();
        match self.tab {
            0 => {
                body = body
                    .child(label("기준 오디오"))
                    .child(
                        group().children(
                            [
                                ("기본 트랙", AudioMode::Default),
                                ("첫 번째 트랙", AudioMode::First),
                                ("선호 언어", AudioMode::Language),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (title, mode))| {
                                segment(("mode", i), title, d.mode == mode).on_click(cx.listener(
                                    move |a, _, _, cx| {
                                        a.editor.as_mut().unwrap().draft.mode = mode.clone();
                                        cx.notify();
                                    },
                                ))
                            }),
                        ),
                    )
                    .when(d.mode == AudioMode::Language, |b| {
                        b.child(self.input(3, "선호 언어 코드", cx))
                    })
                    .child(self.toggle(0, "파일 추가 시 자동 분석", d.auto_analyze, cx))
                    .child(self.toggle(1, "내장 자막과 대조", d.use_reference, cx));
            }
            1 => {
                body = body
                    .child(self.input(0, "자막 트랙 이름", cx))
                    .child(self.input(1, "언어 코드", cx))
                    .child(label("한국어 kor  ·  영어 eng  ·  일본어 jpn"))
                    .child(self.toggle(2, "기본 자막으로 표시", d.meta.default, cx))
                    .child(self.toggle(3, "강제 표시 자막", d.meta.forced, cx))
                    .child(self.toggle(4, "청각 장애인용 자막 (SDH)", d.meta.sdh, cx))
                    .child(self.input(2, "파일명 접미사", cx));
            }
            2 => {
                for (i, title) in [
                    "FFmpeg",
                    "FFprobe",
                    "mkvmerge",
                    "mkvextract",
                    "libmpv 라이브러리",
                ]
                .into_iter()
                .enumerate()
                {
                    body = body.child(self.input(i + 4, title, cx));
                }
            }
            3 => {
                body = body
                    .child(label("동시 작업 수"))
                    .child(group().children([0, 1, 2, 3, 4].into_iter().map(|n| {
                        segment(
                            ("limit", n),
                            if n == 0 {
                                "자동".into()
                            } else {
                                format!("최대 {n}개")
                            },
                            d.parallel_limit == n,
                        )
                        .on_click(cx.listener(move |a, _, _, cx| {
                            a.editor.as_mut().unwrap().draft.parallel_limit = n;
                            cx.notify();
                        }))
                    })))
                    .child(label(load.summary()))
                    .child(self.toggle(5, "분석 후 새 MKV 자동 저장", d.auto_save, cx))
                    .child(self.toggle(6, "애니메이션", d.motion, cx))
                    .when(cfg!(target_os = "linux"), |b| {
                        b.child(self.toggle(7, "백그라운드 작업 알림", d.notifications, cx))
                    });
            }
            _ => {
                body = body
                    .child(format!(
                        "Subsync Studio  {}  ·  GPL-3.0-or-later",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .child(label(
                        "Ctrl+O  파일 열기     Ctrl+S  저장     Ctrl+Shift+S  다른 이름으로 저장",
                    ))
                    .child(label(
                        "Space  재생·정지     ← →  5초 이동     ↑ ↓  작업 이동",
                    ))
                    .child(label("Ctrl+B  작업 목록 표시 또는 숨기기"))
                    .child(label(
                        "Ctrl+,  설정     Delete  목록에서 제거     Ctrl+Q  종료",
                    ))
                    .child(
                        row()
                            .gap_2()
                            .child(
                                button("project", "프로젝트", false)
                                    .on_click(|_, _, cx| cx.open_url(env!("CARGO_PKG_REPOSITORY"))),
                            )
                            .child(button("issues", "문제 신고", false).on_click(|_, _, cx| {
                                cx.open_url(concat!(env!("CARGO_PKG_REPOSITORY"), "/issues"))
                            })),
                    );
            }
        }
        let navigation = group()
            .flex_none()
            .mx_5()
            .mt_5()
            .justify_center()
            .gap_1()
            .children(pages.into_iter().enumerate().map(|(i, (title, icon))| {
                col()
                    .id(("tab", i))
                    .flex_1()
                    .h(px(53.))
                    .gap_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgba(0))
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(rgb(MUTE))
                    .when(i == self.tab, |r| {
                        r.bg(rgb(BORDER))
                            .border_color(rgba(HAIR))
                            .text_color(rgb(TEXT))
                            .shadow_sm()
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(i != self.tab, |r| {
                        r.hover(|s| s.bg(rgba(0xffffff0d)).text_color(rgb(TEXT)))
                    })
                    .child(glyph(icon, 17.))
                    .child(title)
                    .on_click(cx.listener(move |a, _, _, cx| {
                        let editor = a.editor.as_mut().unwrap();
                        editor.last_toggle = None;
                        editor.tab = i;
                        cx.notify();
                    }))
            }));
        col()
            .w(px(620.))
            .h(px(504.))
            .child(navigation)
            .child(
                col()
                    .id(("prefs-body", self.tab))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .child(reveal(body, ("settings", self.tab), d.motion)),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(label(e).px_5().py_2().text_color(rgb(WARN)))
            })
            .child(
                row()
                    .h(px(62.))
                    .flex_none()
                    .px_5()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgba(0xffffff14))
                    .child(
                        quiet("reset", "기본값 복원").on_click(cx.listener(|a, _, w, cx| {
                            let mut editor = Editor::new(&Settings::default(), w, cx);
                            editor.tab = a.editor.as_ref().unwrap().tab;
                            a.editor = Some(editor);
                            cx.notify();
                        })),
                    )
                    .child(div().flex_1())
                    .child(cancel_button(cx))
                    .child(
                        button("apply", "저장", true)
                            .min_w(px(88.))
                            .on_click(cx.listener(|a, _, w, cx| {
                                let e = a.editor.as_mut().unwrap();
                                let prefs = e.values(cx);
                                if let Err(err) = prefs.save() {
                                    e.error = Some(err.to_string());
                                    cx.notify();
                                    return;
                                }
                                a.apply(prefs, w);
                                cx.notify();
                            })),
                    ),
            )
    }
}
