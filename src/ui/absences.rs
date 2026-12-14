//! The Lucca absences dialog: sign-in, the leave types' Redmine targets, and what importing the absences of the shown
//! month and the next one would write.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use gpui::{
    Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, ScrollHandle,
    SharedString, Subscription, Task, Window, actions, div, prelude::*, px,
};
use jiff::civil::Date;

use super::absence_mapping::{AbsenceMapping, AbsenceMappingEvent};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _};

use super::theme::{RADIUS_LG, RADIUS_MD, RADIUS_SM, Theme, language, theme, tr, trf};
use super::widgets::{ButtonKind, button, dialog_actions, dialog_title, modal};
use crate::config::ConfigStore;
use crate::domain::calendar::{IsoDay, YearMonth, iso_day};
use crate::domain::{Hours, Language, TimeEntry, User};
use crate::i18n::{self, Arg};
use crate::lucca::LuccaClient;
use crate::lucca::absences::{
    AbsencesLoad, AbsencesRequest, ImportOutcome, LoadedAbsences, MatchCache, apply_absence_import,
    load_absences,
};
use crate::lucca::import::{
    AbsenceImportItem, AbsenceImportStatus, AbsenceTargets, days_exceeding_full_day,
    plan_absence_import, reconcile_selection,
};
use crate::lucca::login::{LoginWindow, SignInOutcome, accept_session};
use crate::lucca::model::{AbsencePeriod, PUBLIC_HOLIDAY_ACCOUNT};
use crate::lucca::session::SessionStore;
use crate::lucca::targets::{load_targets, save_targets};
use crate::redmine::RedmineClient;

const CONTEXT: &str = "AbsencesDialog";

actions!(absences, [Close]);

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([gpui::KeyBinding::new("escape", Close, Some(CONTEXT))]);
}

pub enum AbsencesEvent {
    /// Entries were written to Redmine: the month shown in the app is out of date.
    EntriesChanged,
    Dismissed,
}

enum State {
    Loading,
    SignedOut { expired: bool },
    SigningIn,
    Hidden(SharedString),
    Failed(SharedString),
    Loaded(LoadedAbsences),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Neutral,
    Primary,
    Pending,
    Warning,
    Error,
}

impl Tone {
    fn colors(self, palette: &Theme) -> (Hsla, Hsla) {
        match self {
            Tone::Neutral => (palette.muted, palette.text_muted),
            Tone::Primary => (palette.accent_soft, palette.on_accent_soft),
            Tone::Pending => (palette.highlight_soft, palette.on_highlight_soft),
            Tone::Warning => (palette.warning_soft, palette.on_warning_soft),
            Tone::Error => (palette.danger_soft, palette.on_danger_soft),
        }
    }
}

/// Everything the dialog needs from the main view.
pub struct AbsencesContext {
    pub lucca: Arc<LuccaClient>,
    pub redmine: Arc<RedmineClient>,
    pub sessions: Arc<SessionStore>,
    pub store: Arc<ConfigStore>,
    pub month: YearMonth,
    pub impersonated: Option<User>,
    /// Kept across openings: finding a colleague in Lucca reads its whole directory.
    pub matches: Arc<Mutex<MatchCache>>,
}

pub struct AbsencesDialog {
    focus_handle: FocusHandle,
    context: AbsencesContext,
    daily_hours: Hours,
    non_working: Vec<IsoDay>,
    state: State,
    targets: AbsenceTargets,
    plans: Vec<(YearMonth, Vec<AbsenceImportItem>)>,
    selected: HashSet<String>,
    previous_statuses: HashMap<String, AbsenceImportStatus>,
    mapping: Option<Entity<AbsenceMapping>>,
    confirming: bool,
    applying: bool,
    outcome: Option<ImportOutcome>,
    targets_save_failed: bool,
    login: Option<LoginWindow>,
    scroll: ScrollHandle,
    tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AbsencesEvent> for AbsencesDialog {}

impl Focusable for AbsencesDialog {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AbsencesDialog {
    pub fn new(
        context: AbsencesContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AbsencesDialog {
        let config = context.store.load();
        let targets = load_targets(context.store.preferences());
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut dialog = AbsencesDialog {
            focus_handle,
            daily_hours: config.daily_hours,
            non_working: config.non_working_iso_days.clone(),
            context,
            state: State::Loading,
            targets,
            plans: Vec::new(),
            selected: HashSet::new(),
            previous_statuses: HashMap::new(),
            mapping: None,
            confirming: false,
            applying: false,
            outcome: None,
            targets_save_failed: false,
            login: None,
            scroll: ScrollHandle::new(),
            tasks: Vec::new(),
            _subscriptions: Vec::new(),
        };
        dialog.load(cx);
        dialog
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.state = State::Loading;
        let lucca = self.context.lucca.clone();
        let redmine = self.context.redmine.clone();
        let matches = self.context.matches.clone();
        let sessions = self.context.sessions.clone();
        let (month, impersonated, non_working) = (
            self.context.month,
            self.context.impersonated.clone(),
            self.non_working.clone(),
        );
        self.tasks.push(cx.spawn(async move |this, cx| {
            let load = cx
                .background_spawn(async move {
                    let session = sessions.load();
                    let mut cache = matches.lock().unwrap().clone();
                    let request = AbsencesRequest {
                        month,
                        impersonated: impersonated.as_ref(),
                        non_working_iso_days: &non_working,
                    };
                    let load =
                        load_absences(&lucca, &redmine, session.as_ref(), &request, &mut cache);
                    *matches.lock().unwrap() = cache;
                    if load == (AbsencesLoad::SignedOut { expired: true }) {
                        sessions.clear();
                    }
                    load
                })
                .await;
            let _ = this.update(cx, |this, cx| this.loaded(load, cx));
        }));
        cx.notify();
    }

    fn loaded(&mut self, load: AbsencesLoad, cx: &mut Context<Self>) {
        let failure = |key: &str, name: Option<&str>, details: Option<&str>| -> SharedString {
            let explanation = match name {
                Some(name) => trf(cx, key, &[name.into()]),
                None => tr(cx, key),
            };
            match details {
                Some(details) => format!("{explanation}\n{details}").into(),
                None => explanation,
            }
        };
        self.state = match load {
            AbsencesLoad::SignedOut { expired } => State::SignedOut { expired },
            AbsencesLoad::NotInLucca { name } => {
                State::Hidden(failure("absence_not_in_lucca", Some(&name), None))
            }
            AbsencesLoad::NotAllowed { name } => {
                State::Hidden(failure("absence_not_allowed", Some(&name), None))
            }
            AbsencesLoad::PeopleUnreadable { name, details } => State::Failed(failure(
                "absence_people_unreadable",
                Some(&name),
                Some(&details),
            )),
            AbsencesLoad::Failed { details } => {
                State::Failed(failure("lucca_error", None, Some(&details)))
            }
            AbsencesLoad::Loaded(loaded) => State::Loaded(loaded),
        };
        self.replan();
        cx.notify();
    }

    fn loaded_absences(&self) -> Option<&LoadedAbsences> {
        match &self.state {
            State::Loaded(loaded) => Some(loaded),
            _ => None,
        }
    }

    fn can_import(&self) -> bool {
        self.loaded_absences()
            .is_some_and(|loaded| loaded.entries.is_some())
    }

    fn replan(&mut self) {
        let Some(loaded) = self.loaded_absences() else {
            self.plans.clear();
            return;
        };
        let entries: &[TimeEntry] = loaded.entries.as_deref().unwrap_or_default();
        let mut unread_types: HashSet<String> = HashSet::new();
        if loaded.leaves_unverified {
            unread_types.extend(
                self.targets
                    .keys()
                    .filter(|key| *key != PUBLIC_HOLIDAY_ACCOUNT)
                    .cloned(),
            );
        }
        if loaded.holidays_unavailable {
            unread_types.insert(PUBLIC_HOLIDAY_ACCOUNT.to_owned());
        }
        let plans: Vec<(YearMonth, Vec<AbsenceImportItem>)> = loaded
            .months
            .iter()
            .map(|month| {
                let month_entries: Vec<TimeEntry> = entries
                    .iter()
                    .filter(|entry| month.month.contains(entry.date))
                    .cloned()
                    .collect();
                let items = plan_absence_import(
                    &month.days,
                    &month_entries,
                    &self.targets,
                    self.daily_hours,
                    &unread_types,
                );
                (month.month, items)
            })
            .collect();
        let all: Vec<AbsenceImportItem> = plans
            .iter()
            .flat_map(|(_, items)| items.iter().cloned())
            .collect();
        self.selected = reconcile_selection(&all, &self.previous_statuses, &self.selected);
        self.previous_statuses = all
            .iter()
            .map(|item| (item.key(), item.status.clone()))
            .collect();
        self.plans = plans;
    }

    fn selected_items(&self) -> Vec<&AbsenceImportItem> {
        self.plans
            .iter()
            .flat_map(|(_, items)| items)
            .filter(|item| item.is_selectable() && self.selected.contains(&item.key()))
            .collect()
    }

    fn exceeding_days(&self) -> BTreeSet<Date> {
        let entries = self
            .loaded_absences()
            .and_then(|loaded| loaded.entries.as_deref())
            .unwrap_or_default();
        days_exceeding_full_day(&self.selected_items(), entries, self.daily_hours)
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let title = tr(cx, "lucca_login_window_title");
        let (login, messages) = match LoginWindow::open(self.context.lucca.base_url(), &title) {
            Ok(opened) => opened,
            Err(error) => {
                self.state = State::Failed(
                    format!("{}\n{error}", tr(cx, "lucca_browser_unavailable")).into(),
                );
                cx.notify();
                return;
            }
        };
        self.login = Some(login);
        self.state = State::SigningIn;
        let lucca = self.context.lucca.clone();
        let sessions = self.context.sessions.clone();
        self.tasks.push(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    match accept_session(&lucca, messages) {
                        SignInOutcome::SignedIn(session) => sessions
                            .save(&session)
                            .map(|()| SignInOutcome::SignedIn(session)),
                        other => Ok(other),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| this.signed_in(outcome, cx));
        }));
        cx.notify();
    }

    fn signed_in(&mut self, outcome: anyhow::Result<SignInOutcome>, cx: &mut Context<Self>) {
        self.login = None;
        match outcome {
            Ok(SignInOutcome::SignedIn(_)) => return self.load(cx),
            Ok(SignInOutcome::Closed) => self.state = State::SignedOut { expired: false },
            Ok(SignInOutcome::BrowserUnavailable(details)) => {
                self.state = State::Failed(
                    format!("{}\n{details}", tr(cx, "lucca_browser_unavailable")).into(),
                )
            }
            Err(error) => {
                self.state =
                    State::Failed(format!("{}\n{error}", tr(cx, "lucca_keychain_error")).into())
            }
        }
        cx.notify();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let sessions = self.context.sessions.clone();
        self.tasks.push(cx.spawn(async move |this, cx| {
            cx.background_spawn(async move { sessions.clear() }).await;
            let _ = this.update(cx, |this, cx| {
                this.state = State::SignedOut { expired: false };
                this.replan();
                cx.notify();
            });
        }));
    }

    pub(crate) fn edit_target(
        &mut self,
        leave_type: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = self.targets.get(&leave_type).cloned();
        let redmine = self.context.redmine.clone();
        let mapping =
            cx.new(|cx| AbsenceMapping::new(leave_type.clone(), initial, redmine, window, cx));
        self._subscriptions.push(cx.subscribe(
            &mapping,
            move |this: &mut Self, _, event: &AbsenceMappingEvent, cx| {
                if let AbsenceMappingEvent::Saved(target) = event {
                    this.targets.insert(leave_type.clone(), target.clone());
                    this.targets_save_failed =
                        save_targets(this.context.store.preferences(), &this.targets).is_err();
                    this.replan();
                }
                this.mapping = None;
                cx.notify();
            },
        ));
        self.mapping = Some(mapping);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn selected_keys(&self) -> Vec<String> {
        self.selected_items()
            .iter()
            .map(|item| item.key())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn mapping(&self) -> Option<Entity<AbsenceMapping>> {
        self.mapping.clone()
    }

    #[cfg(test)]
    pub(crate) fn is_signed_out(&self) -> bool {
        matches!(self.state, State::SignedOut { .. })
    }

    pub(crate) fn import(&mut self, cx: &mut Context<Self>) {
        let items = self.selected_items();
        let conflicts = items.iter().any(|item| {
            matches!(
                item.status,
                AbsenceImportStatus::DifferentHours { .. } | AbsenceImportStatus::Cancelled { .. }
            )
        });
        if conflicts || !self.exceeding_days().is_empty() {
            self.confirming = true;
            cx.notify();
            return;
        }
        self.apply(cx);
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        self.confirming = false;
        self.applying = true;
        let items: Vec<AbsenceImportItem> = self.selected_items().into_iter().cloned().collect();
        let redmine = self.context.redmine.clone();
        let lang = language(cx);
        let skipped = i18n::text(lang, "absence_import_skipped_after_delete");
        self.tasks.push(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let items: Vec<&AbsenceImportItem> = items.iter().collect();
                    apply_absence_import(
                        &redmine,
                        &items,
                        |period| period_label(lang, period),
                        &skipped,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.outcome = Some(outcome);
                this.applying = false;
                cx.emit(AbsencesEvent::EntriesChanged);
                this.load(cx);
            });
        }));
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.applying {
            cx.emit(AbsencesEvent::Dismissed);
        }
    }
}

fn period_label(lang: Language, period: AbsencePeriod) -> String {
    let key = match period {
        AbsencePeriod::FullDay => "absence_full_day",
        AbsencePeriod::Morning => "absence_morning",
        AbsencePeriod::Afternoon => "absence_afternoon",
    };
    i18n::text(lang, key)
}

/// "7,5 h", "8 h": at most two decimals, none when whole, as the Kotlin app's number format.
fn hours_text(hours: Hours, lang: Language) -> String {
    let text = hours.format(lang);
    let whole = text
        .strip_suffix(&format!("{}0", lang.decimal_separator()))
        .unwrap_or(&text);
    format!("{whole} h")
}

fn month_label(month: YearMonth, lang: Language) -> String {
    let name = i18n::month_name(lang, month.month, true);
    let mut chars = name.chars();
    let capitalized: String = chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    format!("{capitalized} {}", month.year)
}

fn short_date(date: Date, lang: Language) -> String {
    format!(
        "{} {} {}",
        i18n::weekday_name(lang, iso_day(date), false),
        date.day(),
        i18n::month_name(lang, date.month(), false)
    )
}

impl AbsencesDialog {
    fn status_presentation(
        &self,
        item: &AbsenceImportItem,
        lang: Language,
        cx: &Context<Self>,
    ) -> (SharedString, Tone, IconName, Option<SharedString>) {
        let h = |hours: Hours| -> Arg { hours_text(hours, lang).into() };
        let daily = self.daily_hours;
        match &item.status {
            AbsenceImportStatus::ToAdd if item.slots.iter().all(|slot| slot.is_confirmed) => (
                tr(cx, "absence_badge_to_add"),
                Tone::Primary,
                IconName::Plus,
                None,
            ),
            AbsenceImportStatus::ToAdd => (
                tr(cx, "absence_badge_pending"),
                Tone::Pending,
                IconName::Hourglass,
                Some(tr(cx, "absence_status_pending")),
            ),
            AbsenceImportStatus::AlreadyEntered => (
                tr(cx, "absence_badge_entered"),
                Tone::Neutral,
                IconName::Check,
                None,
            ),
            AbsenceImportStatus::Overbooked {
                other_hours,
                other_absence_hours,
                cancelled_hours,
            } => {
                let detail = if *cancelled_hours > Hours::ZERO {
                    trf(
                        cx,
                        "absence_status_overbooked_by_cancelled",
                        &[h(*cancelled_hours), h(item.kept_hours)],
                    )
                } else if *other_absence_hours > Hours::ZERO {
                    trf(
                        cx,
                        "absence_status_overbooked_with_absences",
                        &[h(*other_hours), h(*other_absence_hours), h(daily)],
                    )
                } else {
                    trf(
                        cx,
                        "absence_status_overbooked",
                        &[h(*other_hours), h(item.kept_hours)],
                    )
                };
                (
                    tr(cx, "absence_badge_overbooked"),
                    Tone::Warning,
                    IconName::TriangleAlert,
                    Some(detail),
                )
            }
            AbsenceImportStatus::DifferentHours {
                existing,
                exceeds_day,
            } => {
                let detail = trf(
                    cx,
                    "absence_status_different",
                    &[h(existing.hours), h(item.hours)],
                );
                let detail: SharedString = if !exceeds_day {
                    detail
                } else if item.kept_hours < item.hours {
                    format!(
                        "{detail}. {}",
                        trf(
                            cx,
                            "absence_status_exceeds_day",
                            &[h(item.kept_hours), h(daily)]
                        )
                    )
                    .into()
                } else {
                    format!(
                        "{detail}. {}",
                        trf(cx, "absence_status_capped", &[h(daily)])
                    )
                    .into()
                };
                (
                    tr(cx, "absence_badge_different"),
                    Tone::Warning,
                    IconName::ArrowLeftRight,
                    Some(detail),
                )
            }
            AbsenceImportStatus::Ambiguous { existing_hours } => (
                tr(cx, "absence_badge_ambiguous"),
                Tone::Error,
                IconName::CircleAlert,
                Some(trf(cx, "absence_status_ambiguous", &[h(*existing_hours)])),
            ),
            AbsenceImportStatus::Cancelled { .. } => (
                tr(cx, "absence_badge_cancelled"),
                Tone::Error,
                IconName::CircleX,
                Some(tr(cx, "absence_status_cancelled")),
            ),
            AbsenceImportStatus::Unmapped => {
                let leave_type = item
                    .slots
                    .first()
                    .map(|slot| slot.account_name.clone())
                    .unwrap_or_default();
                (
                    tr(cx, "absence_badge_unmapped"),
                    Tone::Warning,
                    IconName::Unlink,
                    Some(trf(cx, "absence_status_unmapped", &[leave_type.into()])),
                )
            }
        }
    }

    fn item_label(item: &AbsenceImportItem, lang: Language) -> String {
        match &item.status {
            AbsenceImportStatus::Cancelled { existing } => existing
                .comments
                .clone()
                .filter(|comments| !comments.trim().is_empty())
                .unwrap_or_else(|| format!("#{} {}", existing.issue.id, existing.issue.subject)),
            _ => item
                .slots
                .iter()
                .map(|slot| {
                    format!(
                        "{} · {}",
                        slot.account_name,
                        period_label(lang, slot.period)
                    )
                })
                .collect::<Vec<_>>()
                .join(" + "),
        }
    }
}

fn banner(icon: IconName, text: impl Into<SharedString>, tone: Tone, palette: &Theme) -> Div {
    let (background, foreground) = tone.colors(palette);
    div()
        .flex()
        .items_start()
        .gap_2()
        .px_3()
        .py_2()
        .rounded(RADIUS_MD)
        .bg(background)
        .text_color(foreground)
        .text_sm()
        .child(div().flex_none().pt(px(2.)).child(Icon::new(icon).small()))
        .child(div().flex_1().min_w_0().child(text.into()))
}

fn chip(text: impl Into<SharedString>, tone: Tone, palette: &Theme) -> Div {
    let (background, foreground) = tone.colors(palette);
    div()
        .flex_none()
        .px_2()
        .py(px(2.))
        .rounded(RADIUS_SM)
        .bg(background)
        .text_color(foreground)
        .text_xs()
        .child(text.into())
}

fn table(palette: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(RADIUS_LG)
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
}

fn row_divider(palette: &Theme) -> Div {
    div().h(px(1.)).bg(palette.border)
}

fn column_header(text: impl Into<SharedString>, palette: &Theme) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.text_muted)
        .child(text.into())
}

const CHECK_COLUMN: f32 = 32.;
const DATE_COLUMN: f32 = 96.;
const STATUS_COLUMN: f32 = 150.;
const HOURS_COLUMN: f32 = 64.;

impl AbsencesDialog {
    fn render_header(&self, palette: &Theme, cx: &mut Context<Self>) -> Div {
        let lang = language(cx);
        let subtitle = match self.loaded_absences() {
            Some(loaded) => {
                let (first, last) = (
                    loaded.months.first().map(|m| m.month),
                    loaded.months.last().map(|m| m.month),
                );
                match (first, last) {
                    (Some(first), Some(last)) => trf(
                        cx,
                        "absence_dialog_subtitle",
                        &[
                            month_label(first, lang).into(),
                            month_label(last, lang).into(),
                        ],
                    ),
                    _ => tr(cx, "absence_dialog_subtitle_short"),
                }
            }
            None => tr(cx, "absence_dialog_subtitle_short"),
        };
        let show_logout = matches!(self.state, State::Loaded(_) | State::Failed(_));
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(40.))
                    .rounded_full()
                    .bg(palette.accent_soft)
                    .text_color(palette.on_accent_soft)
                    .child(Icon::new(IconName::TreePalm)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(dialog_title(tr(cx, "absence_dialog_title")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(subtitle),
                    ),
            )
            .when(show_logout, |header| {
                header.child(button(
                    "lucca-logout",
                    format!("⎋ {}", tr(cx, "lucca_logout")),
                    ButtonKind::Text,
                    !self.applying,
                    cx.listener(|this, _, _, cx| this.sign_out(cx)),
                ))
            })
    }

    fn centered(content: impl IntoIterator<Item = gpui::AnyElement>) -> Div {
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_8()
            .children(content)
    }

    fn state_icon(name: IconName, color: Hsla) -> gpui::AnyElement {
        Icon::new(name)
            .size_8()
            .text_color(color)
            .into_any_element()
    }

    fn state_text(text: SharedString, palette: &Theme) -> gpui::AnyElement {
        div()
            .max_w(px(420.))
            .text_sm()
            .text_center()
            .text_color(palette.text_muted)
            .child(text)
            .into_any_element()
    }

    fn render_body(&mut self, palette: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        match &self.state {
            State::Loading => Self::centered([
                Spinner::new().color(palette.accent).into_any_element(),
                Self::state_text(tr(cx, "absence_loading"), palette),
            ])
            .into_any_element(),
            State::SigningIn => Self::centered([
                Spinner::new().color(palette.accent).into_any_element(),
                Self::state_text(tr(cx, "lucca_login_in_progress"), palette),
            ])
            .into_any_element(),
            State::SignedOut { expired } => {
                let prompt = if *expired {
                    tr(cx, "lucca_session_expired")
                } else {
                    tr(cx, "lucca_login_prompt")
                };
                Self::centered([
                    Self::state_icon(IconName::LogIn, palette.accent),
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr(cx, "lucca_signed_out_title"))
                        .into_any_element(),
                    Self::state_text(prompt, palette),
                    button(
                        "lucca-login",
                        tr(cx, "lucca_login"),
                        ButtonKind::Filled,
                        true,
                        cx.listener(|this, _, _, cx| this.sign_in(cx)),
                    )
                    .into_any_element(),
                ])
                .into_any_element()
            }
            State::Hidden(message) => Self::centered([
                Self::state_icon(IconName::UserX, palette.text_muted),
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(cx, "absence_hidden_title"))
                    .into_any_element(),
                Self::state_text(message.clone(), palette),
            ])
            .into_any_element(),
            State::Failed(message) => div()
                .p_6()
                .child(banner(
                    IconName::TriangleAlert,
                    message.clone(),
                    Tone::Error,
                    palette,
                ))
                .into_any_element(),
            State::Loaded(_) => self.render_loaded(palette, cx),
        }
    }

    fn render_loaded(&mut self, palette: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let lang = language(cx);
        let Some(loaded) = self.loaded_absences() else {
            return div().into_any_element();
        };
        let mut banners: Vec<Div> = Vec::new();
        if let Some(name) = &loaded.owner_name {
            banners.push(banner(
                IconName::Users,
                trf(cx, "absence_for_user", &[name.clone().into()]),
                Tone::Neutral,
                palette,
            ));
        }
        if let Some(outcome) = &self.outcome {
            let mut text = trf(
                cx,
                "absence_import_done",
                &[
                    outcome.added.into(),
                    outcome.updated.into(),
                    outcome.deleted.into(),
                ],
            )
            .to_string();
            if !outcome.failures.is_empty() {
                text += &format!(
                    " · {}",
                    trf(
                        cx,
                        "absence_import_failed",
                        &[outcome.failures.len().into()]
                    )
                );
                for failure in &outcome.failures {
                    text += &format!("\n{failure}");
                }
            }
            let (icon, tone) = if outcome.failures.is_empty() {
                (IconName::CircleCheck, Tone::Primary)
            } else {
                (IconName::TriangleAlert, Tone::Error)
            };
            banners.push(banner(icon, text, tone, palette));
        }
        if self.targets_save_failed {
            banners.push(banner(
                IconName::TriangleAlert,
                tr(cx, "absence_targets_save_error"),
                Tone::Error,
                palette,
            ));
        }
        if loaded.holidays_unavailable {
            banners.push(banner(
                IconName::CalendarX,
                tr(cx, "absence_holidays_unavailable"),
                Tone::Warning,
                palette,
            ));
        }
        if loaded.leaves_unverified {
            let name = loaded.owner_name.clone().unwrap_or_default();
            banners.push(banner(
                IconName::Eye,
                trf(cx, "absence_leaves_unverified", &[name.into()]),
                Tone::Warning,
                palette,
            ));
        }
        if loaded.entries.is_none() {
            banners.push(banner(
                IconName::CloudOff,
                tr(cx, "absence_import_redmine_unavailable"),
                Tone::Warning,
                palette,
            ));
        }
        let leave_types: Vec<String> = loaded
            .months
            .iter()
            .flat_map(|month| {
                month
                    .days
                    .iter()
                    .flat_map(|day| day.slots.iter().map(|slot| slot.account_name.clone()))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let can_import = self.can_import();
        let types_table = (can_import && !leave_types.is_empty())
            .then(|| self.render_leave_types(&leave_types, palette, cx));
        let months: Vec<gpui::AnyElement> = self
            .plans
            .clone()
            .into_iter()
            .map(|(month, items)| self.render_month(month, &items, can_import, lang, palette, cx))
            .collect();
        div()
            .id("absences-body")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .px_6()
                    .py_5()
                    .children(banners)
                    .children(types_table)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr(cx, "absence_months_title")),
                            )
                            .children(months),
                    ),
            )
            .into_any_element()
    }

    fn render_leave_types(
        &self,
        leave_types: &[String],
        palette: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let header = div()
            .flex()
            .items_center()
            .px_4()
            .py_2()
            .child(column_header(tr(cx, "absence_col_type"), palette).w(px(180.)))
            .child(column_header(tr(cx, "absence_col_issue"), palette).flex_1())
            .child(column_header(tr(cx, "absence_col_activity"), palette).w(px(150.)))
            .child(div().w(px(112.)));
        let rows: Vec<gpui::AnyElement> = leave_types
            .iter()
            .enumerate()
            .flat_map(|(index, leave_type)| {
                let target = self.targets.get(leave_type);
                let edited = leave_type.clone();
                let description = match target {
                    None => div()
                        .flex_1()
                        .text_sm()
                        .text_color(palette.on_warning_soft)
                        .child(format!("⛓ {}", tr(cx, "absence_type_unmapped"))),
                    Some(target) => div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .pr_2()
                                .child(div().text_sm().truncate().child(format!(
                                    "#{} {}",
                                    target.issue_id, target.issue_subject
                                )))
                                .child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(palette.text_muted)
                                        .child(target.project_name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w(px(150.))
                                .text_sm()
                                .truncate()
                                .child(target.activity_name.clone()),
                        ),
                };
                let (label, kind) = if target.is_none() {
                    (tr(cx, "absence_type_map"), ButtonKind::Outlined)
                } else {
                    (tr(cx, "absence_type_edit"), ButtonKind::Text)
                };
                [
                    row_divider(palette).into_any_element(),
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(52.))
                        .px_4()
                        .child(
                            div()
                                .w(px(180.))
                                .pr_2()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(leave_type.clone()),
                        )
                        .child(description)
                        .child(div().w(px(112.)).flex().justify_end().child(button(
                            ("map-type", index),
                            label,
                            kind,
                            !self.applying,
                            cx.listener(move |this, _, window, cx| {
                                this.edit_target(edited.clone(), window, cx)
                            }),
                        )))
                        .into_any_element(),
                ]
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(cx, "absence_types_title")),
            )
            .child(table(palette).child(header).children(rows))
    }

    fn render_month(
        &self,
        month: YearMonth,
        items: &[AbsenceImportItem],
        can_import: bool,
        lang: Language,
        palette: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let bulk: Vec<String> = items
            .iter()
            .filter(|item| item.is_selected_by_default())
            .map(|item| item.key())
            .collect();
        let chosen = bulk
            .iter()
            .filter(|key| self.selected.contains(*key))
            .count();
        let (all_checked, some_checked) = (chosen == bulk.len(), chosen > 0 && chosen < bulk.len());
        let mut header = div().flex().items_center().min_h(px(52.)).px_4();
        if can_import {
            let keys = bulk.clone();
            header = header.child(div().w(px(CHECK_COLUMN)).when(!bulk.is_empty(), |cell| {
                cell.child(
                    Checkbox::new(("month-check", month.month as usize))
                        .checked(all_checked)
                        .indeterminate(some_checked)
                        .tab_stop(false)
                        .on_click(cx.listener(move |this, _: &bool, _, cx| {
                            let all = keys.iter().all(|key| this.selected.contains(key));
                            for key in &keys {
                                if all {
                                    this.selected.remove(key);
                                } else {
                                    this.selected.insert(key.clone());
                                }
                            }
                            cx.notify();
                        })),
                )
            }));
        }
        header = header.child(
            div()
                .flex_1()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(month_label(month, lang)),
        );
        if can_import {
            let to_add = items
                .iter()
                .filter(|item| item.status == AbsenceImportStatus::ToAdd)
                .count();
            let entered = items
                .iter()
                .filter(|item| item.status == AbsenceImportStatus::AlreadyEntered)
                .count();
            let to_review = items.len() - to_add - entered;
            header = header.child(
                div()
                    .flex()
                    .gap_1()
                    .when(to_add > 0, |chips| {
                        chips.child(chip(
                            trf(cx, "absence_count_to_add", &[to_add.into()]),
                            Tone::Primary,
                            palette,
                        ))
                    })
                    .when(entered > 0, |chips| {
                        chips.child(chip(
                            trf(cx, "absence_count_entered", &[entered.into()]),
                            Tone::Neutral,
                            palette,
                        ))
                    })
                    .when(to_review > 0, |chips| {
                        chips.child(chip(
                            trf(cx, "absence_count_to_review", &[to_review.into()]),
                            Tone::Warning,
                            palette,
                        ))
                    }),
            );
        }
        let mut section = table(palette).child(header);
        if items.is_empty() {
            return section
                .child(row_divider(palette))
                .child(
                    div()
                        .px_4()
                        .py_4()
                        .text_sm()
                        .text_color(palette.text_muted)
                        .child(tr(cx, "lucca_no_absences")),
                )
                .into_any_element();
        }
        section = section.child(row_divider(palette)).child(
            div()
                .flex()
                .items_center()
                .px_4()
                .py(px(6.))
                .bg(palette.surface)
                .when(can_import, |row| row.child(div().w(px(CHECK_COLUMN))))
                .child(column_header(tr(cx, "absence_col_date"), palette).w(px(DATE_COLUMN)))
                .child(column_header(tr(cx, "absence_col_absence"), palette).flex_1())
                .when(can_import, |row| {
                    row.child(
                        column_header(tr(cx, "absence_col_status"), palette).w(px(STATUS_COLUMN)),
                    )
                })
                .child(
                    column_header(tr(cx, "absence_col_hours"), palette)
                        .w(px(HOURS_COLUMN))
                        .text_right(),
                ),
        );
        for item in items {
            section = section
                .child(row_divider(palette))
                .child(self.render_item(item, can_import, lang, palette, cx));
        }
        section.into_any_element()
    }

    fn render_item(
        &self,
        item: &AbsenceImportItem,
        can_import: bool,
        lang: Language,
        palette: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let key = item.key();
        let selectable = can_import && item.is_selectable();
        let checked = self.selected.contains(&key);
        let (badge, tone, icon, detail) = self.status_presentation(item, lang, cx);
        let dimmed = can_import && item.status == AbsenceImportStatus::AlreadyEntered;
        let text_color = if dimmed {
            palette.text_muted
        } else {
            palette.text
        };
        let hours = format!(
            "{}{}",
            if item.is_deletion() { "−" } else { "" },
            hours_text(item.hours, lang)
        );
        let toggled = key.clone();
        let check_id = key.clone();
        let (badge_bg, badge_fg) = tone.colors(palette);
        div()
            .id(gpui::ElementId::Name(key.into()))
            .flex()
            .items_center()
            .min_h(px(52.))
            .px_4()
            .py(px(6.))
            .text_color(text_color)
            .when(selectable, |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.selected.remove(&toggled) {
                            this.selected.insert(toggled.clone());
                        }
                        cx.notify();
                    }))
            })
            .when(can_import, |row| {
                row.child(div().w(px(CHECK_COLUMN)).when(selectable, |cell| {
                    // The row toggles the item: the box only shows its state.
                    cell.child(
                        Checkbox::new(SharedString::from(format!("check-{check_id}")))
                            .checked(checked)
                            .tab_stop(false),
                    )
                }))
            })
            .child(
                div()
                    .w(px(DATE_COLUMN))
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(short_date(item.date, lang)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .pr_3()
                    .gap(px(2.))
                    .child(div().text_sm().child(Self::item_label(item, lang)))
                    .when_some(detail.filter(|_| can_import), |cell, detail| {
                        cell.child(div().text_xs().text_color(palette.text_muted).child(detail))
                    }),
            )
            .when(can_import, |row| {
                row.child(
                    div().w(px(STATUS_COLUMN)).child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py(px(3.))
                            .rounded(RADIUS_SM)
                            .bg(badge_bg)
                            .text_color(badge_fg)
                            .text_xs()
                            .whitespace_nowrap()
                            .child(Icon::new(icon).xsmall())
                            .child(badge),
                    ),
                )
            })
            .child(
                div()
                    .w(px(HOURS_COLUMN))
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_right()
                    .child(hours),
            )
            .into_any_element()
    }

    fn render_footer(&self, palette: &Theme, cx: &mut Context<Self>) -> Div {
        let lang = language(cx);
        let can_import = self.can_import();
        let show_import = can_import
            && self
                .plans
                .iter()
                .flat_map(|(_, items)| items)
                .any(|item| item.is_selectable());
        let mut footer = div().flex().items_center().gap_2();
        if !show_import {
            return footer.child(div().flex_1()).child(button(
                "absences-close",
                tr(cx, "close"),
                ButtonKind::Outlined,
                true,
                cx.listener(|this, _, _, cx| this.dismiss(cx)),
            ));
        }
        let selected = self.selected_items();
        let (deletions, writes): (Vec<&AbsenceImportItem>, Vec<&AbsenceImportItem>) =
            selected.iter().partition(|item| item.is_deletion());
        let hours_of = |items: &[&AbsenceImportItem]| {
            hours_text(items.iter().map(|item| item.hours).sum(), lang)
        };
        let mut parts: Vec<String> = Vec::new();
        if !writes.is_empty() {
            parts.push(
                trf(
                    cx,
                    "absence_selection_summary",
                    &[writes.len().into(), hours_of(&writes).into()],
                )
                .to_string(),
            );
        }
        if !deletions.is_empty() {
            parts.push(
                trf(
                    cx,
                    "absence_selection_deletions",
                    &[deletions.len().into(), hours_of(&deletions).into()],
                )
                .to_string(),
            );
        }
        let summary = if parts.is_empty() {
            tr(cx, "absence_selection_empty").to_string()
        } else {
            parts.join(" · ")
        };
        let import_label = if self.applying {
            tr(cx, "absence_import_running")
        } else {
            tr(cx, "absence_import_action")
        };
        footer = footer
            .child(
                div()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child(summary),
            )
            .child(div().flex_1())
            .child(button(
                "absences-close",
                tr(cx, "close"),
                ButtonKind::Outlined,
                !self.applying,
                cx.listener(|this, _, _, cx| this.dismiss(cx)),
            ))
            .child(button(
                "absences-import",
                import_label,
                ButtonKind::Filled,
                !selected.is_empty() && !self.applying,
                cx.listener(|this, _, _, cx| this.import(cx)),
            ));
        footer
    }

    fn render_confirm(&self, palette: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.confirming {
            return None;
        }
        let lang = language(cx);
        let selected = self.selected_items();
        let replaced = selected
            .iter()
            .filter(|item| matches!(item.status, AbsenceImportStatus::DifferentHours { .. }))
            .count();
        let deleted = selected.iter().filter(|item| item.is_deletion()).count();
        let exceeding = self.exceeding_days().len();
        let mut lines: Vec<String> = Vec::new();
        if replaced > 0 {
            lines.push(trf(cx, "absence_confirm_replaced", &[replaced.into()]).to_string());
        }
        if deleted > 0 {
            lines.push(trf(cx, "absence_confirm_deleted", &[deleted.into()]).to_string());
        }
        if exceeding > 0 {
            lines.push(
                trf(
                    cx,
                    "absence_confirm_overbooked",
                    &[hours_text(self.daily_hours, lang).into(), exceeding.into()],
                )
                .to_string(),
            );
        }
        Some(modal(
            "absence-confirm",
            460.,
            palette,
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::TriangleAlert).text_color(palette.warning))
                        .child(dialog_title(tr(cx, "absence_confirm_title"))),
                )
                .child(div().text_sm().child(lines.join("\n")))
                .child(dialog_actions([
                    button(
                        "absence-confirm-cancel",
                        tr(cx, "cancel"),
                        ButtonKind::Outlined,
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.confirming = false;
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                    button(
                        "absence-confirm-go",
                        tr(cx, "absence_confirm_action"),
                        ButtonKind::Filled,
                        true,
                        cx.listener(|this, _, _, cx| this.apply(cx)),
                    )
                    .into_any_element(),
                ])),
        ))
    }
}

impl Render for AbsencesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme(cx);
        let body = self.render_body(&palette, cx);
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &Close, _, cx| {
                if this.confirming {
                    this.confirming = false;
                    cx.notify();
                } else if this.mapping.is_none() {
                    this.dismiss(cx);
                }
            }))
            .flex()
            .flex_col()
            .min_h_0()
            .child(div().pb_4().child(self.render_header(&palette, cx)))
            .child(row_divider(&palette))
            .child(div().h(px(560.)).flex_shrink(1.).min_h_0().child(body))
            .child(row_divider(&palette))
            .child(div().pt_4().child(self.render_footer(&palette, cx)))
            .children(
                self.mapping
                    .clone()
                    .map(|mapping| modal("absence-mapping", 500., &palette, mapping)),
            )
            .children(self.render_confirm(&palette, cx))
    }
}
