use pulse_ui::{Palette, egui::*, small};

pub struct Point {
    pub label: String,
    pub value: Option<f64>,
    pub extra: Option<f64>,
    pub hint: String,
}

/// Equal-width observations, not a continuous time axis. Missing values have a tick but no bar.
pub fn bars(ui: &mut Ui, t: Palette, points: &[Point], unit: &str) -> Option<usize> {
    if points.is_empty() {
        ui.label(small(t, "No observations in this range."));
        return None;
    }
    let top = points
        .iter()
        .filter_map(|p| p.value.map(|v| v + p.extra.unwrap_or(0.)))
        .fold(0.0, f64::max);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 162.), Sense::click());
    let draw = ui.painter_at(rect);
    let r = Rect::from_min_max(rect.min + vec2(2., 24.), rect.max - vec2(2., 25.));
    draw.text(
        rect.min,
        Align2::LEFT_TOP,
        format!("{top:.1} {unit}"),
        FontId::proportional(13.),
        t.sub,
    );
    draw.text(
        rect.right_top(),
        Align2::RIGHT_TOP,
        "Select a column for details",
        FontId::proportional(13.),
        t.sub,
    );
    for y in [r.top(), r.center().y, r.bottom()] {
        draw.hline(r.x_range(), y, Stroke::new(1_f32, t.line));
    }
    let step = r.width() / points.len() as f32;
    let hovered = response
        .hover_pos()
        .filter(|p| r.contains(*p))
        .map(|p| (((p.x - r.left()) / step) as usize).min(points.len() - 1));
    for (i, p) in points.iter().enumerate() {
        let x = r.left() + step * (i as f32 + 0.5);
        let width = (step * 0.74).clamp(1., 46.);
        if Some(i) == hovered {
            draw.rect_filled(
                Rect::from_center_size(pos2(x, r.center().y), vec2(step, r.height())),
                3,
                t.hover,
            );
        }
        let mut y = r.bottom();
        for (value, color) in [(p.value, t.series[0]), (p.extra, t.series[1])] {
            if let Some(v) = value.filter(|v| *v > 0.) {
                let h = r.height() * (v / top.max(f64::EPSILON)) as f32;
                y -= h;
                draw.rect_filled(
                    Rect::from_min_size(pos2(x - width / 2., y), vec2(width, h)),
                    2,
                    color,
                );
            }
        }
        if p.value.is_none() {
            draw.circle_filled(pos2(x, r.bottom()), 2.5, t.sub);
        }
    }
    draw.text(
        rect.left_bottom(),
        Align2::LEFT_BOTTOM,
        &points[0].label,
        FontId::proportional(13.),
        t.sub,
    );
    if points.len() > 1 {
        draw.text(
            rect.right_bottom(),
            Align2::RIGHT_BOTTOM,
            &points[points.len() - 1].label,
            FontId::proportional(13.),
            t.sub,
        );
    }
    if let Some(i) = hovered {
        let clicked = response.clicked();
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(&points[i].hint);
        if clicked {
            return Some(i);
        }
    }
    None
}
