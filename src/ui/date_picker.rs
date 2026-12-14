//! The form's date field: a calendar popover and previous/next business day buttons.

use gpui::{
    Anchor, AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, SharedString, Window,
    anchored, deferred, div, prelude::*, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _};
use jiff::civil::Date;

use super::theme::{RADIUS_LG, RADIUS_SM, Typography as _, language, theme, tr};
use super::widgets::{ButtonKind, button, field_label, icon_button, labelled_field, tooltip};
use crate::domain::calendar::{
    IsoDay, YearMonth, days, iso_day, next_business_day, previous_business_day, today,
};
use crate::i18n;

#[derive(Clone, Copy, Debug)]
pub struct DatePicked(pub Date);

pub struct DatePicker {
    focus_handle: FocusHandle,
    date: Date,
    non_working_iso_days: Vec<IsoDay>,
    shown_month: Option<YearMonth>,
    disabled: bool,
    label: Option<SharedString>,
}

impl EventEmitter<DatePicked> for DatePicker {}

impl DatePicker {
    pub fn new(date: Date, cx: &mut Context<Self>) -> DatePicker {
        DatePicker {
            focus_handle: cx.focus_handle().tab_stop(true),
            date,
            non_working_iso_days: Vec::new(),
            shown_month: None,
            disabled: false,
            label: None,
        }
    }

    pub fn set_label(&mut self, label: SharedString) {
        self.label = Some(label);
    }

    pub fn date(&self) -> Date {
        self.date
    }

    pub fn set_date(&mut self, date: Date, cx: &mut Context<Self>) {
        self.date = date;
        cx.notify();
    }

    pub fn set_non_working_days(&mut self, iso_days: Vec<IsoDay>, cx: &mut Context<Self>) {
        self.non_working_iso_days = iso_days;
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        if disabled {
            self.shown_month = None;
        }
        cx.notify();
    }

    pub(super) fn pick_business_day(&mut self, forward: bool, cx: &mut Context<Self>) {
        let non_working = &self.non_working_iso_days;
        let day = if forward {
            next_business_day(self.date, non_working)
        } else {
            previous_business_day(self.date, non_working)
        };
        self.pick(day, cx);
    }

    fn pick(&mut self, date: Date, cx: &mut Context<Self>) {
        self.shown_month = None;
        cx.emit(DatePicked(date));
        cx.notify();
    }

    fn toggle_calendar(&mut self, cx: &mut Context<Self>) {
        self.shown_month = match self.shown_month {
            Some(_) => None,
            None => Some(YearMonth::of(self.date)),
        };
        cx.notify();
    }

    fn render_calendar(&self, month: YearMonth, cx: &mut Context<Self>) -> AnyElement {
        let palette = theme(cx);
        let lang = language(cx);
        let current_day = today();
        let title = format!(
            "{} {}",
            i18n::month_name(lang, month.month, true),
            month.year
        );
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(icon_button(
                "calendar-previous",
                Icon::new(IconName::ChevronLeft),
                tr(cx, "help_shortcut_prev_month"),
                true,
                cx.listener(move |this, _, _, cx| {
                    this.shown_month = Some(month.plus_months(-1));
                    cx.notify();
                }),
            ))
            .child(div().heading().child(title))
            .child(icon_button(
                "calendar-next",
                Icon::new(IconName::ChevronRight),
                tr(cx, "help_shortcut_next_month"),
                true,
                cx.listener(move |this, _, _, cx| {
                    this.shown_month = Some(month.plus_months(1));
                    cx.notify();
                }),
            ));
        let weekdays = div().flex().children((1..=7).map(|iso| {
            div()
                .w(px(34.))
                .text_center()
                .caption()
                .text_color(palette.text_muted)
                .child(i18n::weekday_name(lang, iso, false))
        }));
        let leading_blanks = (iso_day(month.first_day()) - 1) as usize;
        let cells: Vec<_> = (0..leading_blanks)
            .map(|blank| div().id(("blank", blank)).size(px(34.)).into_any_element())
            .chain(
                days(month.first_day(), month.last_day())
                    .map(|day| self.render_day(day, current_day, cx).into_any_element()),
            )
            .collect();
        let mut cells = cells.into_iter().peekable();
        let mut rows = Vec::new();
        while cells.peek().is_some() {
            rows.push(div().flex().children(cells.by_ref().take(7)));
        }
        let footer = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button(
                    "calendar-today",
                    tr(cx, "today"),
                    ButtonKind::Text,
                    true,
                    cx.listener(|this, _, _, cx| this.pick(today(), cx)),
                )
                .small(),
            )
            .child(
                button(
                    "calendar-close",
                    tr(cx, "close"),
                    ButtonKind::Outlined,
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.shown_month = None;
                        cx.notify();
                    }),
                )
                .small(),
            );
        deferred(
            anchored()
                .anchor(Anchor::TopLeft)
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
                        .occlude()
                        .mt_1()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded(RADIUS_LG)
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.raised)
                        .text_color(palette.text)
                        .shadow_lg()
                        .child(header)
                        .child(weekdays)
                        .children(rows)
                        .child(footer)
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.shown_month = None;
                            cx.notify();
                        })),
                ),
        )
        .priority(2)
        .into_any_element()
    }

    fn render_day(&self, day: Date, current_day: Date, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme(cx);
        let selected = day == self.date;
        let is_today = day == current_day;
        let (background, foreground) = if selected {
            (palette.accent, palette.on_accent)
        } else if is_today {
            (palette.accent_soft, palette.on_accent_soft)
        } else {
            (gpui::transparent_black(), palette.text)
        };
        let mut day_tooltip = i18n::format_full(language(cx), day);
        if selected {
            day_tooltip = format!("{day_tooltip}\n{}", tr(cx, "calendar_tooltip_selected"));
        } else if is_today {
            day_tooltip = format!("{day_tooltip}\n{}", tr(cx, "calendar_tooltip_today"));
        }
        div()
            .id(SharedString::from(format!("day-{day}")))
            .size(px(34.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS_SM)
            .body()
            .when(is_today, |cell| {
                cell.font_weight(gpui::FontWeight::SEMIBOLD)
            })
            .bg(background)
            .text_color(foreground)
            .cursor_pointer()
            .when(!selected, |cell| {
                cell.hover(|style| style.bg(palette.muted))
            })
            .child(day.day().to_string())
            .tooltip(tooltip(day_tooltip))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(day, cx)))
    }
}

impl Focusable for DatePicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DatePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme(cx);
        let enabled = !self.disabled;
        let focused = self.focus_handle.is_focused(window);
        let date = self.date;
        let text = i18n::format_short(language(cx), date);
        let calendar = self
            .shown_month
            .map(|month| self.render_calendar(month, cx));
        let field = div()
            .id("date-field")
            .track_focus(&self.focus_handle)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .w(px(150.))
            .h(px(32.))
            .px_2p5()
            .rounded(RADIUS_SM)
            .border_1()
            .border_color(if focused {
                palette.accent
            } else {
                palette.border
            })
            .when(focused, |field| field.shadow_xs())
            .bg(palette.background)
            .body()
            .when(self.disabled, |field| field.opacity(0.6))
            .when(enabled, |field| {
                field
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_calendar(cx)))
            })
            .child(div().text_color(palette.text).child(text))
            .child(
                Icon::new(IconName::Calendar)
                    .small()
                    .text_color(palette.text_muted),
            )
            .children(calendar);
        labelled_field(
            field_label(
                self.label.clone().unwrap_or_else(|| tr(cx, "date_label")),
                focused,
                false,
                &palette,
            ),
            div()
                .flex()
                .items_center()
                .gap_0p5()
                .child(icon_button(
                    "previous-business-day",
                    Icon::new(IconName::ChevronLeft),
                    tr(cx, "previous_day"),
                    enabled,
                    cx.listener(|this, _, _, cx| this.pick_business_day(false, cx)),
                ))
                .child(field)
                .child(icon_button(
                    "next-business-day",
                    Icon::new(IconName::ChevronRight),
                    tr(cx, "next_day"),
                    enabled,
                    cx.listener(|this, _, _, cx| this.pick_business_day(true, cx)),
                )),
        )
    }
}
