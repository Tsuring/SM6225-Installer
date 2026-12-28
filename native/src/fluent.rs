use super::*;
use egui::{
    pos2, vec2, Align, Color32 as C, CornerRadius, FontId, Frame, Layout, Rect, RichText as R,
    Sense, Stroke, StrokeKind, Ui,
};
fn rgb(h: u32) -> C {
    C::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}
#[derive(Clone, Copy)]
struct Theme {
    ink: C,
    sub: C,
    border: C,
    field: C,
    panel: C,
    accent: C,
    on: C,
    tint: C,
    green: C,
    warning: C,
    low: C,
    canvas: C,
    top: C,
}
fn colors(dark: bool) -> Theme {
    let color = |a, b| rgb(if dark { b } else { a });
    Theme {
        ink: color(0x182334, 0xf6f8fd),
        sub: color(0x566477, 0xb1c0d1),
        border: color(0xd9e0e9, 0x384353),
        field: color(0xf9fbfe, 0x181f2a),
        panel: color(0xffffff, 0x232b38),
        accent: color(0x0867c3, 0x79c5ff),
        on: color(0xffffff, 0x092038),
        tint: color(0xe8f2ff, 0x253f59),
        green: color(0x087750, 0x66e0b1),
        warning: color(0x9a4716, 0xffbc7b),
        low: color(0xecf1f7, 0x303b4b),
        canvas: color(0xf1f4f9, 0x151b24),
        top: color(0xe6f0fe, 0x18293e),
    }
}
pub(super) fn setup(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::System);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let c = colors(theme == egui::Theme::Dark);
        ctx.style_mut_of(theme, |s| {
            s.spacing.item_spacing = vec2(8., 6.);
            s.spacing.interact_size.y = 26.;
            s.spacing.button_padding = vec2(10., 5.);
            s.text_styles
                .insert(egui::TextStyle::Body, FontId::proportional(14.));
            s.text_styles
                .insert(egui::TextStyle::Button, FontId::proportional(13.));
            s.visuals.override_text_color = Some(c.ink);
            s.visuals.window_fill = c.panel;
            s.visuals.panel_fill = c.canvas;
            s.visuals.window_stroke = Stroke::new(1.0_f32, c.border);
            s.visuals.window_corner_radius = CornerRadius::same(12);
            s.visuals.extreme_bg_color = c.field;
            s.visuals.selection.bg_fill = c.tint;
            s.visuals.selection.stroke = Stroke::new(1.0_f32, c.accent);
            let widgets = &mut s.visuals.widgets;
            widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, c.border);
            widgets.inactive.bg_fill = c.field;
            widgets.inactive.weak_bg_fill = c.field;
            widgets.inactive.bg_stroke = Stroke::new(1.0_f32, c.border);
            widgets.hovered.weak_bg_fill = c.tint;
            widgets.hovered.bg_stroke = Stroke::new(1.0_f32, c.accent);
            widgets.active.weak_bg_fill = c.tint;
            for w in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                w.corner_radius = CornerRadius::same(6);
                w.expansion = 0.;
            }
        });
    }
}
fn gradient(ui: &Ui, b: Rect, top: C, bottom: C) {
    let mut mesh = egui::Mesh::default();
    for (pt, color) in [
        (b.left_top(), top),
        (b.right_top(), top),
        (b.right_bottom(), bottom),
        (b.left_bottom(), bottom),
    ] {
        mesh.colored_vertex(pt, color);
    }
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    ui.painter().add(mesh);
}
fn mark(ui: &Ui, r: Rect) {
    let p = ui.painter();
    p.rect_filled(r, 12, rgb(0x0868ce));
    let q = |x: f32, y: f32| r.min + vec2(x, y);
    p.add(egui::Shape::convex_polygon(
        vec![
            q(0., 25.),
            q(0., 13.),
            q(1., 8.),
            q(4., 4.),
            q(9., 1.),
            q(13., 0.),
            q(33., 0.),
            q(38., 1.),
            q(42., 4.),
            q(45., 8.),
            q(46., 13.),
            q(46., 25.),
            q(23., 35.),
        ],
        rgb(0x148bed),
        Stroke::NONE,
    ));
    p.add(egui::Shape::line(
        vec![q(12., 27.), q(23., 33.), q(34., 27.)],
        Stroke::new(3.3_f32, rgb(0xa4ebff)),
    ));
    p.line_segment([q(23., 10.), q(23., 24.)], Stroke::new(4.0_f32, C::WHITE));
    p.add(egui::Shape::line(
        vec![q(14., 17.), q(23., 25.), q(32., 17.)],
        Stroke::new(4.0_f32, C::WHITE),
    ));
}
fn symbol(ui: &mut Ui, kind: u8, c: Theme) {
    let (b, _) = ui.allocate_exact_size(vec2(32., 32.), Sense::hover());
    let p = ui.painter();
    p.rect_filled(b, 8, c.tint);
    let pt = |x: f32, y: f32| b.min + vec2(x, y);
    let stroke = Stroke::new(1.7_f32, c.accent);
    let line = |v: Vec<(f32, f32)>| {
        p.add(egui::Shape::line(
            v.into_iter().map(|(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    match kind {
        0 => {
            line(vec![
                (7., 22.),
                (7., 10.),
                (13., 10.),
                (15., 12.),
                (25., 12.),
                (25., 23.),
                (7., 23.),
                (7., 22.),
            ]);
            line(vec![(7., 15.), (25., 15.)]);
        }
        1 => {
            p.circle_stroke(pt(16., 12.), 3.7, stroke);
            line(vec![
                (9., 24.),
                (9., 21.),
                (11., 19.),
                (14., 18.),
                (18., 18.),
                (21., 19.),
                (23., 21.),
                (23., 24.),
            ]);
        }
        2 => {
            for radius in [5., 9.5, 14.] {
                p.add(egui::Shape::line(
                    (0..=32)
                        .map(|i| {
                            let a = i as f32 / 18. - 0.89;
                            pt(16. + a.sin() * radius, 23. - a.cos() * radius)
                        })
                        .collect(),
                    stroke,
                ));
            }
            p.circle_filled(pt(16., 23.), 1.7, c.accent);
        }
        4 => {
            let arc = (0..=36)
                .map(|i| {
                    let a = i as f32 * 0.145 - 1.9;
                    (16. + 8. * a.cos(), 16. + 8. * a.sin())
                })
                .collect();
            line(arc);
            line(vec![(9., 19.), (8., 14.), (13., 15.)]);
        }
        _ => {
            p.rect_stroke(b.shrink2(vec2(6.5, 8.)), 3, stroke, StrokeKind::Inside);
            line(vec![(11., 13.), (14., 16.), (11., 19.)]);
            line(vec![(16., 19.), (21., 19.)]);
        }
    };
}
fn card(ui: &mut Ui, c: Theme, body: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let pad = if ui.ctx().screen_rect().height() < 690. {
        13i8
    } else {
        18i8
    };
    Frame::new()
        .fill(c.panel)
        .corner_radius(12)
        .stroke(Stroke::new(1.0_f32, c.border))
        .inner_margin(egui::Margin::same(pad))
        .show(ui, |ui| {
            ui.set_width((w - pad as f32 * 2. - 2.).max(60.));
            ui.spacing_mut().item_spacing = vec2(8., if pad == 13 { 5. } else { 7. });
            body(ui)
        });
}
fn text(ui: &mut Ui, t: &str, color: C, size: f32) {
    ui.label(R::new(t).size(size).color(color));
}
fn head(
    ui: &mut Ui,
    c: Theme,
    kind: u8,
    title: &str,
    on: Option<bool>,
    badge: Option<&str>,
) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        symbol(ui, kind, c);
        ui.add_space(2.);
        ui.label(R::new(title).size(16.).strong().color(c.ink));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(value) = on {
                let (r, resp) = ui.allocate_exact_size(vec2(42., 22.), Sense::click());
                let p = ui.painter();
                p.rect(
                    r,
                    11,
                    if value { c.accent } else { c.field },
                    Stroke::new(
                        1.0_f32,
                        if value || resp.hovered() {
                            c.accent
                        } else {
                            c.sub
                        },
                    ),
                    StrokeKind::Inside,
                );
                let pos = pos2(
                    if value {
                        r.right() - 11.
                    } else {
                        r.left() + 11.
                    },
                    r.center().y,
                );
                p.circle_filled(
                    pos,
                    if resp.hovered() { 7.5 } else { 6.5 },
                    if value { c.on } else { c.sub },
                );
                if resp.has_focus() {
                    p.rect_stroke(
                        r.expand(3.),
                        12,
                        Stroke::new(1.0_f32, c.accent),
                        StrokeKind::Outside,
                    );
                }
                clicked = resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked();
                text(ui, if value { "켬" } else { "끔" }, c.sub, 13.);
            } else if let Some(label) = badge {
                Frame::new()
                    .fill(c.low)
                    .corner_radius(5)
                    .inner_margin(egui::Margin::symmetric(9, 4))
                    .show(ui, |ui| text(ui, label, c.ink, 13.));
            }
        });
    });
    ui.add_space(2.);
    clicked
}
fn edit(ui: &mut Ui, value: &mut String, hint: &str, masked: bool, width: f32, c: Theme) {
    let width = width.max(40.);
    let area = Rect::from_min_size(ui.next_widget_position(), vec2(width, 34.));
    let bg = ui.painter().add(egui::Shape::Noop);
    let response = ui.add_sized(
        vec2(width, 34.),
        egui::TextEdit::singleline(value)
            .frame(false)
            .margin(egui::Margin::symmetric(10, 7))
            .vertical_align(Align::Center)
            .desired_width((width - 20.).max(10.))
            .hint_text(R::new(hint).color(c.sub))
            .password(masked)
            .font(FontId::proportional(14.)),
    );
    let rect = Rect::from_center_size(response.rect.center(), area.size());
    let stroke = if response.has_focus() {
        c.accent
    } else if response.hovered() {
        c.sub
    } else {
        c.border
    };
    ui.painter()
        .set(bg, egui::Shape::rect_filled(rect, 6, c.field));
    ui.painter()
        .rect_stroke(rect, 6, Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
    if response.has_focus() {
        ui.painter().hline(
            rect.x_range().shrink(4.),
            rect.bottom() - 1.,
            Stroke::new(2.0_f32, c.accent),
        );
    }
}
fn reveal(ui: &mut Ui, field: &mut String, show: &mut bool, hint: &str, c: Theme) {
    ui.horizontal(|ui| {
        edit(ui, field, hint, !*show, ui.available_width() - 46., c);
        let (r, t) = ui.allocate_exact_size(vec2(38., 34.), Sense::click());
        let p = ui.painter();
        p.rect(
            r,
            6,
            if t.hovered() { c.tint } else { c.field },
            Stroke::new(1.0_f32, c.border),
            StrokeKind::Inside,
        );
        let o = r.center();
        let col = if *show { c.accent } else { c.sub };
        p.add(egui::Shape::line(
            (0..=32)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::TAU / 32.;
                    o + vec2(a.cos() * 9., a.sin() * 5.4)
                })
                .collect(),
            Stroke::new(1.4_f32, col),
        ));
        p.circle_stroke(o, 2.2, Stroke::new(1.4_f32, col));
        if *show {
            p.line_segment(
                [o + vec2(-8., -8.), o + vec2(8., 8.)],
                Stroke::new(1.6_f32, col),
            );
        }
        if t.on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if *show {
                "비밀번호 숨기기"
            } else {
                "비밀번호 표시"
            })
            .clicked()
        {
            *show = !*show;
        }
    });
}
fn choose(ui: &mut Ui, c: Theme, option: &mut bool, names: [&str; 2]) {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 8.) / 2.;
        for (i, name) in names.into_iter().enumerate() {
            let active = (i == 1) == *option;
            let (area, t) = ui.allocate_exact_size(vec2(w, 32.), Sense::click());
            if t.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *option = i == 1;
            }
            ui.painter().rect(
                area,
                6,
                if active { c.tint } else { c.field },
                Stroke::new(1.0_f32, if active { c.accent } else { c.border }),
                StrokeKind::Inside,
            );
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                name,
                FontId::proportional(13.),
                if active { c.accent } else { c.sub },
            );
        }
    });
}

impl InstallerApp {
    fn paths(&mut self, ui: &mut Ui, c: Theme) {
        card(ui, c, |ui| {
            head(
                ui,
                c,
                0,
                if self.mode == Mode::Restore {
                    "백업 및 복원 파일"
                } else {
                    "백업 및 설치 파일"
                },
                None,
                None,
            );
            text(
                ui,
                if self.mode == Mode::Restore {
                    "별도 복원 작업 폴더"
                } else {
                    "저장 위치"
                },
                c.ink,
                13.,
            );
            ui.horizontal(|ui| {
                edit(
                    ui,
                    &mut self.output_folder,
                    "폴더 선택",
                    false,
                    ui.available_width() - 84.,
                    c,
                );
                if ui
                    .add_sized([76., 34.], egui::Button::new("찾아보기"))
                    .clicked()
                {
                    self.browse_output();
                }
            });
            text(
                ui,
                if self.mode == Mode::Restore {
                    "백업 원본과 분리된 빈 NTFS 폴더 · 35 GiB 이상"
                } else {
                    if cfg!(feature = "standalone") {
                        "로컬 NTFS 70 GiB · 인터넷 연결 필요"
                    } else {
                        "로컬 NTFS 드라이브에 70 GiB 이상 필요"
                    }
                },
                c.sub,
                12.,
            );
            if self.mode == Mode::Restore && !self.restore_output_empty() {
                text(
                    ui,
                    "복원 작업 폴더를 확인하세요. 기존 백업과 다른 빈 폴더가 필요합니다.",
                    c.warning,
                    12.,
                );
            }
            ui.add_space(3.);
            if self.mode == Mode::Install {
                text(ui, "기존 Android 백업  ·  선택", c.ink, 13.);
                ui.horizontal(|ui| {
                    let selected = !self.existing_folder.is_empty();
                    edit(
                        ui,
                        &mut self.existing_folder,
                        "새 백업 만들기",
                        false,
                        ui.available_width() - if selected { 124. } else { 84. },
                        c,
                    );
                    if ui
                        .add_sized([76., 34.], egui::Button::new("폴더 선택"))
                        .clicked()
                    {
                        self.browse_existing();
                    }
                    if selected
                        && ui
                            .add_sized([32., 34.], egui::Button::new("×"))
                            .on_hover_text("선택 해제")
                            .clicked()
                    {
                        self.existing_folder.clear();
                    }
                });
                text(
                    ui,
                    "기기와 모든 해시가 일치하면 기존 백업을 사용합니다.",
                    c.sub,
                    12.,
                );
            } else {
                text(ui, "Android 복원 백업 폴더", c.ink, 13.);
                ui.horizontal(|ui| {
                    let selected = !self.restore_backup.is_empty();
                    edit(
                        ui,
                        &mut self.restore_backup,
                        "이전 작업 폴더 또는 Android 폴더",
                        false,
                        ui.available_width() - if selected { 124. } else { 84. },
                        c,
                    );
                    if ui
                        .add_sized([76., 34.], egui::Button::new("폴더 선택"))
                        .clicked()
                    {
                        self.browse_restore_backup();
                    }
                    if selected
                        && ui
                            .add_sized([32., 34.], egui::Button::new("×"))
                            .on_hover_text("선택 해제")
                            .clicked()
                    {
                        self.restore_backup.clear();
                    }
                });
                text(
                    ui,
                    "기존 설치기 0.5.2 등의 백업을 지원합니다. device.json 식별 정보를 확인합니다.",
                    c.sub,
                    12.,
                );
            }
            ui.add_space(6.);
            text(ui, "Firehose 프로그래머", c.ink, 13.);
            if let Some(path) = &self.programmer_path {
                text(ui, &format!("선택 파일: {}", path.display()), c.sub, 12.);
                text(
                    ui,
                    &format!("SHA-256: {}", self.programmer_hash.as_deref().unwrap_or("")),
                    c.sub,
                    12.,
                );
            } else if crate::programmer::bundled_available() {
                text(
                    ui,
                    if cfg!(feature = "bundled-firehose") {
                        "내장 Firehose 사용 · FW462"
                    } else {
                        "기본 Firehose 사용"
                    },
                    c.sub,
                    12.,
                );
                if cfg!(feature = "bundled-firehose") {
                    let h = crate::programmer::default_hash();
                    ui.label(
                        R::new(format!("SHA-256  {}…{}", &h[..12], &h[56..]))
                            .size(12.)
                            .color(c.sub),
                    )
                    .on_hover_text(h);
                }
            } else {
                text(
                    ui,
                    if cfg!(feature = "standalone") {
                        "기기용 Firehose를 선택하세요. 첫 부팅 시 인터넷이 필요합니다."
                    } else {
                        "동봉본이 없습니다. 외부 Firehose를 선택하세요."
                    },
                    c.warning,
                    12.,
                );
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.busy, egui::Button::new("외부 ELF 선택"))
                    .clicked()
                {
                    self.browse_programmer();
                }
                if (self.programmer_path.is_some() || self.programmer_error.is_some())
                    && crate::programmer::bundled_available()
                    && ui
                        .add_enabled(!self.busy, egui::Button::new("기본값으로 복귀"))
                        .clicked()
                {
                    self.use_bundled_programmer();
                }
            });
            if self.programmer_path.is_some() {
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.checkbox(
                        &mut self.programmer_trusted,
                        "이 Firehose의 출처를 신뢰합니다.",
                    );
                });
                if !self.programmer_trusted {
                    text(
                        ui,
                        "출처를 신뢰한다고 확인해야 사용할 수 있습니다.",
                        c.warning,
                        12.,
                    );
                }
            }
            if let Some(error) = &self.programmer_error {
                text(ui, error, c.warning, 12.);
            }
            let note = if cfg!(feature = "bundled-firehose")
                && self.programmer_path.is_none()
                && self.programmer_error.is_none()
            {
                "검증 단계에서 내장 파일을 기기로 전송합니다. 다른 파일이 필요하면 외부 ELF를 선택하세요."
            } else {
                "AArch64 ELF 형식만 지원합니다(.elf, .efi). 검증 단계에서 기기에 전송되므로 출처와 해시를 먼저 확인하세요."
            };
            text(ui, note, c.sub, 12.);
        });
    }
    fn restore_info(&self, ui: &mut Ui, c: Theme) {
        card(ui, c, |ui| {
            head(ui, c, 1, "Android 전체 복원", None, None);
            text(
                ui,
                "기존 설치기가 만든 기기별 백업을 사용합니다.",
                c.ink,
                14.,
            );
            ui.add_space(5.);
            text(
                ui,
                "0.5.2 등 백업의 device.json에서 기기 식별 정보를 읽어 대조합니다.",
                c.sub,
                12.,
            );
            text(
                ui,
                "복원 원본은 별도 보관하고, 작업 폴더에는 복사하지 마세요.",
                c.sub,
                12.,
            );
            ui.add_space(9.);
            text(ui, "복원 순서", c.ink, 13.);
            for step in self.step_names() {
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3., c.accent);
                    text(ui, step, c.sub, 12.);
                });
            }
        });
        ui.add_space(7.);
        card(ui, c, |ui| {
            head(ui, c, 0, "별도 작업 공간", None, None);
            text(
                ui,
                "원본 백업 폴더와 분리된 빈 NTFS 폴더를 선택하세요.",
                c.ink,
                13.,
            );
            text(
                ui,
                "35 GiB 이상을 권장합니다. 복원 검증 중 임시 작업 데이터가 저장됩니다.",
                c.sub,
                12.,
            );
            text(
                ui,
                "복원이 끝나도 Android 원본 백업은 그대로 유지하세요.",
                c.sub,
                12.,
            );
        });
    }
    fn options(&mut self, ui: &mut Ui, c: Theme) {
        card(ui, c, |ui| {
            head(ui, c, 1, "Ubuntu 계정", None, Some(&self.username));
            text(ui, "계정 이름", c.ink, 13.);
            edit(
                ui,
                &mut self.username,
                "ubuntu",
                false,
                ui.available_width(),
                c,
            );
            if !crate::account::valid(&self.username) {
                text(ui, "소문자로 시작하는 1~32자. 소문자·숫자·하이픈·밑줄만 가능하며 시스템 예약 계정은 제외합니다.", c.warning, 12.);
            }
            ui.add_space(4.);
            text(ui, "초기 비밀번호", c.ink, 13.);
            reveal(
                ui,
                &mut self.password,
                &mut self.reveal_password,
                "영문 키보드로 입력 가능한 10~72자",
                c,
            );
            text(ui, "비밀번호 확인", c.ink, 13.);
            edit(
                ui,
                &mut self.password_again,
                "한 번 더 입력",
                !self.reveal_password,
                ui.available_width(),
                c,
            );
            let (hint, hue) = self.validation();
            if !self.password.is_empty() {
                text(
                    ui,
                    hint,
                    if hue == GREEN {
                        c.green
                    } else if hue == RED {
                        c.warning
                    } else {
                        c.sub
                    },
                    12.,
                );
            }
        });
        if cfg!(feature = "standalone") {
            ui.add_space(7.);
            card(ui, c, |ui| {
                if head(
                    ui,
                    c,
                    4,
                    "보드 설치 후 자동 재부팅",
                    Some(self.auto_reboot),
                    None,
                ) {
                    self.auto_reboot = !self.auto_reboot;
                }
                if self.auto_reboot {
                    text(
                        ui,
                        "설치와 검증이 끝나면 60초 후 한 번 재부팅합니다.",
                        c.ink,
                        13.,
                    );
                } else {
                    text(ui, "설치 완료를 확인한 뒤 직접 재부팅하세요.", c.ink, 13.);
                }
                text(
                    ui,
                    "첫 부팅 설정에 약 25~30분이 걸립니다. 전원과 인터넷을 유지하세요.",
                    c.sub,
                    12.,
                );
            });
        }
        ui.add_space(7.);
        card(ui, c, |ui| {
            ui.horizontal(|ui| {
                ui.label(R::new("호스트명").size(14.).strong().color(c.ink));
                ui.add_space(6.);
                edit(
                    ui,
                    &mut self.hostname,
                    "기기 이름",
                    false,
                    ui.available_width(),
                    c,
                );
            });
            if !crate::hostname::valid(&self.hostname) {
                text(ui, "소문자, 숫자, 중간 하이픈으로 1~63자", c.warning, 12.);
            }
        });
        ui.add_space(7.);
        card(ui, c, |ui| {
            if head(ui, c, 2, "Wi-Fi", Some(self.wifi_enabled), None) {
                self.set_wifi_enabled(!self.wifi_enabled);
            }
            if self.wifi_enabled {
                choose(ui, c, &mut self.wifi_sae, ["WPA2 개인용", "WPA3 개인용"]);
                edit(
                    ui,
                    &mut self.wifi_ssid,
                    "네트워크 이름 (SSID)",
                    false,
                    ui.available_width(),
                    c,
                );
                reveal(
                    ui,
                    &mut self.wifi_password,
                    &mut self.reveal_wifi_password,
                    "Wi-Fi 비밀번호 8~63자",
                    c,
                );
                text(ui, "Wi-Fi 비밀번호가 설치 이미지에 저장됩니다.", c.sub, 12.);
            } else {
                text(
                    ui,
                    "첫 부팅부터 지정한 무선 네트워크에 연결합니다.",
                    c.sub,
                    13.,
                );
            }
        });
        ui.add_space(7.);
        card(ui, c, |ui| {
            if head(ui, c, 3, "SSH 원격 접속", Some(self.ssh_enabled), None) {
                self.set_ssh_enabled(!self.ssh_enabled);
            }
            if self.ssh_enabled {
                choose(
                    ui,
                    c,
                    &mut self.ssh_auth_public_key,
                    ["Ubuntu 비밀번호", "공개키 전용"],
                );
                if self.ssh_auth_public_key {
                    edit(
                        ui,
                        &mut self.ssh_public_key,
                        "OpenSSH 공개키 한 줄 붙여넣기",
                        false,
                        ui.available_width(),
                        c,
                    );
                    text(
                        ui,
                        "Ed25519, RSA 2048비트 이상 또는 ECDSA 공개키만 등록합니다.",
                        c.sub,
                        12.,
                    );
                    text(
                        ui,
                        &format!("{} 계정에 공개키로 로그인합니다.", self.username),
                        c.sub,
                        12.,
                    );
                } else {
                    text(
                        ui,
                        &format!("{} 계정의 초기 비밀번호로 로그인합니다.", self.username),
                        c.sub,
                        13.,
                    );
                }
                text(
                    ui,
                    "첫 부팅부터 22번 포트로 접속합니다. 신뢰하는 네트워크에서만 켜세요.",
                    c.sub,
                    12.,
                );
            } else {
                text(
                    ui,
                    &format!(
                        "SSH 기본 포함 · 켜면 {}@{}로 접속합니다.",
                        self.username, self.hostname
                    ),
                    c.sub,
                    13.,
                );
            }
        });
        if !self.wifi_enabled && !self.ssh_enabled {
            ui.add_space(9.);
            Frame::new()
                .fill(c.tint)
                .corner_radius(10)
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(R::new("오프라인 설치").strong().color(c.accent));
                    text(
                        ui,
                        "기본 Ubuntu Base 구성으로 설치합니다. SSH 접속은 꺼져 있습니다.",
                        c.sub,
                        13.,
                    );
                    ui.add_space(7.);
                    text(
                        ui,
                        "지원 기기    FW462  ·  1.607.1  ·  UFS 32 GB",
                        c.sub,
                        12.,
                    );
                });
        } else if !self.optional_fields_valid() {
            ui.add_space(3.);
            text(ui, self.optional_hint().0, c.warning, 12.);
        }
    }
    fn task(&mut self, ui: &mut Ui, c: Theme) {
        card(ui, c, |ui| {
            let stage = self.stage.unwrap_or(0);
            ui.horizontal(|ui| {
                ui.label(R::new(&self.stage_label).size(18.).strong().color(c.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    text(ui, &self.percent_label, c.accent, 17.)
                });
            });
            if self.stage_indeterminate {
                ui.spinner();
            } else {
                ui.add(
                    egui::ProgressBar::new(self.stage_fraction)
                        .fill(c.accent)
                        .desired_height(9.),
                );
            }
            text(ui, &self.stage_details(stage), c.sub, 14.);
            ui.add_space(8.);
            for (i, name) in self.step_names().iter().enumerate() {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(24., 24.), Sense::hover());
                    let tone = if i < stage {
                        c.green
                    } else if i == stage {
                        c.accent
                    } else {
                        c.sub
                    };
                    ui.painter().circle_filled(
                        r.center(),
                        11.,
                        if i == stage { c.tint } else { c.low },
                    );
                    ui.painter().text(
                        r.center(),
                        egui::Align2::CENTER_CENTER,
                        (i + 1).to_string(),
                        FontId::proportional(13.),
                        tone,
                    );
                    text(ui, name, tone, 14.);
                    if i < stage {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            text(ui, "완료", c.green, 12.)
                        });
                    }
                });
            }
            ui.separator();
            text(ui, &self.job_folder, c.sub, 12.);
        });
    }
    fn connection_status(&self, ui: &mut Ui, c: Theme) {
        let connected = self.target.is_some();
        let multiple = self.target_count > 1;
        let (caption, tone) = if connected {
            ("9008 연결됨", c.green)
        } else if multiple {
            ("9008 기기 여러 대", c.warning)
        } else {
            ("9008 연결 대기", c.sub)
        };
        let painter = ui.painter().clone();
        let label = painter.layout_no_wrap(caption.into(), FontId::proportional(14.), c.ink);
        let port = self
            .target
            .as_ref()
            .map(|s| painter.layout_no_wrap(s.clone(), FontId::proportional(14.), c.sub));
        let gap = 12.;
        let span =
            20. + 8. + label.size().x + port.as_ref().map_or(0., |g| gap * 2. + 1. + g.size().x);
        let (row, _) = ui.allocate_exact_size(vec2(span, 30.), Sense::hover());
        let center = pos2(row.left() + 10., row.center().y);
        if connected || multiple {
            painter.circle_filled(center, 9., tone);
            let glyph = if ui.visuals().dark_mode {
                c.canvas
            } else {
                C::WHITE
            };
            let stroke = Stroke::new(1.9_f32, glyph);
            if connected {
                painter.add(egui::Shape::line(
                    vec![
                        center + vec2(-4., 0.),
                        center + vec2(-1., 3.),
                        center + vec2(4.5, -3.),
                    ],
                    stroke,
                ));
            } else {
                painter.line_segment([center + vec2(0., -5.), center + vec2(0., 1.)], stroke);
                painter.circle_filled(center + vec2(0., 4.), 1., glyph);
            }
        } else {
            painter.circle_stroke(center, 8., Stroke::new(1.5_f32, tone));
            painter.add(egui::Shape::line(
                vec![center + vec2(0., -5.), center, center + vec2(3., 2.)],
                Stroke::new(1.5_f32, tone),
            ));
        }
        painter.galley(
            pos2(row.left() + 28., center.y - label.size().y * 0.5),
            label,
            c.ink,
        );
        if let Some(g) = port {
            let left = row.right() - g.size().x;
            painter.vline(
                left - gap,
                center.y - 7.0..=center.y + 7.0,
                Stroke::new(1.0_f32, c.sub.gamma_multiply(0.5)),
            );
            painter.galley(pos2(left, center.y - g.size().y * 0.5), g, c.sub);
        }
    }
    pub(super) fn surface(&mut self, ctx: &egui::Context) {
        let c = colors(ctx.theme() == egui::Theme::Dark);
        egui::TopBottomPanel::bottom("action")
            .frame(
                Frame::new()
                    .fill(c.panel)
                    .inner_margin(egui::Margin::symmetric(24, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 200.).max(260.));
                        if self.busy {
                            text(ui, "작업 중에는 전원과 USB 연결을 유지하세요.", c.ink, 14.);
                            text(ui, "작업이 끝날 때까지 케이블을 뽑거나 설치기를 종료하지 마세요.", c.sub, 12.);
                        } else if self.error.is_some() {
                            text(
                                ui,
                                "작업이 중단됐습니다. 전원을 유지하세요.",
                                c.warning,
                                14.,
                            );
                        } else if self.target.is_none() {
                            text(ui, "9008 기기 한 대를 연결하세요.", c.ink, 14.);
                            text(ui, "마이크로 USB 데이터 케이블을 사용하세요.", c.sub, 12.);
                        } else if self.mode == Mode::Restore {
                            text(ui, "Android 복원 전 검증을 진행합니다.", c.ink, 14.);
                            text(
                                ui,
                                "최종 확인창에서 ‘복원’을 입력해야 기록이 시작됩니다.",
                                c.sub,
                                12.,
                            );
                        } else {
                            text(
                                ui,
                                if cfg!(feature = "standalone") {
                                    "공식 원본을 받은 뒤 백업을 검증합니다."
                                } else {
                                    "먼저 백업을 검증합니다."
                                },
                                c.ink,
                                14.,
                            );
                            text(
                                ui,
                                "승인 후 UFS가 초기화됩니다. 기록 중 전원·USB를 끊거나 취소하지 마세요.",
                                c.sub,
                                12.,
                            );
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.busy {
                            "작업 중"
                        } else if self.mode == Mode::Restore {
                            "Android 복원 시작"
                        } else {
                            "백업 및 설치 준비"
                        };
                        let ok = self.can_start() && self.finished.is_none();
                        let button =
                            egui::Button::new(R::new(label).strong().size(14.).color(if ok {
                                c.on
                            } else {
                                c.sub
                            }))
                            .fill(if ok { c.accent } else { c.low })
                            .stroke(Stroke::NONE)
                            .corner_radius(7)
                            .min_size(vec2(175., 40.));
                        if ui.add_enabled(ok, button).clicked() {
                            self.begin();
                        }
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(Frame::new().fill(c.canvas))
            .show(ctx, |ui| {
                gradient(ui, ui.max_rect(), c.top, c.canvas);
                Frame::new()
                    .inner_margin(egui::Margin::symmetric(
                        24,
                        if ctx.screen_rect().height() < 690. {
                            10
                        } else {
                            18
                        },
                    ))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(46., 46.), Sense::hover());
                            mark(ui, r);
                            ui.add_space(4.);
                            ui.vertical(|ui| {
                                ui.set_width(375.);
                                ui.spacing_mut().item_spacing.y = 1.;
                                ui.label(
                                    R::new("SM6225 Installer").size(23.).strong().color(c.ink),
                                );
                                text(
                                    ui,
                                    if cfg!(feature = "standalone") {
                                        "Ubuntu Base 26.04.1 LTS    ·    ARM64"
                                    } else {
                                        "Ubuntu Server 26.04.1 LTS    ·    ARM64 Minimal"
                                    },
                                    c.sub,
                                    13.,
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                self.connection_status(ui, c);
                            });
                        });
                        ui.add_space(7.);
                        ui.horizontal(|ui| {
                            for (mode, label) in [
                                (Mode::Install, "Ubuntu 설치"),
                                (Mode::Restore, "Android 복원"),
                            ] {
                                let selected = self.mode == mode;
                                let button =
                                    egui::Button::new(R::new(label).strong().color(if selected {
                                        c.on
                                    } else {
                                        c.ink
                                    }))
                                    .fill(if selected { c.accent } else { c.panel })
                                    .stroke(Stroke::new(1.0_f32, c.border))
                                    .corner_radius(7)
                                    .min_size(vec2(150., 34.));
                                if ui.add_enabled(!self.busy, button).clicked() {
                                    self.change_mode(mode);
                                }
                            }
                            if self.busy {
                                text(ui, "작업 중에는 모드를 바꿀 수 없습니다.", c.sub, 12.);
                            }
                        });
                        ui.add_space(if ctx.screen_rect().height() < 690. {
                            3.
                        } else {
                            11.
                        });
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if let Some(error) = &self.error {
                                    text(ui, error, c.warning, 14.);
                                    text(ui, &self.job_folder, c.sub, 12.);
                                }
                                if self.busy {
                                    self.task(ui, c);
                                } else {
                                    ui.spacing_mut().item_spacing.x = 16.;
                                    ui.columns(2, |cols| {
                                        cols[0].label(
                                            R::new(if self.mode == Mode::Restore {
                                                "복원 설정"
                                            } else {
                                                "설치 설정"
                                            })
                                            .strong()
                                            .size(17.)
                                            .color(c.ink),
                                        );
                                        cols[1].label(
                                            R::new(if self.mode == Mode::Restore {
                                                "복원 안내"
                                            } else {
                                                "연결 옵션"
                                            })
                                            .strong()
                                            .size(17.)
                                            .color(c.ink),
                                        );
                                        cols[0].add_space(4.);
                                        cols[1].add_space(4.);
                                        self.paths(&mut cols[0], c);
                                        if self.mode == Mode::Install {
                                            self.options(&mut cols[1], c);
                                        } else {
                                            self.restore_info(&mut cols[1], c);
                                        }
                                    });
                                }
                            });
                    });
            });
    }
}
