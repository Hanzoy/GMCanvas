use super::divider;
use crate::{
    agents::balance::{Balance, Report},
    theme::{title_font, Palette},
};
use eframe::egui::{
    self, vec2, Align2, Color32, FontId, Id, Rect, Response, Sense, Ui, WidgetInfo, WidgetType,
};

fn money(balance: &Balance, value: f64) -> String {
    let symbol = match balance.currency.as_str() {
        "CNY" => "¥",
        "USD" => "$",
        other => other,
    };
    if value != 0.0 && value.abs() < 0.01 {
        if value.is_sign_negative() {
            format!(">−{symbol}0.01")
        } else {
            format!("<{symbol}0.01")
        }
    } else {
        format!("{symbol}{value:.2}")
    }
}

fn status(balance: &Balance, colors: Palette) -> (&'static str, Color32) {
    let low = match balance.total.filter(|total| *total > 0.0) {
        Some(total) => balance.remaining <= total * 0.2,
        None => match balance.currency.as_str() {
            "CNY" => balance.remaining <= 5.0,
            "USD" => balance.remaining <= 1.0,
            _ => false,
        },
    };
    let (name, color) = if balance.remaining <= 0.0 {
        ("余额耗尽", colors.destructive)
    } else if low {
        ("余额较低", colors.warning)
    } else {
        ("账户余额", colors.text.lerp_to_gamma(colors.muted, 0.20))
    };
    (
        if balance.key_limit {
            "密钥剩余额度"
        } else {
            name
        },
        color,
    )
}

fn primary(report: &Report) -> Option<&Balance> {
    let Report::Ready(wallets) = report else {
        return None;
    };
    wallets
        .iter()
        .find(|b| b.remaining > 0.0)
        .or_else(|| wallets.first())
}

pub(crate) fn balance_width(ui: &Ui, report: &Report) -> f32 {
    let Some(b) = primary(report) else {
        return 60.0;
    };
    let text = ui.painter().layout_no_wrap(
        money(b, b.remaining),
        title_font(ui, 14.0),
        ui.visuals().text_color(),
    );
    (text.size().x.ceil() + 12.0).clamp(60.0, 106.0)
}

pub(crate) fn balance_control(ui: &Ui, rect: Rect, id: Id, report: &Report, menu: bool) -> bool {
    if !ui.is_rect_visible(rect) || rect.width() < 1.0 {
        return false;
    }
    let colors = Palette::from_visuals(ui.visuals());
    let clickable = matches!(report, Report::Failed | Report::Ready(_));
    let mut response = ui.interact(rect, id, Sense::click());
    if clickable {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    colors.interaction(ui.painter(), &response, rect, 8, !clickable);
    let hint = match report {
        Report::Loading => "正在读取余额",
        Report::Unsupported => "此服务商未提供余额查询",
        Report::Failed => "查询失败，点击重试",
        Report::Ready(_) => "点击刷新",
    };
    let label = if let Some(b) = primary(report) {
        let (name, color) = status(b, colors);
        let text = money(b, b.remaining);
        let mut job =
            egui::text::LayoutJob::simple_singleline(text.clone(), title_font(ui, 14.0), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 10.0).max(1.0));
        let galley = ui.painter().layout_job(job);
        let start = rect.right_center() - vec2(galley.size().x + 5.0, galley.size().y * 0.5);
        ui.painter().galley(start, galley, color);
        format!("{name} {text}，{hint}")
    } else {
        if matches!(report, Report::Loading) {
            super::loading_ring(ui, rect, colors);
        } else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "—",
                FontId::proportional(14.0),
                colors.muted,
            );
        }
        format!("账户余额，{hint}")
    };
    response.widget_info(|| {
        WidgetInfo::labeled(
            if clickable {
                WidgetType::Button
            } else {
                WidgetType::Label
            },
            true,
            &label,
        )
    });
    if response.hovered() || response.has_focus() {
        details(ui, &response, report, hint, menu, colors);
    }
    clickable && response.clicked()
}

fn detail_row(ui: &mut Ui, label: &str, amount: &str, ink: Color32, heading: bool) {
    let colors = Palette::from_visuals(ui.visuals());
    let (font, label_ink, height) = if heading {
        (title_font(ui, 13.0), colors.text, 20.0)
    } else {
        (FontId::proportional(13.0), colors.secondary, 17.0)
    };
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
    let left = ui.painter().text(
        row.left_center(),
        Align2::LEFT_CENTER,
        label,
        font.clone(),
        label_ink,
    );
    let mut number = if heading { title_font(ui, 15.0) } else { font };
    let space = (row.right() - left.right() - 6.0).max(1.0);
    let width = ui
        .painter()
        .layout_no_wrap(amount.into(), number.clone(), ink)
        .size()
        .x;
    if width > space {
        number.size *= space / width;
    }
    ui.painter().text(
        row.right_center(),
        Align2::RIGHT_CENTER,
        amount,
        number,
        ink,
    );
}

fn details(ui: &Ui, response: &Response, report: &Report, hint: &str, menu: bool, colors: Palette) {
    let screen = ui.ctx().screen_rect();
    let rect = response.rect;
    let width = 194.0_f32.min(screen.width() - 16.0);
    let (pivot, anchor) = if menu && ui.max_rect().right() + width + 14.0 <= screen.right() {
        (
            Align2::LEFT_CENTER,
            egui::pos2(ui.max_rect().right() + 12.0, rect.center().y),
        )
    } else if !menu && rect.left() - width - 8.0 >= screen.left() {
        (Align2::RIGHT_CENTER, rect.left_center() - vec2(6.0, 0.0))
    } else if rect.center().y > screen.center().y {
        (Align2::RIGHT_BOTTOM, rect.right_top() - vec2(0.0, 6.0))
    } else {
        (Align2::RIGHT_TOP, rect.right_bottom() + vec2(0.0, 6.0))
    };
    egui::Area::new(response.id.with("balance_details"))
        .order(egui::Order::Tooltip)
        .pivot(pivot)
        .fixed_pos(anchor)
        .default_width(width)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(width - 26.0);
                    ui.spacing_mut().item_spacing.y = 5.0;
                    if let Report::Ready(wallets) = report {
                        for (index, b) in wallets.iter().enumerate() {
                            if index != 0 {
                                divider(ui);
                            }
                            let (name, ink) = status(b, colors);
                            detail_row(ui, name, &money(b, b.remaining), ink, true);
                            let mut first = true;
                            for (label, value) in [
                                ("充值余额", b.paid),
                                ("赠送余额", b.bonus),
                                ("已使用", b.used),
                                ("本密钥已用", b.key_spent),
                                ("总额度", b.total),
                            ] {
                                let Some(value) = value else { continue };
                                if first {
                                    divider(ui);
                                    first = false;
                                }
                                detail_row(ui, label, &money(b, value), colors.text, false);
                            }
                        }
                    } else {
                        detail_row(ui, "账户余额", "—", colors.muted, true);
                        divider(ui);
                        ui.label(egui::RichText::new(hint).size(12.0).color(colors.secondary));
                    }
                });
        });
}
