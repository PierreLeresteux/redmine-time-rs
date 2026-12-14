//! Small building blocks shared by the views.

use gpui::{
    AnyElement, AnyView, App, ClickEvent, Div, ElementId, Hsla, IntoElement, SharedString, Window,
    div, prelude::*, px,
};

use gpui_kit::component::Disableable as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;

use super::theme::{RADIUS_LG, Theme, Typography as _};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Filled,
    Tonal,
    Text,
    Ghost,
    Outlined,
    Danger,
}

/// A labelled button; a disabled one ignores clicks.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let button = Button::new(id)
        .label(label)
        .disabled(!enabled)
        .on_click(on_click);
    match kind {
        ButtonKind::Filled => button.primary(),
        ButtonKind::Tonal => button.secondary(),
        ButtonKind::Text => button.info(),
        ButtonKind::Ghost => button.ghost(),
        ButtonKind::Outlined => button.outline(),
        ButtonKind::Danger => button.danger(),
    }
}

/// A small icon-only button. `label` is its tooltip and its accessible name. It is left out of the Tab order: each
/// one sits in a list or next to a field, where it would add a stop per row.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let label = label.into();
    Button::new(id)
        .icon(icon.into())
        .ghost()
        .small()
        .tab_stop(false)
        .tooltip(label.clone())
        .accessibility_label(label)
        .disabled(!enabled)
        .on_click(on_click)
}

/// A text tooltip for an element other than a kit button.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// A form field's label above its control.
pub fn labelled_field(label: Div, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap_1().child(label).child(control)
}

/// The label above a form field, coloured by the field's state.
pub fn field_label(
    label: impl Into<SharedString>,
    focused: bool,
    error: bool,
    palette: &Theme,
) -> Div {
    let color = if error {
        palette.danger
    } else if focused {
        palette.accent
    } else {
        palette.text_muted
    };
    div()
        .caption()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(color)
        .child(label.into())
}

/// A hint under a field.
pub fn hint(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .pt(px(2.))
        .caption()
        .text_color(color)
        .child(text.into())
}

/// A modal card over a dimmed window; clicks outside the card do nothing.
pub fn modal(
    id: impl Into<ElementId>,
    width: f32,
    palette: &Theme,
    content: impl IntoElement,
) -> AnyElement {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .bg(gpui::black().opacity(if palette.dark { 0.6 } else { 0.35 }))
        .occlude()
        .child(
            div()
                .id("modal-card")
                .w(px(width))
                .max_w_full()
                .max_h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_4()
                .p_5()
                .rounded(RADIUS_LG)
                .border_1()
                .border_color(palette.border)
                .bg(palette.raised)
                .text_color(palette.text)
                .shadow_xl()
                .child(content),
        )
        .into_any_element()
}

pub fn dialog_title(text: impl Into<SharedString>) -> Div {
    div().title().child(text.into())
}

pub fn dialog_actions(children: impl IntoIterator<Item = AnyElement>) -> Div {
    div().flex().justify_end().gap_2().pt_1().children(children)
}
