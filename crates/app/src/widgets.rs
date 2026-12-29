use super::*;
use chrono::{DateTime, Local};
use gpui_kit::{Div, ElementId, Hsla, SharedString};

pub fn row() -> Div {
    div().flex().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col()
}
pub fn grow() -> Div {
    div().flex_1().min_w_0()
}
pub fn icon(name: I) -> Icon {
    Icon::new(name).small()
}
pub fn field(
    value: &str,
    placeholder: &str,
    window: &mut Window,
    cx: &mut Context<Ferry>,
) -> Entity<InputState> {
    let text = value.to_owned();
    let hint = placeholder.to_owned();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(hint)
            .default_value(text)
    })
}
pub fn read(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}
pub fn muted(s: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(s.into())
}
pub fn button(id: impl Into<ElementId>, icon: I, tip: &'static str) -> Button {
    Button::new(id).ghost().small().icon(icon).tooltip(tip)
}
pub fn accent(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        rgb(0x70aaff).into()
    } else {
        rgb(0x2867d4).into()
    }
}
pub fn tint(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        rgb(0x203555).into()
    } else {
        rgb(0xe8f1ff).into()
    }
}
pub fn card(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        rgb(0x1d222b).into()
    } else {
        rgb(0xf5f7fa).into()
    }
}
pub fn dot(color: Hsla) -> Div {
    div().size(px(7.)).rounded_full().flex_shrink_0().bg(color)
}
pub fn fmt_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut n = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB"] {
        n /= 1024.;
        if n < 1024. || unit == "PB" {
            return format!("{n:.1} {unit}");
        }
    }
    String::new()
}
pub fn modified(time: Option<u64>) -> String {
    time.and_then(|ns| DateTime::from_timestamp(i64::try_from(ns / 1_000_000_000).ok()?, 0))
        .map_or_else(
            || "—".into(),
            |dt| dt.with_timezone(&Local).format("%m-%d %H:%M").to_string(),
        )
}
pub fn file_icon(entry: &Entry, cx: &App) -> Icon {
    let (kind, color) = match entry.stat.kind {
        Kind::Dir => (I::Folder, accent(cx)),
        Kind::Symlink => (I::Link, cx.theme().muted_foreground),
        _ => match entry
            .name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_lowercase()
            .as_str()
        {
            "zip" | "tar" | "gz" | "xz" | "tgz" | "zst" => (I::FileArchive, rgb(0xd49935).into()),
            "png" | "svg" | "jpg" | "jpeg" | "webp" => (I::FileImage, rgb(0x9a77d8).into()),
            "js" | "rs" | "ts" | "py" | "go" | "sh" | "json" | "yaml" | "toml" | "yml" => {
                (I::FileCode, rgb(0x1aa48d).into())
            }
            _ => (I::FileText, cx.theme().muted_foreground),
        },
    };
    icon(kind).text_color(color)
}

pub fn labeled(label: &'static str, input: &Entity<InputState>, cx: &App) -> Div {
    col()
        .gap_1()
        .flex_1()
        .min_w_0()
        .child(muted(label, cx))
        .child(Input::new(input).small())
}
