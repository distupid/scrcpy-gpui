//! Small GPUI controls (buttons, badges, slider, text input).

use super::*;


#[derive(Clone, Copy, PartialEq)]
pub(super) enum BtnVariant {
    Default,
    Primary,
    Danger,
    Ghost,
}

pub(super) fn btn_style(variant: BtnVariant) -> (u32, u32, u32) {
    // (bg, border, text)
    match variant {
        BtnVariant::Default => (PANEL2, BORDER, TEXT),
        BtnVariant::Primary => (PRIMARY, PRIMARY_BORDER, 0xffffff),
        BtnVariant::Danger => (0x3a2326, 0x5c3138, 0xf0a3a3),
        BtnVariant::Ghost => (TITLEBAR, TITLEBAR, MUTED),
    }
}

pub(super) fn base_btn(label: impl Into<SharedString>, variant: BtnVariant) -> Div {
    let (bg, border, text) = btn_style(variant);
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_h(px(28.))
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(bg))
        .text_size(px(12.))
        .text_center()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_color(rgb(text))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x2b303a)))
        .child(label.into())
}

pub(super) fn section_title(title: &str) -> Div {
    div()
        .px_3()
        .pt_2()
        .pb_1()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(title.to_string())
}

pub(super) fn field_label(label: &str) -> Div {
    div()
        .mb_1()
        .text_size(px(11.5))
        .text_color(rgb(MUTED))
        .child(label.to_string())
}

pub(super) fn app_icon(name: &str, color: u32, size_px: f32, icon: Option<&Arc<Image>>) -> Div {
    if let Some(icon) = icon {
        return div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px(size_px * 0.24))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(icon.clone())
                    .w(px(size_px))
                    .h(px(size_px))
                    .object_fit(ObjectFit::Cover),
            );
    }
    let initial: String = name.chars().take(1).collect();
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size_px * 0.24))
        .bg(rgb(color))
        .text_size(px((size_px * 0.44).round()))
        .text_center()
        .overflow_hidden()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(0xffffff))
        .child(initial)
}

pub(super) fn dot(color: u32, size_px: f32) -> Div {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .rounded_full()
        .bg(rgb(color))
}

pub(super) fn badge(label: String, bg: u32, text: u32) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .min_h(px(18.))
        .gap_1()
        .px_2()
        .py_0()
        .rounded_full()
        .whitespace_nowrap()
        .bg(rgb(bg))
        .text_size(px(11.))
        .text_color(rgb(text))
        .child(label)
}

/// Segmented slider: 20 clickable segments rendering as track + fill +
/// thumb position, matching the prototype range input's look/density.
pub(super) fn slider_segments<F>(value: u8, width: f32, locked_glow: bool, on_pick: F) -> Vec<Div>
where
    F: Fn(u8) -> Div,
{
    let filled = ((value as f32 / 100.0) * 20.0).round() as usize;
    (0..20)
        .map(|i| {
            let seg_value = ((i + 1) * 5) as u8;
            let color = if i < filled {
                if locked_glow { ACCENT } else { 0x8a94a3 }
            } else {
                0x343b46
            };
            on_pick(seg_value)
                .w(px(width / 20.0))
                .child(div().w_full().h(px(4.)).bg(rgb(color)))
        })
        .collect()
}

impl AppView {
    pub(super) fn slider(
        &self,
        cx: &mut Context<Self>,
        value: u8,
        width: f32,
        locked_glow: bool,
        disabled: bool,
        apply: fn(&mut Self, u8),
    ) -> Div {
        // Draggable: pressing on any segment sets the value, and
        // moving with the left button held keeps updating as the
        // pointer crosses segments, so the thumb follows the drag.
        // The thumb is absolutely positioned by value (it used to be
        // appended after the track, pinned at the far end).
        let segments = slider_segments(value, width, locked_glow, |seg_value| {
            if disabled {
                div()
            } else {
                div()
                    .cursor_pointer()
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                            apply(this, seg_value);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        move |this, event: &gpui::MouseMoveEvent, _, cx| {
                            if event.pressed_button == Some(gpui::MouseButton::Left) {
                                apply(this, seg_value);
                                cx.notify();
                            }
                        },
                    ))
            }
        });
        let thumb_x = (width * value as f32 / 100.0 - 6.0).clamp(0.0, width - 12.0);
        div()
            .relative()
            .flex()
            .items_center()
            .w(px(width))
            .h(px(14.))
            .opacity(if disabled { 0.45 } else { 1.0 })
            .children(segments)
            .child(
                div()
                    .absolute()
                    .left(px(thumb_x))
                    .top(px(1.))
                    .w(px(12.))
                    .h(px(12.))
                    .rounded_full()
                    .bg(rgb(if locked_glow { 0xffffff } else { 0xd7dde6 }))
                    .border_2()
                    .border_color(rgb(if locked_glow { ACCENT } else { 0x4a5361 })),
            )
    }

    pub(super) fn text_input(
        &self,
        cx: &mut Context<Self>,
        field: Field,
        value: &str,
        placeholder: &str,
        mono: bool,
    ) -> Div {
        let focused = self.ui.focused_field == Some(field);
        let shown = if value.is_empty() {
            placeholder.to_string()
        } else if focused {
            format!("{value}▏")
        } else {
            value.to_string()
        };
        div()
            .w_full()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { BORDER }))
            .bg(rgb(INSET))
            .text_size(px(12.5))
            .text_color(rgb(if value.is_empty() { FAINT } else { TEXT }))
            .cursor_pointer()
            .truncate()
            .when(mono, |d| d)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                this.ui.focused_field = Some(field);
                window.focus(&this.ui.focus, cx);
                cx.notify();
            }))
            .child(shown)
    }

}
