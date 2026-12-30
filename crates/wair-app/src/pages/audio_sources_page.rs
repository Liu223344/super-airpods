//! The Audio transfer page: lists paired Bluetooth audio sources (iPhone, Android phones, iPad,
//! etc.) and lets the user open multiple `AudioPlaybackConnection` links at once so Windows mixes
//! their audio with local sound and plays it to AirPods.

use rune::{Align, El, TextStyle, col, row, text};

use crate::backend::{AudioSourceItem, AudioSourceStatus, AudioSourcesView};
use crate::i18n::t;
use crate::ui::{self, Pal, blue, label, surface};
use crate::{State, command};

use super::{group, launch, texts};

pub fn audio_sources(view: &AudioSourcesView, p: &Pal) -> Vec<El> {
    let mut out = vec![
        text(t("sources.note"))
            .key("sources-note")
            .font(TextStyle::new(13.0, 500.0))
            .color(ui::ink().alpha(0.6))
            .wrap()
            .px(6.0),
    ];

    let any_open = view.devices.iter().any(|d| d.status == AudioSourceStatus::Connected);
    let any_idle = view.devices.iter().any(|d| !matches!(d.status, AudioSourceStatus::Connected | AudioSourceStatus::Connecting));
    let loading = view.loading;

    let mut bar = row().key("sources-actions").w_full().gap(8.0).px(4.0);
    bar = bar.child(pill_button("sources-refresh", &t(if loading { "sources.refreshing" } else { "sources.refresh" }), !loading, |_: &mut State| {
        command(|c| c.refresh_audio_sources());
    }));
    if !view.devices.is_empty() {
        bar = bar
            .child(pill_button("sources-connect-all", &t("sources.connectAll"), any_idle, |_: &mut State| {
                command(|c| c.connect_all_audio_sources());
            }))
            .child(pill_button("sources-disconnect-all", &t("sources.disconnectAll"), any_open, |_: &mut State| {
                command(|c| c.disconnect_all_audio_sources());
            }));
    }
    out.push(bar);

    if view.error {
        out.push(
            surface(row().key("sources-error").w_full().padding(14.0).gap(10.0), 12.0, p)
                .child(text(t("sources.error")).font(TextStyle::new(13.0, 500.0)).color(p.label2).wrap().grow(1.0).min_w(0.0)),
        );
    }

    if view.devices.is_empty() {
        let msg = if loading { t("sources.refreshing") } else { t("sources.empty") };
        let mut empty = surface(col().key("sources-empty").w_full().padding(20.0).gap(12.0).items_center(), 12.0, p)
            .child(text(msg).font(TextStyle::new(13.0, 500.0)).color(ui::ink().alpha(0.6)).wrap().align(Align::Center));
        if !loading {
            empty = empty.child(pill_button("sources-bt-settings", &t("sources.openBluetooth"), true, |_: &mut State| {
                launch("ms-settings:bluetooth");
            }));
        }
        out.push(empty);
        return out;
    }

    let rows: Vec<El> = view.devices.iter().map(source_row).collect();
    out.extend(group("sources-list", Some("sources.devices"), rows, p));
    out
}

fn source_row(item: &AudioSourceItem) -> El {
    let status_key = match item.status {
        AudioSourceStatus::Disconnected => "sources.statusDisconnected",
        AudioSourceStatus::Connecting => "sources.statusConnecting",
        AudioSourceStatus::Connected => "sources.statusConnected",
        AudioSourceStatus::TimedOut => "sources.statusTimedOut",
        AudioSourceStatus::Denied => "sources.statusDenied",
        AudioSourceStatus::Failed => "sources.statusFailed",
    };
    let on = item.status == AudioSourceStatus::Connected;
    let busy = item.status == AudioSourceStatus::Connecting;
    let action_key = if on { "sources.disconnect" } else if busy { "sources.statusConnecting" } else { "sources.connect" };
    let id = item.id.clone();

    row()
        .key(format!("source-{}", item.id))
        .w_full()
        .min_h(52.0)
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .child(texts(&item.name, Some(&t(status_key))))
        .child(pill_button(&format!("source-btn-{}", item.id), &t(action_key), !busy, move |_: &mut State| {
            let id = id.clone();
            if on {
                command(move |c| c.disconnect_audio_source(id));
            } else {
                command(move |c| c.connect_audio_source(id));
            }
        }))
}

fn pill_button(key: &str, text_label: &str, enabled: bool, on_press: impl Fn(&mut State) + 'static) -> El {
    row()
        .key(key.to_string())
        .h(30.0)
        .px(12.0)
        .center()
        .radius(15.0)
        .continuous_corners()
        .fill(blue().alpha(if enabled { 0.14 } else { 0.08 }))
        .opacity(if enabled { 1.0 } else { 0.5 })
        .disabled(!enabled)
        .role("button")
        .label(text_label)
        .on_press(on_press)
        .child(label(text_label, 13.0, 600.0, blue()).max_lines(1))
}
