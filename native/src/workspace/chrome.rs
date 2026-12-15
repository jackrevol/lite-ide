use super::*;
use e::{Align, Align2, FontId, Pos2, Rect, Response, Sense, Stroke};

pub(super) const ACCENT: C = C::from_rgb(139, 161, 209);
pub(super) fn selected(ui: &Ui) -> C {
    if ui.visuals().dark_mode {
        SOFT
    } else {
        C::from_rgb(232, 232, 235)
    }
}
pub(super) fn surface(ui: &Ui) -> C {
    if ui.visuals().dark_mode {
        PANEL
    } else {
        C::from_rgb(244, 244, 245)
    }
}
pub(super) fn rule(ui: &Ui) -> Stroke {
    ui.visuals().widgets.noninteractive.bg_stroke
}
pub(super) fn bar<R>(ui: &mut Ui, height: f32, inner: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    let out = ui.allocate_ui_with_layout(
        vec2(width, height),
        e::Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(vec2(width, height));
            ui.spacing_mut().item_spacing.x = 4.;
            inner(ui)
        },
    );
    ui.painter().hline(
        out.response.rect.x_range(),
        out.response.rect.bottom() - 0.5,
        rule(ui),
    );
    out.inner
}
pub(super) fn text(ui: &Ui, rect: Rect, label: &str, size: f32, color: C) {
    if rect.width() <= 0. {
        return;
    }
    let mut job =
        e::text::LayoutJob::simple_singleline(label.to_owned(), FontId::proportional(size), color);
    job.wrap = e::text::TextWrapping::truncate_at_width(rect.width());
    let line = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() - vec2(0., line.size().y / 2.),
        line,
        color,
    );
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Add,
    More,
    CloseFinished,
    Bot,
    Folder,
    Branch,
    Graph,
    Up,
    Down,
    Right,
    Refresh,
    Search,
    Panel,
    Settings,
    Theme,
    Terminal,
    Code,
    Paperclip,
    Activity,
    File,
    Close,
    Check,
    Copy,
    Stop,
    History,
}
pub(super) fn draw(ui: &Ui, at: Pos2, icon: Icon, tint: C) {
    use Icon::*;
    let p = ui.painter();
    let stroke = Stroke::new(1.25_f32, tint);
    let point = |x: f32, y: f32| at + vec2(x - 8., y - 8.);
    let line = |v: &[(f32, f32)]| {
        p.add(e::Shape::line(
            v.iter().map(|(x, y)| point(*x, *y)).collect(),
            stroke,
        ));
    };
    let circle = |x, y, r| {
        p.circle_stroke(point(x, y), r, stroke);
    };
    let rect = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_min_size(point(x, y), vec2(w, h)),
            2,
            stroke,
            e::StrokeKind::Middle,
        );
    };
    match icon {
        Add => {
            line(&[(3., 8.), (13., 8.)]);
            line(&[(8., 3.), (8., 13.)]);
        }
        CloseFinished => {
            for y in [4., 8., 12.] {
                line(&[(2., y), (7., y)]);
            }
            line(&[(9., 7.), (14., 12.)]);
            line(&[(9., 12.), (14., 7.)]);
        }
        Bot => {
            rect(2., 5., 12., 9.);
            line(&[(5., 2.), (8., 2.), (8., 5.)]);
            for x in [6., 10.] {
                line(&[(x, 8.), (x, 10.)]);
            }
        }
        More => {
            for x in [3., 8., 13.] {
                p.circle_filled(point(x, 8.), 1., tint);
            }
        }
        Folder => {
            line(&[
                (2., 13.),
                (1., 4.),
                (2., 3.),
                (6., 3.),
                (8., 5.),
                (13., 5.),
                (14., 7.),
            ]);
            line(&[(2., 13.), (4., 7.), (15., 7.), (13., 13.), (2., 13.)]);
        }
        Branch => {
            circle(4., 12., 2.);
            circle(12., 4., 2.);
            line(&[(4., 10.), (4., 2.)]);
            line(&[(4., 10.), (6., 8.), (10., 8.), (12., 6.)]);
        }
        Graph => {
            circle(3., 4., 2.);
            circle(13., 4., 2.);
            circle(8., 12., 2.);
            line(&[(3., 6.), (3., 8.), (13., 8.), (13., 6.)]);
            line(&[(8., 8.), (8., 10.)]);
        }
        Up => line(&[(4., 10.), (8., 6.), (12., 10.)]),
        Down => line(&[(4., 6.), (8., 10.), (12., 6.)]),
        Right => line(&[(6., 4.), (10., 8.), (6., 12.)]),
        Refresh => {
            line(&[(14., 2.), (14., 6.), (10., 6.)]);
            line(&[(2., 14.), (2., 10.), (6., 10.)]);
            line(&[(2., 7.), (3., 4.), (6., 2.), (10., 2.), (14., 6.)]);
            line(&[(14., 9.), (13., 12.), (10., 14.), (6., 14.), (2., 10.)]);
        }
        Search => {
            circle(7., 7., 4.8);
            line(&[(10.5, 10.5), (14., 14.)]);
        }
        Panel => {
            rect(1.5, 2., 13., 12.);
            line(&[(10., 2.), (10., 14.)]);
        }
        Settings => {
            circle(8., 8., 2.3);
            circle(8., 8., 5.5);
            for i in 0..8 {
                let v = e::Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                p.line_segment([at + v * 5.5, at + v * 7.3], stroke);
            }
        }
        Theme => {
            circle(8., 8., 3.4);
            for i in 0..8 {
                let v = e::Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                p.line_segment([at + v * 5.6, at + v * 7.4], stroke);
            }
        }
        Terminal => {
            line(&[(2., 4.), (6., 8.), (2., 12.)]);
            line(&[(8., 12.), (14., 12.)]);
        }
        Code => {
            line(&[(5., 4.), (1., 8.), (5., 12.)]);
            line(&[(11., 4.), (15., 8.), (11., 12.)]);
            line(&[(9., 2.), (7., 14.)]);
        }
        Paperclip => line(&[
            (14., 7.),
            (7., 14.),
            (4., 14.),
            (2., 12.),
            (2., 9.),
            (10., 1.),
            (13., 1.),
            (14., 3.),
            (14., 5.),
            (7., 12.),
            (5., 12.),
            (5., 10.),
            (11., 4.),
        ]),
        Activity => line(&[
            (1., 8.),
            (4., 8.),
            (6., 2.),
            (10., 14.),
            (12., 8.),
            (15., 8.),
        ]),
        File => {
            line(&[
                (13., 8.),
                (13., 5.),
                (9., 1.),
                (3., 1.),
                (3., 15.),
                (8., 15.),
            ]);
            line(&[(9., 1.), (9., 5.), (13., 5.)]);
            line(&[(11., 9.), (9., 11.), (11., 13.)]);
            line(&[(13., 9.), (15., 11.), (13., 13.)]);
        }
        Close => {
            line(&[(4., 4.), (12., 12.)]);
            line(&[(4., 12.), (12., 4.)]);
        }
        Check => line(&[(2., 8.), (6., 12.), (14., 4.)]),
        Copy => {
            rect(6., 6., 8., 8.);
            line(&[(4., 11.), (2., 11.), (2., 2.), (11., 2.), (11., 4.)]);
        }
        Stop => rect(3., 3., 10., 10.),
        History => {
            circle(8., 8., 6.);
            line(&[(8., 4.), (8., 8.), (11., 10.)]);
        }
    }
}
pub(super) fn icon(ui: &mut Ui, glyph: Icon, hint: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(23., 24.), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 4, selected(ui));
    }
    draw(
        ui,
        r.center(),
        glyph,
        if resp.hovered() {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        },
    );
    resp.on_hover_text(hint)
        .on_hover_cursor(e::CursorIcon::PointingHand)
}
pub(super) fn compact(ui: &mut Ui) {
    ui.spacing_mut().item_spacing = vec2(4., 0.);
    ui.spacing_mut().interact_size.y = 24.;
    ui.spacing_mut().button_padding = vec2(6., 3.);
    ui.style_mut().visuals.button_frame = false;
}
pub(super) fn logo(ui: &mut Ui) {
    let key = e::Id::new("lite-ide-logo");
    let logo = ui
        .data(|d| d.get_temp::<e::TextureHandle>(key))
        .unwrap_or_else(|| {
            let bytes = include_bytes!("../../../src/renderer/public/favicon.png");
            let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .expect("앱 아이콘");
            let mut rgba = [0; 32 * 32 * 4];
            reader.next_frame(&mut rgba).expect("앱 아이콘 픽셀");
            let handle = ui.ctx().load_texture(
                "lite-ide",
                e::ColorImage::from_rgba_unmultiplied([32, 32], &rgba),
                e::TextureOptions::LINEAR,
            );
            ui.data_mut(|d| d.insert_temp(key, handle.clone()));
            handle
        });
    ui.image((logo.id(), vec2(25., 25.)));
}
// Draw inside the visible row so neither scrolling nor hover expansion clips its edges.
pub(super) fn highlight(ui: &Ui, rect: Rect, active: bool, hovered: bool) {
    if !active && !hovered {
        return;
    }
    let r = rect.intersect(ui.clip_rect()).shrink(0.5);
    if r.width() < 4. || r.height() < 4. {
        return;
    }
    ui.painter().rect_filled(
        r,
        4,
        if active {
            ui.visuals().selection.bg_fill
        } else {
            selected(ui)
        },
    );
    if hovered {
        ui.painter().rect_stroke(
            r,
            4,
            ui.visuals().widgets.inactive.bg_stroke,
            e::StrokeKind::Inside,
        );
    }
    if active {
        ui.painter().vline(
            r.left() + 1.5,
            r.shrink(3.).y_range(),
            Stroke::new(2_f32, ACCENT),
        );
    }
}

pub(super) fn repo_tab(
    ui: &mut Ui,
    label: &str,
    active: bool,
    count: Option<usize>,
    width: f32,
) -> Response {
    let color = if active {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let font = FontId::proportional(11.5);
    let count = count.map(|n| {
        ui.painter()
            .layout_no_wrap(n.to_string(), font.clone(), color)
    });
    let extra = count.as_ref().map_or(0., |n| n.size().x + 9.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 27.), Sense::click());
    highlight(ui, rect, false, response.hovered() || active);
    if active {
        ui.painter().hline(
            rect.shrink(3.).x_range(),
            rect.bottom() - 1.,
            Stroke::new(2_f32, ACCENT),
        );
    }
    let content = ui
        .painter()
        .layout_no_wrap(label.into(), font, color)
        .size()
        .x
        + extra;
    let mut body = rect.shrink2(vec2(((width - content) / 2.).max(5.), 0.));
    if let Some(n) = count {
        ui.painter().galley(
            body.right_center() - vec2(n.size().x, n.size().y / 2.),
            n,
            color,
        );
        body.max.x -= extra;
    }
    text(ui, body, label, 11.5, color);
    response.on_hover_cursor(e::CursorIcon::PointingHand)
}
pub(super) fn label_tab(ui: &mut Ui, label: &str, active: bool, enabled: bool) -> Response {
    let tint = if active {
        ui.visuals().text_color()
    } else if enabled {
        ui.visuals().weak_text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.55)
    };
    let b = e::Button::new(Text::new(label).size(11.5).color(tint))
        .frame(true)
        .stroke(Stroke::NONE)
        .fill(if active { selected(ui) } else { C::TRANSPARENT })
        .corner_radius(5);
    ui.add_enabled(enabled, b)
}
pub(super) fn tab(
    ui: &mut Ui,
    label: &str,
    glyph: Icon,
    active: bool,
    status: Option<Status>,
    closable: bool,
    limit: f32,
) -> (Response, Option<Response>) {
    let tint = if active {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(11.5), tint)
        .size()
        .x;
    let trailing = if matches!(glyph, Icon::File | Icon::Bot) {
        28.
    } else {
        13.
    };
    let reserved = trailing + if status.is_some() { 19. } else { 2. };
    let w = (width + 34. + reserved).clamp(73., limit);
    let (r, response) = ui.allocate_exact_size(vec2(w, 36.), Sense::click());
    let close = closable.then(|| {
        let rect = Rect::from_center_size(r.right_center() - vec2(14., 0.), vec2(18., 18.));
        ui.interact(rect, response.id.with("close"), Sense::click())
            .on_hover_cursor(e::CursorIcon::PointingHand)
            .on_hover_text(if matches!(glyph, Icon::File) {
                "변경 내용 닫기"
            } else {
                "탭 닫기"
            })
    });
    if response.hovered() || close.as_ref().is_some_and(|c| c.hovered()) {
        highlight(ui, r, false, true);
    } else if active {
        ui.painter().rect_filled(
            r,
            0,
            if ui.visuals().dark_mode {
                BASE
            } else {
                C::WHITE
            },
        );
    }
    if active {
        ui.painter()
            .hline(r.x_range(), r.top() + 1., (2., C::from_rgb(139, 154, 202)));
    }
    ui.painter().vline(r.right(), r.y_range(), rule(ui));
    draw(ui, r.left_center() + vec2(19., 0.), glyph, tint);
    let mut body = r;
    body.min.x += 33.;
    body.max.x -= reserved;
    if let Some(s) = status {
        indicator(ui, r.right_center() - vec2(trailing + 6., 0.), s);
    }
    text(ui, body, label, 11.5, tint);
    if let Some(x) = &close {
        if x.hovered() || x.has_focus() {
            ui.painter()
                .rect_filled(x.rect, 3, ui.visuals().widgets.hovered.bg_fill);
        }
        draw(
            ui,
            x.rect.center(),
            Icon::Close,
            if x.hovered() {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            },
        );
    }
    (response.on_hover_cursor(e::CursorIcon::PointingHand), close)
}
pub(super) fn badge(ui: &mut Ui, n: usize) {
    let width = (n.to_string().len() as f32 * 7. + 8.).max(19.);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.), Sense::hover());
    ui.painter().rect_filled(rect, 4, selected(ui));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        n.to_string(),
        FontId::proportional(11.),
        ui.visuals().weak_text_color(),
    );
}

pub(super) fn place_icon(ui: &mut Ui, glyph: Icon) {
    let (r, _) = ui.allocate_exact_size(vec2(18., 17.), Sense::hover());
    draw(ui, r.center(), glyph, ui.visuals().weak_text_color());
}
pub(super) fn primary(ui: &mut Ui, label: &str) -> Response {
    let fg = if ui.visuals().dark_mode {
        C::from_gray(29)
    } else {
        C::WHITE
    };
    ui.add(
        e::Button::new(Text::new(label).color(fg))
            .fill(ui.visuals().strong_text_color())
            .corner_radius(6),
    )
}

pub(super) fn actions(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 32.),
        e::Layout::right_to_left(Align::Center),
        content,
    );
}

pub(super) fn indicator(ui: &Ui, center: Pos2, status: Status) {
    let p = ui.painter();
    match status {
        Status::Running => draw(ui, center, Icon::Activity, C::from_rgb(108, 177, 123)),
        Status::Waiting => {
            let color = C::from_rgb(229, 189, 70);
            p.circle_stroke(center, 5., (1., color));
            p.text(
                center,
                Align2::CENTER_CENTER,
                "?",
                FontId::proportional(9.),
                color,
            );
        }
        Status::Disconnected => {
            let stroke = (1.25, ui.visuals().weak_text_color());
            let line = |a: f32, b: f32, c: f32, d: f32| {
                p.line_segment([center + vec2(a, b), center + vec2(c, d)], stroke);
            };
            line(-5., 5., -3., 3.);
            line(-5., 1., -1., 5.);
            line(-4., 2., -2., 0.);
            line(-2., 4., 0., 2.);
            line(5., -5., 3., -3.);
            line(1., -5., 5., -1.);
            line(2., -4., 0., -2.);
            line(4., -2., 2., 0.);
        }
        Status::Startup => {
            let color = if ui.visuals().dark_mode {
                C::from_rgb(186, 163, 240)
            } else {
                C::from_rgb(112, 73, 173)
            };
            p.line_segment(
                [center + vec2(-4., 4.), center + vec2(1., -1.)],
                (2., color),
            );
            p.circle_stroke(center + vec2(2., -2.), 2.6, (1.5, color));
        }
        _ => draw(ui, center, Icon::Check, C::from_rgb(117, 168, 236)),
    }
}
