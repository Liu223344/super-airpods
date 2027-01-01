use super::*;
use crate::volume::{Change, Hour, LIMITS, change};

fn duration(seconds: u32) -> String {
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

fn button(key: &'static str, title: &str, color: Color, action: fn(&mut State)) -> El {
    row()
        .key(key)
        .w_full()
        .min_h(44.)
        .px(16.)
        .center_y()
        .role("button")
        .label(title)
        .on_press(action)
        .hover_fill(color.alpha(0.08))
        .child(label(title, 14., 560., color).wrap())
}

fn history(s: &State, p: &Pal) -> El {
    let v = &s.volume;
    let today = wair_win::heart_window::local_stamp().0;
    let hours = v.days.get(&today).copied().unwrap_or_default();
    let summary = Hour::day(&hours);
    let live = v.current.map_or_else(|| t("volume.silent"), |db| format!("{db:.1} dBFS"));
    let tint = if v.current.is_some_and(|db| db >= v.limit as f32) { ui::amber() } else { blue() };
    let mut card = col().w_full().px(16.).py(14.).gap(10.).child(
        row()
            .w_full()
            .center_y()
            .child(label(&t("volume.now"), 14., 560., p.ink).grow(1.))
            .child(label(&live, 16., 650., tint)),
    );
    if summary.seconds > 0 {
        let mut plot = row().h(68.).w_full().items_end().gap(3.);
        for h in hours {
            let height = h.peak.map_or(2., |db| 4. + (db + 60.).clamp(0., 60.) * 64. / 60.);
            let color = if h.high > 0 {
                ui::amber()
            } else if h.seconds > 0 {
                blue()
            } else {
                p.subtle
            };
            plot = plot.child(el().grow(1.).flex_basis(0.).h(height).radius(3.).fill(color));
        }
        let mut axis = row().w_full();
        for hour in ["00", "06", "12", "18"] {
            axis = axis.child(label(hour, 11., 500., p.ink.alpha(0.55)).grow(1.).flex_basis(0.));
        }
        card = card
            .child(label(&t("volume.chart"), 12., 500., p.ink.alpha(0.6)).wrap())
            .child(col().gap(4.).w_full().child(plot).child(axis));
    }
    let mut stats = row().w_full().gap(6.);
    for (title, value) in [
        ("volume.mean", if summary.seconds > 0 { format!("{:.1}", summary.average()) } else { "—".into() }),
        ("volume.peak", summary.peak.map_or_else(|| "—".into(), |db| format!("{db:.1}"))),
        ("volume.high", duration(summary.high)),
    ] {
        stats = stats.child(
            col()
                .grow(1.)
                .flex_basis(0.)
                .gap(4.)
                .child(label(&t(title), 11.5, 500., p.ink.alpha(0.62)).wrap())
                .child(label(&value, 15., 620., p.ink)),
        );
    }
    card = card.child(stats).child(label(&t("volume.note"), 12., 450., p.ink.alpha(0.64)).wrap());
    if v.save_error {
        card = card.child(label(&t("volume.saveError"), 13., 500., ui::amber()).wrap());
    }
    card
}

pub(super) fn panel(s: &State, p: &Pal) -> El {
    let v = &s.volume;
    let mut rows = Vec::new();
    if s.open_settings.contains("volume") {
        rows.push(history(s, p));
        rows.push(switch_row("volume-alert", &t("volume.alert"), Some(&t("volume.alertDesc")), v.alerts, |s| {
            change(Change::Alerts(!s.volume.alerts))
        }));
        rows.push(choice_row(
            "volume-threshold",
            &t("volume.limit"),
            &t("volume.limitDesc"),
            &LIMITS.map(|n| n.to_string()),
            LIMITS.iter().position(|n| *n == v.limit),
            |_, i| change(Change::Limit(LIMITS[i])),
        ));
        rows.push(switch_row("volume-record", &t("volume.record"), Some(&t("volume.recordDesc")), v.record, |s| {
            change(Change::Record(!s.volume.record))
        }));
        if !v.days.is_empty() {
            let mut list =
                col().w_full().px(16.).py(12.).gap(9.).child(label(&t("volume.past"), 13., 550., p.ink.alpha(0.68)).wrap());
            for (date, hours) in v.days.iter().rev() {
                let day = Hour::day(hours);
                list = list.child(
                    row()
                        .w_full()
                        .gap(8.)
                        .child(label(&format!("{:02}/{:02}", date / 100 % 100, date % 100), 13., 550., p.ink).grow(1.))
                        .child(label(&format!("{:.1} dBFS", day.peak.unwrap_or_default()), 13., 560., blue()))
                        .child(label(&duration(day.seconds), 13., 500., p.ink))
                        .child(label(&duration(day.high), 13., 500., ui::amber())),
                );
            }
            rows.push(list);
        }
        let mut apple =
            col().w_full().px(16.).py(12.).gap(7.).child(texts(&t("volume.apple"), Some(&t("volume.appleDesc"))));
        for (date, e) in v.exposure.iter().rev() {
            apple = apple.child(
                row()
                    .w_full()
                    .gap(8.)
                    .child(
                        label(
                            &format!(
                                "{:02}/{:02} {:02}:{:02}",
                                date / 100 % 100,
                                date % 100,
                                e.time / 3600,
                                e.time / 60 % 60
                            ),
                            13.,
                            500.,
                            p.ink,
                        )
                        .grow(1.),
                    )
                    .child(label(&duration(e.duration), 13., 500., p.ink.alpha(0.65)))
                    .child(label(&format!("{:.1} dB(A)", e.db), 14., 600., blue())),
            );
        }
        if !v.import_status.is_empty() {
            apple = apple.child(label(&t(v.import_status), 12., 500., p.ink.alpha(0.72)).wrap());
        }
        rows.push(apple);
        rows.push(button("import-volume", &t("volume.import"), blue(), |_| change(Change::Import)));
        if !v.days.is_empty() || !v.exposure.is_empty() {
            if s.confirm_clear_volume {
                rows.push(button("clear-confirm", &t("volume.confirm"), ui::red(), |s| {
                    s.confirm_clear_volume = false;
                    change(Change::Clear);
                }));
                rows.push(button("clear-cancel", &t("volume.cancel"), blue(), |s| s.confirm_clear_volume = false));
            } else {
                rows.push(button("clear-volume", &t("volume.clear"), ui::red(), |s| s.confirm_clear_volume = true));
            }
        }
    }
    section(s, "volume", &t("volume.title"), &t("volume.subtitle"), &ui::HEADPHONES, rows, p)
}
