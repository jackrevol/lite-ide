use super::*;
#[derive(Default)]
pub(super) struct Diagram {
    pub graph: git::graph::Graph,
    pub search: String,
    pub selected: String,
    pub zoom: f32,
    pub track: bool,
    pub locate: bool,
}
impl Diagram {
    pub fn draw(&mut self, ui: &mut Ui) {
        if self.graph.nodes.is_empty() {
            ui.label("표시할 커밋이 없습니다.");
            return;
        }
        if self.zoom <= 0. {
            self.zoom = 1.;
            self.track = true;
        }
        let height = ui.ctx().content_rect().height() * 0.62;
        let width = ui.available_width();
        let gap = 24.;
        let x = (self.graph.lanes as f32 + 1.) * gap;
        let rows = self
            .graph
            .nodes
            .iter()
            .map(|n| n.labels.len().max(1))
            .sum::<usize>() as f32;
        let total = rows * 34. + 16.;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                e::TextEdit::singleline(&mut self.search)
                    .desired_width(170.)
                    .hint_text("브랜치 또는 작업"),
            );
            if ui.button("위치 이동").clicked() {
                self.locate = true;
            }
            ui.checkbox(&mut self.track, "자동 추적");
            if ui.button("−").clicked() {
                self.zoom = (self.zoom / 1.25).max(0.02);
            }
            if ui.button("+").clicked() {
                self.zoom = (self.zoom * 1.25).min(3.);
            }
            if ui.button("전체 맞춤").clicked() {
                self.zoom = (height / total).min(width / (x + 360.)).min(1.);
            }
            if ui.button("100%").clicked() {
                self.zoom = 1.;
            }
        });
        let query = self.search.to_lowercase();
        let z = self.zoom;
        let mut y = 8.;
        let points = self
            .graph
            .nodes
            .iter()
            .map(|node| {
                let point = vec2((1. + node.lane as f32) * gap, y + 17.);
                y += node.labels.len().max(1) as f32 * 34.;
                point * z
            })
            .collect::<Vec<_>>();
        let locate = self.locate;
        self.locate = false;
        e::ScrollArea::both().max_height(height).show(ui, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(vec2((x + 365.) * z, total * z), e::Sense::hover());
            let painter = ui.painter_at(rect);
            let mut located = false;
            for (idx, node) in self.graph.nodes.iter().enumerate() {
                let p = rect.min + points[idx];
                let colors = [MINT, C::LIGHT_BLUE, C::from_rgb(222, 158, 246), C::GOLD];
                let color = colors[node.lane % colors.len()];
                for &parent in &node.parents {
                    let to = rect.min + points[parent];
                    let mid = e::pos2(p.x, to.y - (17. * z).min((to.y - p.y) * 0.5));
                    painter.line_segment([p, mid], (1.6, color));
                    painter.line_segment([mid, to], (1.6, color));
                }
                painter.circle_filled(p, 4. * z, color);
                for (j, name) in node.labels.iter().enumerate() {
                    let target = rect.min + vec2(x + 12., (points[idx].y / z) + 34. * j as f32) * z;
                    let button =
                        e::Rect::from_min_size(target - vec2(0., 13. * z), vec2(330., 26.) * z);
                    let response = ui.interact(button, ui.id().with((idx, j)), e::Sense::click());
                    let matched = !query.is_empty() && name.to_lowercase().contains(&query);
                    if locate && !located && (matched || query.is_empty() && *name == self.selected)
                    {
                        response.scroll_to_me(Some(e::Align::Center));
                        located = true;
                    }
                    if response.clicked() {
                        self.selected = name.clone();
                    }
                    if *name == self.selected || matched || response.hovered() {
                        painter.line_segment([p, target], (1., color));
                    }
                    let fill = if *name == self.selected || matched {
                        C::from_rgb(36, 99, 87)
                    } else {
                        SOFT
                    };
                    painter.rect_filled(
                        button,
                        if name.starts_with("원격") { 12 } else { 3 },
                        fill,
                    );
                    painter
                        .with_clip_rect(button.intersect(ui.clip_rect()))
                        .text(
                            target + vec2(8. * z, 0.),
                            e::Align2::LEFT_CENTER,
                            name,
                            e::FontId::proportional((14. * z).max(1.)),
                            C::WHITE,
                        );
                    response.on_hover_text(name);
                }
            }
        });
    }
}
