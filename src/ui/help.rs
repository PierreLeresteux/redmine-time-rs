//! The help dialog: topics to browse or search, describing what each part of the app does.

use std::ops::Range;

use gpui::{
    Action, App, Context, Div, Entity, FocusHandle, Focusable as _, FontWeight, HighlightStyle,
    Hsla, KeyBinding, ScrollHandle, SharedString, Stateful, StyledText, Subscription, Window,
    actions, div, point, prelude::*, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{Icon, Sizable as _};

use super::main_view::{self, CurrentMonth, NextMonth, PreviousMonth};
use super::theme::{RADIUS_MD, Theme, Typography as _, theme, tr, trf};
use super::widgets::dialog_title;
use super::{entry_form, entry_form::Save};

const CONTEXT: &str = "HelpDialog";

actions!(help, [ClearSearch]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", ClearSearch, Some(CONTEXT))]);
}

#[derive(Clone, Copy)]
enum Tint {
    Muted,
    Accent,
    Highlight,
    Success,
    Warning,
    Danger,
}

impl Tint {
    fn colors(self, palette: &Theme) -> (Hsla, Hsla) {
        match self {
            Tint::Muted => (palette.text_muted, palette.muted),
            Tint::Accent => (palette.accent, palette.accent_soft),
            Tint::Highlight => (palette.highlight, palette.highlight_soft),
            Tint::Success => (palette.success, palette.success_soft),
            Tint::Warning => (palette.warning, palette.warning_soft),
            Tint::Danger => (palette.danger, palette.danger_soft),
        }
    }
}

#[derive(Clone, Copy)]
enum Block {
    Text(&'static str),
    Item(IconName, Tint, &'static str),
    Shortcuts,
}

struct Topic {
    title: &'static str,
    icon: IconName,
    blocks: &'static [Block],
}

use Block::{Item, Shortcuts, Text};
use Tint::{Accent, Danger, Highlight, Muted, Success, Warning};

const TOPICS: [Topic; 10] = [
    Topic {
        title: "help_overview_title",
        icon: IconName::LayoutDashboard,
        blocks: &[
            Text("help_overview_body"),
            Item(IconName::PanelsTopLeft, Accent, "help_overview_header"),
            Item(IconName::ChartColumn, Accent, "help_overview_weeks"),
            Item(IconName::List, Accent, "help_overview_list"),
            Item(IconName::SquarePen, Accent, "help_overview_form"),
            Item(IconName::ChevronsLeftRight, Muted, "help_overview_narrow"),
        ],
    },
    Topic {
        title: "help_progress_title",
        icon: IconName::ChartColumn,
        blocks: &[
            Item(IconName::ChartColumn, Accent, "help_progress_summary"),
            Item(IconName::CalendarDays, Highlight, "help_progress_weeks"),
            Item(IconName::CircleCheck, Success, "help_progress_day_complete"),
            Item(
                IconName::TriangleAlert,
                Warning,
                "help_progress_day_missing",
            ),
            Item(IconName::CircleAlert, Danger, "help_progress_day_excess"),
        ],
    },
    Topic {
        title: "help_navigation_title",
        icon: IconName::CalendarRange,
        blocks: &[
            Item(IconName::CalendarRange, Accent, "help_navigation_months"),
            Item(
                IconName::MousePointerClick,
                Highlight,
                "help_navigation_weeks",
            ),
            Item(IconName::CalendarDays, Muted, "help_navigation_form_month"),
        ],
    },
    Topic {
        title: "help_list_title",
        icon: IconName::List,
        blocks: &[
            Item(IconName::MousePointerClick, Accent, "help_list_open"),
            Item(IconName::CopyPlus, Highlight, "help_list_duplicate"),
            Item(IconName::Trash, Danger, "help_list_delete"),
        ],
    },
    Topic {
        title: "help_form_title",
        icon: IconName::SquarePen,
        blocks: &[
            Item(IconName::CalendarDays, Accent, "help_form_date"),
            Item(IconName::ChevronsLeftRight, Muted, "help_form_day"),
            Item(IconName::Copy, Highlight, "help_form_copy"),
            Item(IconName::FolderOpen, Muted, "help_form_fields"),
            Item(IconName::Clock, Accent, "help_form_hours"),
            Item(IconName::MessageSquareText, Muted, "help_form_comments"),
            Item(IconName::CircleCheck, Success, "help_form_save"),
        ],
    },
    Topic {
        title: "help_bulk_title",
        icon: IconName::ListChecks,
        blocks: &[
            Item(IconName::ListChecks, Accent, "help_bulk_select"),
            Item(IconName::Trash, Danger, "help_bulk_delete_action"),
        ],
    },
    Topic {
        title: "help_absences_title",
        icon: IconName::TreePalm,
        blocks: &[
            Item(IconName::TreePalm, Accent, "help_absences_open"),
            Item(IconName::Link, Highlight, "help_absences_map"),
            Item(IconName::CalendarCheck, Success, "help_absences_import"),
            Item(IconName::Info, Muted, "help_absences_badges"),
            Item(IconName::TriangleAlert, Warning, "help_absences_conflicts"),
        ],
    },
    Topic {
        title: "help_impersonation_title",
        icon: IconName::UserRoundCog,
        blocks: &[
            Item(IconName::UserRoundCog, Highlight, "help_impersonation_body"),
            Item(IconName::TreePalm, Muted, "help_impersonation_absences"),
            Item(IconName::Info, Muted, "help_impersonation_reset"),
        ],
    },
    Topic {
        title: "help_settings_title",
        icon: IconName::Settings,
        blocks: &[
            Item(IconName::KeyRound, Accent, "help_settings_redmine"),
            Item(IconName::Palette, Highlight, "help_settings_look"),
            Item(IconName::CalendarX, Muted, "help_settings_days"),
        ],
    },
    Topic {
        title: "help_shortcuts_title",
        icon: IconName::Keyboard,
        blocks: &[Shortcuts],
    },
];

fn shortcut_rows(window: &Window) -> [(Option<Kbd>, &'static str); 5] {
    let bound =
        |action: &dyn Action, context| Kbd::binding_for_action(action, Some(context), window);
    // Escape is bound twice (cancel and close), and the kit shows it as ⎋, a little-known symbol.
    [
        (bound(&Save, entry_form::CONTEXT), "help_shortcut_save"),
        (Some(Kbd::label("Esc")), "help_shortcut_cancel"),
        (
            bound(&PreviousMonth, main_view::CONTEXT),
            "help_shortcut_prev_month",
        ),
        (
            bound(&NextMonth, main_view::CONTEXT),
            "help_shortcut_next_month",
        ),
        (
            bound(&CurrentMonth, main_view::CONTEXT),
            "help_shortcut_today",
        ),
    ]
}

#[derive(Default)]
struct Query(Vec<Vec<char>>);

impl Query {
    fn parse(text: &str) -> Query {
        Query(
            text.split_whitespace()
                .map(|word| word.chars().map(fold).collect())
                .collect(),
        )
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn occurrences(&self, text: &str) -> Vec<Vec<Range<usize>>> {
        let chars: Vec<(usize, char)> = text.char_indices().map(|(at, c)| (at, fold(c))).collect();
        let end_of = |index: usize| chars.get(index).map_or(text.len(), |(at, _)| *at);
        self.0
            .iter()
            .map(|word| {
                chars
                    .windows(word.len())
                    .enumerate()
                    .filter(|(_, window)| window.iter().map(|(_, c)| c).eq(word.iter()))
                    .map(|(start, _)| chars[start].0..end_of(start + word.len()))
                    .collect()
            })
            .collect()
    }
}

// Lower case without accents, so that "conges" finds "Congés"; one char for one, to map matches back onto the text.
fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'à' | 'á' | 'â' | 'ä' => 'a',
        'ç' => 'c',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' | 'í' => 'i',
        'ô' | 'ö' | 'ó' => 'o',
        'ù' | 'û' | 'ü' | 'ú' => 'u',
        'ÿ' => 'y',
        '’' => '\'',
        folded => folded,
    }
}

fn merged(occurrences: Vec<Vec<Range<usize>>>) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = occurrences.into_iter().flatten().collect();
    ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

struct Marked {
    text: SharedString,
    marks: Vec<Range<usize>>,
}

enum Shown {
    Text(Marked),
    Item(IconName, Tint, Marked),
    Shortcuts(Vec<(Kbd, Marked)>),
}

impl Shown {
    fn count(&self) -> usize {
        match self {
            Shown::Shortcuts(rows) => rows.len(),
            _ => 1,
        }
    }
}

struct ShownTopic {
    index: usize,
    title: Marked,
    blocks: Vec<Shown>,
}

impl ShownTopic {
    fn count(&self) -> usize {
        self.blocks.iter().map(Shown::count).sum()
    }
}

// All of a topic when the query is empty or names the topic; otherwise the parts that mention one of its words, as
// long as the topic mentions all of them.
fn show_topic(index: usize, query: &Query, window: &Window, cx: &App) -> Option<ShownTopic> {
    let topic = &TOPICS[index];
    let title = tr(cx, topic.title);
    let named = query
        .occurrences(&title)
        .iter()
        .all(|places| !places.is_empty());
    let mut found = vec![false; query.0.len()];
    let mut mark = |text: SharedString| {
        let occurrences = query.occurrences(&text);
        for (seen, places) in found.iter_mut().zip(&occurrences) {
            *seen |= !places.is_empty();
        }
        Marked {
            text,
            marks: merged(occurrences),
        }
    };
    let title = mark(title);
    let keep = |marked: &Marked| named || !marked.marks.is_empty();
    let mut blocks = Vec::new();
    for block in topic.blocks {
        match *block {
            Text(key) => blocks.push(Shown::Text(mark(tr(cx, key)))),
            Item(icon, tint, key) => blocks.push(Shown::Item(icon, tint, mark(tr(cx, key)))),
            Shortcuts => {
                let rows = shortcut_rows(window)
                    .into_iter()
                    .filter_map(|(kbd, key)| Some((kbd?, mark(tr(cx, key)))))
                    .collect();
                blocks.push(Shown::Shortcuts(rows));
            }
        }
    }
    if !found.iter().all(|seen| *seen) {
        return None;
    }
    for block in &mut blocks {
        if let Shown::Shortcuts(rows) = block {
            rows.retain(|(_, label)| keep(label));
        }
    }
    blocks.retain(|block| match block {
        Shown::Text(text) | Shown::Item(_, _, text) => keep(text),
        Shown::Shortcuts(rows) => !rows.is_empty(),
    });
    Some(ShownTopic {
        index,
        title,
        blocks,
    })
}

pub struct HelpDialog {
    search: Entity<InputState>,
    query: Query,
    topic: usize,
    scroll: ScrollHandle,
    _search_changed: Subscription,
}

impl HelpDialog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> HelpDialog {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr(cx, "help_search_placeholder")));
        let search_changed = cx.subscribe(&search, |this: &mut Self, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = Query::parse(&input.read(cx).text().to_string());
                this.scroll_to_top();
                cx.notify();
            }
        });
        HelpDialog {
            search,
            query: Query::default(),
            topic: 0,
            scroll: ScrollHandle::new(),
            _search_changed: search_changed,
        }
    }

    pub fn search_focus(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }

    #[cfg(test)]
    pub fn search_text(&self, cx: &App) -> String {
        self.search.read(cx).text().to_string()
    }

    fn clear_search(&mut self, _: &ClearSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.is_empty() {
            return cx.propagate();
        }
        // Setting the value emits no change event.
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.query = Query::default();
        self.scroll_to_top();
        cx.notify();
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn open_topic(&mut self, index: usize, cx: &mut Context<Self>) {
        self.topic = index;
        self.scroll_to_top();
        cx.notify();
    }

    fn render_nav(
        &self,
        shown: &[ShownTopic],
        palette: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let searching = !self.query.is_empty();
        let links = shown.iter().enumerate().map(|(position, found)| {
            let index = found.index;
            let current = !searching && index == self.topic;
            let topic = &TOPICS[index];
            div()
                .id(("help-topic", index))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded(RADIUS_MD)
                .cursor_pointer()
                .body()
                .when(current, |link| {
                    link.bg(palette.accent_soft)
                        .text_color(palette.on_accent_soft)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!current, |link| link.hover(|link| link.bg(palette.muted)))
                .child(Icon::new(topic.icon).small().text_color(if current {
                    palette.on_accent_soft
                } else {
                    palette.accent
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(tr(cx, topic.title)),
                )
                .when(searching, |link| {
                    link.child(
                        div()
                            .caption()
                            .px_1p5()
                            .rounded_full()
                            .bg(palette.warning_soft)
                            .text_color(palette.on_warning_soft)
                            .child(found.count().to_string()),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.query.is_empty() {
                        this.open_topic(index, cx);
                    } else {
                        this.scroll.scroll_to_top_of_item(position);
                    }
                }))
        });
        div()
            .id("help-nav")
            .w(px(210.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_0p5()
            .pr_3()
            .border_r_1()
            .border_color(palette.border)
            .overflow_y_scroll()
            .children(links)
    }

    fn render_next_topic(
        &self,
        palette: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let next = self.topic + 1;
        let topic = TOPICS.get(next)?;
        Some(
            div().flex().justify_end().pt_2().child(
                div()
                    .id("help-next-topic")
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded(RADIUS_MD)
                    .cursor_pointer()
                    .body()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.accent)
                    .hover(|link| link.bg(palette.muted))
                    .child(trf(
                        cx,
                        "help_next_topic",
                        &[tr(cx, topic.title).to_string().into()],
                    ))
                    .child(Icon::new(IconName::ArrowRight).small())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_topic(next, cx))),
            ),
        )
    }

    fn render_no_results(&self, cx: &App) -> Div {
        let query = self.search.read(cx).text().to_string();
        div().flex_1().flex().items_center().justify_center().child(
            Empty::new().header(
                EmptyHeader::new()
                    .media(EmptyMedia::new().child(Icon::new(IconName::SearchX)))
                    .title(EmptyTitle::new().child(tr(cx, "help_no_results_title")))
                    .description(EmptyDescription::new().child(trf(
                        cx,
                        "help_no_results_body",
                        &[query.trim().to_owned().into()],
                    ))),
            ),
        )
    }
}

fn marked(text: Marked, palette: &Theme) -> StyledText {
    let style = HighlightStyle {
        background_color: Some(palette.warning_soft),
        color: Some(palette.on_warning_soft),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    StyledText::new(text.text).with_highlights(text.marks.into_iter().map(|range| (range, style)))
}

fn render_topic(topic: ShownTopic, heading: bool, palette: &Theme) -> Div {
    let icon = TOPICS[topic.index].icon;
    let title = div()
        .flex()
        .items_center()
        .gap_2()
        .child(Icon::new(icon).text_color(palette.accent))
        .child(div().heading().child(marked(topic.title, palette)));
    div()
        .flex()
        .flex_col()
        .gap_3()
        .pb_4()
        .when(heading, |column| column.child(title))
        .children(
            topic
                .blocks
                .into_iter()
                .map(|block| render_block(block, palette)),
        )
}

fn render_block(block: Shown, palette: &Theme) -> Div {
    match block {
        Shown::Text(text) => div()
            .body()
            .text_color(palette.text_muted)
            .child(marked(text, palette)),
        Shown::Item(icon, tint, text) => {
            let (color, soft) = tint.colors(palette);
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .size(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(RADIUS_MD)
                        .bg(soft)
                        .child(Icon::new(icon).small().text_color(color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pt_1()
                        .body()
                        .child(marked(text, palette)),
                )
        }
        Shown::Shortcuts(rows) => div()
            .flex()
            .flex_col()
            .gap_1p5()
            .p_3()
            .rounded(RADIUS_MD)
            .bg(palette.muted)
            .children(rows.into_iter().map(|(kbd, label)| {
                div()
                    .flex()
                    .items_center()
                    .child(div().w(px(120.)).flex_none().flex().child(kbd))
                    .child(
                        div()
                            .body()
                            .text_color(palette.text_muted)
                            .child(marked(label, palette)),
                    )
            })),
    }
}

impl Render for HelpDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme(cx);
        let searching = !self.query.is_empty();
        let shown: Vec<ShownTopic> = (0..TOPICS.len())
            .filter_map(|index| show_topic(index, &self.query, window, cx))
            .collect();
        let nav = self.render_nav(&shown, &palette, cx);
        let content = div()
            .id("help-content")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        let content = if searching && shown.is_empty() {
            self.render_no_results(cx).into_any_element()
        } else if searching {
            content
                .children(
                    shown
                        .into_iter()
                        .map(|topic| render_topic(topic, true, &palette)),
                )
                .into_any_element()
        } else {
            let next = self.render_next_topic(&palette, cx);
            let topic = shown.into_iter().nth(self.topic);
            content
                .children(topic.map(|topic| render_topic(topic, true, &palette)))
                .children(next)
                .into_any_element()
        };
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::clear_search))
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                Icon::new(IconName::CircleQuestionMark)
                                    .large()
                                    .text_color(palette.accent),
                            )
                            .child(dialog_title(tr(cx, "help_title"))),
                    )
                    .child(
                        div().w(px(280.)).child(
                            Input::new(&self.search)
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .small()
                                        .text_color(palette.text_muted),
                                )
                                .cleanable(true),
                        ),
                    ),
            )
            .child(div().h(px(460.)).flex().gap_4().child(nav).child(content))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Empty as EmptyView, TestAppContext};

    use super::*;
    use crate::domain::Language;
    use crate::i18n;

    fn found(query: &str, text: &str) -> Vec<&'static str> {
        let text: &'static str = Box::leak(text.to_owned().into_boxed_str());
        merged(Query::parse(query).occurrences(text))
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn the_search_ignores_case_and_accents() {
        assert_eq!(vec!["Congés"], found("conges", "Les Congés payés"));
        assert_eq!(vec!["été", "ETE"], found("ete", "un été, un ETE"));
    }

    #[test]
    fn each_word_is_found_on_its_own() {
        assert_eq!(vec!["jour", "RTT"], found("rtt jour", "Un jour de RTT"));
    }

    #[test]
    fn overlapping_words_make_one_mark() {
        assert_eq!(vec!["absence"], found("abs sence", "une absence"));
    }

    #[test]
    fn every_text_of_the_help_is_translated() {
        let keys = TOPICS.iter().flat_map(|topic| {
            let blocks = topic.blocks.iter().filter_map(|block| match block {
                Text(key) | Item(_, _, key) => Some(*key),
                Shortcuts => None,
            });
            std::iter::once(topic.title).chain(blocks)
        });
        for key in keys {
            for language in [Language::French, Language::English] {
                assert_ne!(key, i18n::text(language, key), "{key}");
            }
        }
    }

    #[test]
    fn every_icon_of_the_help_is_bundled() {
        use gpui::AssetSource as _;
        let icons = TOPICS.iter().flat_map(|topic| {
            let blocks = topic.blocks.iter().filter_map(|block| match block {
                Item(icon, _, _) => Some(*icon),
                Text(_) | Shortcuts => None,
            });
            std::iter::once(topic.icon).chain(blocks)
        });
        let others = [
            IconName::ArrowRight,
            IconName::CircleQuestionMark,
            IconName::Search,
            IconName::SearchX,
        ];
        for icon in icons.chain(others) {
            let found = crate::ui::assets::AppAssets.load(&icon.path());
            assert!(matches!(found, Ok(Some(_))), "{icon:?}");
        }
    }

    #[gpui::test]
    fn every_shortcut_shown_is_found_in_the_keymap(cx: &mut TestAppContext) {
        let (_, cx) = crate::ui::open_in_window(cx, |_, _| EmptyView);
        cx.update(|window, _| {
            for (kbd, label) in shortcut_rows(window) {
                assert!(kbd.is_some(), "{label}");
            }
        });
    }

    #[gpui::test]
    fn a_search_keeps_the_topics_that_mention_every_word(cx: &mut TestAppContext) {
        let (_, cx) = crate::ui::open_in_window(cx, |_, _| EmptyView);
        cx.update(|window, cx| {
            let titles = |query: &str| -> Vec<&str> {
                (0..TOPICS.len())
                    .filter_map(|index| show_topic(index, &Query::parse(query), window, cx))
                    .map(|topic| TOPICS[topic.index].title)
                    .collect()
            };
            assert_eq!(vec!["help_absences_title"], titles("lucca trousseau"));
            assert!(titles("introuvable").is_empty());
            assert_eq!(TOPICS.len(), titles("").len());
        });
    }
}
