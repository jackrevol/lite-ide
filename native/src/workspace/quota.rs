use super::*;
use crate::codex::quota::{Quota, countdown, date};
use crate::usage;
use e::{Align2, FontId, Rect, Sense};

fn row(ui: &mut Ui, left: &str, right: &str, color: C, click: bool) -> e::Response {
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), if click { 22. } else { 16. }),
        if click {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if click && resp.hovered() {
        ui.painter().rect_filled(rect, 4, chrome::selected(ui));
    }
    let mut end = rect.right_center();
    if click {
        chrome::draw(
            ui,
            end - vec2(6., 0.),
            Icon::Right,
            ui.visuals().weak_text_color(),
        );
        end.x -= 16.;
    }
    let right = ui.painter().text(
        end,
        Align2::RIGHT_CENTER,
        right,
        FontId::proportional(10.5),
        color,
    );
    let mut name = rect;
    name.max.x = right.left() - 4.;
    chrome::text(ui, name, left, 11., ui.visuals().weak_text_color());
    resp
}

fn detail(ui: &mut Ui, line: &str) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 16.), Sense::hover());
    chrome::text(ui, r, line, 10., ui.visuals().weak_text_color());
    resp.on_hover_text(line);
}

fn limits(ui: &mut Ui, quota: &Quota, expanded: bool) {
    let now = chrono::Local::now().timestamp();
    let fg = ui.visuals().text_color();
    if quota.buckets.is_empty() {
        detail(ui, "이 계정은 한도 정보를 제공하지 않습니다.");
    }
    for (i, bucket) in quota.buckets.iter().enumerate() {
        if i > 0 {
            ui.add_space(10.);
        }
        if !bucket.name.is_empty() {
            detail(ui, &bucket.name);
            ui.add_space(6.);
        }
        for (index, item) in bucket.windows.iter().enumerate() {
            if index > 0 {
                ui.add_space(8.);
            }
            let low = item.remaining <= 10.;
            let orange = C::from_rgb(207, 148, 107);
            let n = (item.remaining * 10.).round() / 10.;
            let hint = countdown(item.reset, now);
            row(
                ui,
                &item.label,
                &format!("{n}% 남음"),
                if low { orange } else { fg },
                false,
            )
            .on_hover_text(&hint);
            ui.add_space(4.);
            let (track, hover) =
                ui.allocate_exact_size(vec2(ui.available_width(), 4.), Sense::hover());
            ui.painter().rect_filled(track, 2, chrome::selected(ui));
            let fill = Rect::from_min_size(
                track.min,
                vec2(track.width() * item.remaining as f32 / 100., 4.),
            );
            ui.painter().rect_filled(
                fill,
                2,
                if low {
                    orange
                } else {
                    C::from_rgb(129, 150, 196)
                },
            );
            hover.on_hover_text(&hint);
            if expanded {
                ui.add_space(4.);
                detail(ui, &hint);
                if let Some(t) = item.reset {
                    detail(ui, &date(t));
                }
            }
        }
    }
    ui.add_space(8.);
    ui.painter()
        .hline(ui.max_rect().x_range(), ui.cursor().top(), chrome::rule(ui));
    ui.add_space(6.);
    let mut credits = quota
        .credits
        .map_or_else(|| "정보 미제공".to_string(), |n| format!("{n}개"));
    let has_credit = quota.credits.unwrap_or_default() > 0;
    let mut period = "사용 기간 정보 미제공".to_owned();
    if has_credit {
        credits.push_str(" · ");
        if let Some(c) = &quota.nearest {
            let expiry = c
                .expires
                .and_then(|v| chrono::DateTime::from_timestamp(v, 0))
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%-m/%-d 만료")
                        .to_string()
                });
            credits.push_str(expiry.as_deref().unwrap_or("만료 없음"));
            period = format!(
                "{} ~ {}",
                c.granted
                    .map(date)
                    .unwrap_or_else(|| "시작일 미제공".into()),
                c.expires.map(date).unwrap_or_else(|| "만료 없음".into())
            );
        } else {
            credits.push_str("만료 정보 미제공");
        }
    }
    let resp = row(ui, "남은 초기화권", &credits, fg, false);
    if has_credit {
        resp.on_hover_text(format!(
            "{} {}",
            quota.nearest.as_ref().map_or("", |c| c.title.as_str()),
            period
        ));
        if expanded {
            ui.add_space(4.);
            detail(ui, "가장 가까운 사용 기간");
            detail(ui, &period);
        }
    }
}

impl Workspace {
    pub(super) fn quota(&mut self, ui: &mut Ui) {
        let report = &self.monitor.report;
        let quota = &report.quota;
        let error = if !self.monitor.error.is_empty() {
            &self.monitor.error
        } else {
            &report.error
        };
        let mut refresh = false;
        let mut usage = false;
        ui.painter()
            .hline(ui.max_rect().x_range(), ui.cursor().top(), chrome::rule(ui));
        Frame::new()
            .inner_margin(e::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.spacing_mut().scroll = e::style::ScrollStyle::solid();
                e::ScrollArea::vertical()
                    .id_salt("quota")
                    .max_height(ui.ctx().content_rect().height() * 0.4 - 16.)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let (r, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
                        let toggle = ui
                            .interact(
                                Rect::from_min_size(r.min, vec2(91., 22.)),
                                ui.id().with("details"),
                                Sense::click(),
                            )
                            .on_hover_text("사용량 상세 정보");
                        if toggle.clicked() {
                            self.quota_open ^= true;
                        }
                        let fg = ui.visuals().text_color();
                        let weak = ui.visuals().weak_text_color();
                        chrome::draw(
                            ui,
                            r.left_center() + vec2(6., 0.),
                            if self.quota_open {
                                Icon::Down
                            } else {
                                Icon::Right
                            },
                            weak,
                        );
                        let title = ui.painter().text(
                            r.left_center() + vec2(16., 0.),
                            Align2::LEFT_CENTER,
                            "Codex 사용량",
                            FontId::proportional(11.5),
                            fg,
                        );
                        let mut plan = r;
                        plan.min.x = title.right() + 6.;
                        plan.max.x -= 24.;
                        chrome::text(ui, plan, &quota.plan, 10., weak);
                        let button = Rect::from_center_size(
                            r.right_center() - vec2(11., 0.),
                            vec2(22., 22.),
                        );
                        let resp =
                            ui.interact(button, ui.id().with("refresh-usage"), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(button, 4, chrome::selected(ui));
                        }
                        chrome::draw(ui, button.center(), Icon::Refresh, weak);
                        refresh = resp.clicked();
                        let mut hint = quota
                            .checked
                            .map(|t| t.format("마지막 조회 %H:%M:%S").to_string())
                            .unwrap_or_else(|| "사용량 새로고침".into());
                        if !error.is_empty() {
                            hint += &format!("\n최근 조회 실패 · {error}");
                        }
                        resp.on_hover_text(hint);
                        ui.add_space(6.);
                        if quota.checked.is_some() {
                            limits(ui, quota, self.quota_open);
                        } else if !error.is_empty() {
                            detail(ui, "한도를 불러오지 못했습니다.");
                        } else {
                            detail(ui, "사용량 불러오는 중…");
                        }
                        ui.add_space(2.);
                        let amount = self
                            .tools
                            .history
                            .as_ref()
                            .map(|h| h.periods[0].total.estimate())
                            .unwrap_or_else(|| {
                                if self.tools.history_error {
                                    "조회 실패".into()
                                } else {
                                    "—".into()
                                }
                            });
                        usage = row(ui, "이번 달 API 환산", &amount, fg, true)
                            .on_hover_text("Codex 사용 가치 상세")
                            .clicked();
                    });
            });
        if usage {
            self.open_page(tools::Page::Usage, ui.ctx());
        }
        if refresh {
            self.monitor.refresh();
            self.tools.refresh_history(ui.ctx());
            ui.ctx().request_repaint();
        }
    }
}

pub(super) fn history_view(ui: &mut Ui, tools: &mut tools::Tools) {
    ui.label(muted(
        "이 기기의 Codex 기록 · API 표준 단가 (2026-11-30, 짧은 컨텍스트)",
    ));
    if tools.history_error {
        ui.label(muted(
            "일부 기록을 읽지 못했습니다. 사용량을 새로고침해 주세요.",
        ));
    }
    let Some(history) = &tools.history else {
        ui.label(muted("사용 기록을 불러오는 중입니다…"));
        return;
    };
    ui.horizontal(|ui| {
        ui.label("기간");
        e::ComboBox::from_id_salt("history-period")
            .selected_text(history.periods[tools.period].label)
            .show_ui(ui, |ui| {
                for (i, p) in history.periods.iter().enumerate() {
                    ui.selectable_value(&mut tools.period, i, p.label);
                }
            });
        let p = &history.periods[tools.period];
        ui.with_layout(e::Layout::right_to_left(e::Align::Center), |ui| {
            ui.label(muted(format!("{} ~ {}", p.from, p.through)))
        });
    });
    let period = &history.periods[tools.period];
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.columns(2, |cols| {
                cols[0].label(muted("추정 사용 가치"));
                cols[0].heading(period.total.estimate());
                cols[1].label(muted("총 토큰"));
                cols[1].heading(usage::number(period.total.tokens));
            });
        });
    if period.total.missing > 0 {
        ui.label(muted(format!(
            "{}토큰은 단가를 확인할 수 없어 금액 합계에서 제외했습니다.",
            usage::number(period.total.missing)
        )));
    }
    e::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() * 0.82 - 238.).max(70.))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let mut entry = |day: String, tokens: String, usd: String| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 29.), Sense::hover());
                let fg = if day == "날짜" {
                    ui.visuals().weak_text_color()
                } else {
                    ui.visuals().text_color()
                };
                let font = FontId::proportional(11.5);
                ui.painter().text(
                    rect.left_center(),
                    Align2::LEFT_CENTER,
                    day,
                    font.clone(),
                    fg,
                );
                ui.painter().text(
                    rect.left_center() + vec2(rect.width() * 0.59, 0.),
                    Align2::RIGHT_CENTER,
                    tokens,
                    font.clone(),
                    fg,
                );
                ui.painter().text(
                    rect.right_center() - vec2(5., 0.),
                    Align2::RIGHT_CENTER,
                    usd,
                    font,
                    fg,
                );
                ui.painter()
                    .hline(rect.x_range(), rect.bottom(), chrome::rule(ui));
            };
            entry("날짜".into(), "토큰".into(), "추정 가치".into());
            for (day, a) in history.days.range(period.from..=period.through).rev() {
                entry(day.to_string(), usage::number(a.tokens), a.estimate());
            }
            if period.total.tokens == 0 {
                ui.label(muted("선택한 기간에 기록된 사용량이 없습니다."));
            }
        });
}
