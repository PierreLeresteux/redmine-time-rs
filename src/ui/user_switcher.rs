//! The admin's menu to log time as a colleague: a search over the users, driven by the keyboard as in the Kotlin app.

use std::ops::Range;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable as _, FontWeight, ScrollHandle,
    SharedString, Stateful, Subscription, Window, div, prelude::*, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::avatar::Avatar;
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{Icon, Sizable as _};

use super::search::{Query, highlighted};
use super::theme::{RADIUS_SM, Theme, Typography as _, theme, tr};
use crate::domain::User;

const WIDTH: f32 = 300.;
const LIST_HEIGHT: f32 = 336.;

pub enum SwitcherEvent {
    Picked(Option<User>),
    Dismissed,
}

// A user found by name or login; only the name is shown, with what matched.
struct Found {
    user: usize,
    name: SharedString,
    marks: Vec<Range<usize>>,
}

pub struct UserSwitcher {
    search: Entity<InputState>,
    users: Vec<User>,
    found: Vec<Found>,
    chosen: Option<i32>,
    // Row 0 is the user's own account, row n the n-th user found; nothing when the search finds nobody, so that
    // Enter then picks no one.
    highlighted: Option<usize>,
    scroll: ScrollHandle,
    _search_changed: Subscription,
}

impl EventEmitter<SwitcherEvent> for UserSwitcher {}

impl UserSwitcher {
    /// `users` leaves out the signed-in user, offered first as "myself"; `chosen` is the user acted for.
    pub fn new(
        users: Vec<User>,
        chosen: Option<i32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> UserSwitcher {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr(cx, "impersonate_search_placeholder"))
        });
        let search_changed = cx.subscribe(&search, |this: &mut Self, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_for(&input.read(cx).text().to_string(), cx);
            }
        });
        UserSwitcher {
            search,
            found: find(&users, &Query::default()),
            users,
            chosen,
            highlighted: Some(0),
            scroll: ScrollHandle::new(),
            _search_changed: search_changed,
        }
    }

    pub fn search_focus(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }

    fn search_for(&mut self, text: &str, cx: &mut Context<Self>) {
        let query = Query::parse(text);
        self.found = find(&self.users, &query);
        self.highlighted = if query.is_empty() {
            Some(0)
        } else if self.found.is_empty() {
            None
        } else {
            Some(1)
        };
        self.reveal_highlighted();
        cx.notify();
    }

    fn reveal_highlighted(&self) {
        // The separator sits between "myself" and the users.
        if let Some(row) = self.highlighted {
            self.scroll
                .scroll_to_item(if row == 0 { 0 } else { row + 1 });
        }
    }

    fn highlight(&mut self, row: usize, cx: &mut Context<Self>) {
        self.highlighted = Some(row);
        self.reveal_highlighted();
        cx.notify();
    }

    // From no highlighted row, Down starts at the top and Up at the bottom.
    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let last = self.found.len();
        let row = self.highlighted.map_or(0, |row| row + 1).min(last);
        self.highlight(row, cx);
    }

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let rows = self.found.len() + 1;
        let row = self.highlighted.unwrap_or(rows).saturating_sub(1);
        self.highlight(row, cx);
    }

    fn confirm(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if let Some(row) = self.highlighted {
            self.pick(row, cx);
        }
    }

    fn dismiss(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        cx.emit(SwitcherEvent::Dismissed);
    }

    fn pick(&mut self, row: usize, cx: &mut Context<Self>) {
        if row == 0 {
            cx.emit(SwitcherEvent::Picked(None));
            return;
        }
        let user = self
            .found
            .get(row - 1)
            .map(|found| self.users[found.user].clone());
        if let Some(user) = user {
            cx.emit(SwitcherEvent::Picked(Some(user)));
        }
    }

    fn render_row(
        &self,
        row: usize,
        content: impl IntoElement,
        chosen: bool,
        palette: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let highlighted = self.highlighted == Some(row);
        div()
            .id(("user-row", row))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded(RADIUS_SM)
            .cursor_pointer()
            .body()
            .when(highlighted, |row| row.bg(palette.muted))
            .hover(|row| row.bg(palette.muted))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.highlighted != Some(row) {
                    this.highlighted = Some(row);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(row, cx)))
            .child(div().flex_1().min_w_0().child(content))
            .when(chosen, |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .small()
                        .text_color(palette.accent),
                )
            })
    }

    fn render_user(
        &self,
        row: usize,
        found: &Found,
        palette: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let name = found.name.clone();
        let content = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(Avatar::new().name(name.clone()).xsmall())
            .child(
                div()
                    .truncate()
                    .child(highlighted(name, found.marks.clone(), palette)),
            );
        let chosen = self.chosen == Some(self.users[found.user].id);
        self.render_row(row, content, chosen, palette, cx)
    }
}

impl Render for UserSwitcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme(cx);
        let myself = div()
            .flex()
            .items_center()
            .gap_2()
            .font_weight(FontWeight::SEMIBOLD)
            .child(Icon::new(IconName::CircleUser).text_color(palette.accent))
            .child(tr(cx, "impersonate_self"));
        let myself = self.render_row(0, myself, self.chosen.is_none(), &palette, cx);
        let users: Vec<_> = if self.found.is_empty() {
            vec![
                div()
                    .px_2()
                    .py_1p5()
                    .body()
                    .text_color(palette.text_muted)
                    .child(tr(cx, "impersonate_no_users"))
                    .into_any_element(),
            ]
        } else {
            self.found
                .iter()
                .enumerate()
                .map(|(index, found)| {
                    self.render_user(index + 1, found, &palette, cx)
                        .into_any_element()
                })
                .collect()
        };
        div()
            .key_context("UserSwitcher")
            .capture_action(cx.listener(Self::move_down))
            .capture_action(cx.listener(Self::move_up))
            .capture_action(cx.listener(Self::confirm))
            .capture_action(cx.listener(Self::dismiss))
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .gap_2()
            .text_color(palette.text)
            .child(
                Input::new(&self.search)
                    .prefix(Icon::new(IconName::Search).small())
                    .cleanable(true),
            )
            .child(
                div()
                    .id("user-switcher-list")
                    .max_h(px(LIST_HEIGHT))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .child(myself)
                    .child(div().h(px(1.)).my_1().bg(palette.border))
                    .children(users),
            )
    }
}

fn find(users: &[User], query: &Query) -> Vec<Found> {
    users
        .iter()
        .enumerate()
        .filter_map(|(index, user)| {
            let name = user.display_name();
            let marks = query
                .marks(&name)
                .or_else(|| query.marks(&user.login).map(|_| Vec::new()))?;
            Some(Found {
                user: index,
                name: name.into(),
                marks,
            })
        })
        .collect()
}
