mod accounts;
mod remotes;

pub use accounts::account_line;

use std::{collections::BTreeMap, iter, mem::replace, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, Bounds, Context, ElementId, Entity, FocusHandle,
    Focusable as _, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled, Subscription, TestSupportExt as _, Window, WindowBounds, WindowOptions,
    base::{Tabs, TestTextExt as _},
    component::{
        IconName, Sizable as _,
        checkbox::Checkbox,
        h_flex,
        input::{Escape, Input, InputEvent, InputState, NumberInput},
        scroll::ScrollableElement as _,
        searchable_list::SearchableVec,
        select::{Select, SelectEvent, SelectState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, size,
};
use rever_core::{
    Control, Core, Page, ProjectLoad, REGISTRY, Scope, Setting, SettingKey, SettingSpec, Settings,
    State, UiMsg, settings_pages, settings_rows, settings_search,
};
use rever_ui::{
    Palette, icon_button, outline_button, page_tab, panel_title, segment_button, segment_group,
    setting_row, title_bar, window_controls,
};

use crate::{targets::display_text, workspace::opened_project};
use accounts::AccountsForm;
use remotes::RemotesForm;

const WIDTH: f32 = 820.;
const HEIGHT: f32 = 640.;
const MIN_WIDTH: f32 = 640.;
const MIN_HEIGHT: f32 = 420.;
const BAR_PADDING_X: f32 = 14.;
const BAR_PADDING_Y: f32 = 10.;
const BAR_GAP: f32 = 8.;
const RADIUS: f32 = 5.;
const FIELD_HEIGHT: f32 = 28.;
const FIELD_WIDTH: f32 = 240.;
const FIELD_PADDING_X: f32 = 9.;
const HEADING_SIZE: f32 = 14.;
const HEADING_MARGIN_TOP: f32 = 28.;
const HEADING_MARGIN_BOTTOM: f32 = 4.;
const ERROR_SIZE: f32 = 12.;
const ERROR_MARGIN_TOP: f32 = 16.;
const CONNECT_PADDING_Y: f32 = 16.;
const SEARCH_PADDING_X: f32 = 9.;
const NOTICES_PADDING_Y: f32 = 4.;
const NOTICES_MAX_HEIGHT: f32 = 120.;
const NOTICE_TEXT_SIZE: f32 = 12.;
const NAV_WIDTH: f32 = 190.;
const NAV_PADDING_X: f32 = 8.;
const NAV_PADDING_Y: f32 = 10.;
const NAV_GAP: f32 = 2.;
const PAGE_PADDING_X: f32 = 32.;
const PAGE_PADDING_TOP: f32 = 8.;
const PAGE_PADDING_BOTTOM: f32 = 24.;
const PAGE_TITLE_SIZE: f32 = 15.;
const PAGE_TITLE_MARGIN_TOP: f32 = 12.;
const PAGE_TITLE_MARGIN_BOTTOM: f32 = 6.;
const NO_MATCH_PADDING: f32 = 16.;
const CONTROLS_GAP: f32 = 6.;
const SELECT_WIDTH: f32 = 160.;
const SELECT_PADDING_LEFT: f32 = 9.;
const SELECT_PADDING_RIGHT: f32 = 8.;
const FONT_MENU_WIDTH: f32 = 260.;
const NUMBER_WIDTH: f32 = 90.;
// the kit draws a number field's text at this share of its size
const NUMBER_TEXT_SCALE: f32 = 0.875;
const LINE_HEIGHT: f32 = 1.4;

gpui_kit::actions!(rever, [OpenSettings, CloseSettings]);

pub fn settings_window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(WIDTH), px(HEIGHT)),
            cx,
        ))),
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..rever_ui::window_options("rever", "Settings", cx)
    }
}

fn project_key(state: &State) -> Option<String> {
    let (_, repo) = opened_project(state)?;
    Some(repo.path.to_string_lossy().into_owned())
}

fn project_name(state: &State) -> Option<SharedString> {
    let (_, repo) = opened_project(state)?;
    let name = repo.path.file_name().unwrap_or(repo.path.as_os_str());
    Some(display_text(&name.to_string_lossy()))
}

fn is_opening(state: &State) -> bool {
    state.projects.iter().any(|project| {
        Some(project.project_id) == state.active_project_id
            && matches!(project.load, ProjectLoad::Loading { .. })
    })
}

fn select_label(value: &Setting) -> SharedString {
    match value {
        Setting::UiFont(font) | Setting::CodeFont(font) if font.is_empty() => "System".into(),
        Setting::UiFont(font) | Setting::CodeFont(font) => font.clone().into(),
        _ => REGISTRY
            .iter()
            .filter_map(|spec| match spec.control {
                Control::Choice(choices) => Some(choices),
                _ => None,
            })
            .flatten()
            .find(|(_, choice)| choice == value)
            .map(|&(label, _)| label.into())
            .unwrap_or_default(),
    }
}

fn select_field(
    spec: &'static SettingSpec,
    items: Vec<SharedString>,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> (Field, Subscription) {
    let searchable = matches!(spec.control, Control::Font(_));
    let select = cx.new(|cx| {
        SelectState::new(SearchableVec::new(items), None, window, cx).searchable(searchable)
    });
    let subscription = cx.subscribe_in(
        &select,
        window,
        move |this, _, event: &SelectEvent<SearchableVec<SharedString>>, _, _| {
            let SelectEvent::Confirm(Some(label)) = event else {
                return;
            };
            let setting = match spec.control {
                Control::Choice(choices) => choices
                    .iter()
                    .find(|(choice, _)| *choice == label.as_ref())
                    .map(|(_, setting)| setting.clone()),
                Control::Font(make) if label.as_ref() == "System" => Some(make(String::new())),
                Control::Font(make) => Some(make(label.to_string())),
                _ => None,
            };
            if let Some(setting) = setting {
                this.commit(setting);
            }
        },
    );
    (Field::Select(select), subscription)
}

fn number_field(
    key: SettingKey,
    min: u16,
    max: u16,
    make: fn(u16) -> Setting,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> (Field, Subscription) {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .min(f64::from(min))
            .max(f64::from(max))
    });
    let subscription = cx.subscribe_in(
        &input,
        window,
        move |this, input, event: &InputEvent, window, cx| {
            let number = input.read(cx).value().parse::<u16>();
            match event {
                InputEvent::Change => {
                    if let Ok(number) = number
                        && (min..=max).contains(&number)
                    {
                        this.commit(make(number));
                    }
                }
                InputEvent::Blur if number.is_err() => {
                    this.fill(&this.shown().get(key), window, cx)
                }
                _ => {}
            }
        },
    );
    (Field::Number(input), subscription)
}

type RowFocus = Vec<(FocusHandle, Subscription)>;

// one handle per child of the page, so that Tab into a row scrolls to it
fn grow_focus(
    row_focus: &mut RowFocus,
    needed: usize,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    while row_focus.len() < needed {
        let child = row_focus.len() + 1;
        let focus = cx.focus_handle();
        let subscription = cx.on_focus_in(&focus, window, move |_, window, cx| {
            // a click focuses the row too: scrolling then would lose the click
            if window.last_input_was_keyboard() {
                cx.defer_in(window, move |this, _, cx| {
                    this.scroll.scroll_to_item(child);
                    cx.notify();
                });
            }
        });
        row_focus.push((focus, subscription));
    }
}

fn field(
    input: &Entity<InputState>,
    id: &'static str,
    label: &'static str,
    readonly: bool,
    palette: Palette,
) -> impl IntoElement + use<> {
    div()
        .flex_none()
        .w(px(FIELD_WIDTH))
        .h(px(FIELD_HEIGHT))
        .child(Styled::h(
            Input::new(input)
                .id(id)
                .aria_label(label)
                .readonly(readonly)
                .px(px(FIELD_PADDING_X))
                .py_0()
                .text_base()
                .rounded(px(RADIUS))
                .bg(palette.editor),
            px(FIELD_HEIGHT),
        ))
}

fn form_heading(text: &'static str) -> AnyElement {
    div()
        .flex_none()
        .mt(px(HEADING_MARGIN_TOP))
        .mb(px(HEADING_MARGIN_BOTTOM))
        .text_size(px(HEADING_SIZE))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
        .into_any_element()
}

fn form_error(id: impl Into<ElementId>, text: SharedString, palette: Palette) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .flex_none()
        .mt(px(ERROR_MARGIN_TOP))
        .child(
            div()
                .text_size(px(ERROR_SIZE))
                .text_color(palette.error)
                .child(text.clone())
                .test_text(text),
        )
        .into_any_element()
}

enum Field {
    Toggle,
    Select(Entity<SelectState<SearchableVec<SharedString>>>),
    Number(Entity<InputState>),
}

struct Row {
    field: Field,
    // not a tab stop: it only tells that the focus is in the row
    focus: FocusHandle,
}

pub struct SettingsView {
    core: Arc<Core>,
    state: Arc<State>,
    scope: Scope,
    page: Page,
    search: Entity<InputState>,
    rows: BTreeMap<SettingKey, Row>,
    scroll: ScrollHandle,
    accounts: AccountsForm,
    remotes: RemotesForm,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(core: Arc<Core>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut receiver = core.state();
        let state = receiver.borrow().clone();

        cx.spawn_in(window, async move |this, cx| {
            while receiver.changed().await.is_ok() {
                let state = receiver.borrow_and_update().clone();
                if this
                    .update_in(cx, |this, window, cx| this.set_state(state, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        search.focus_handle(cx).focus(window, cx);

        let mut subscriptions = vec![
            cx.observe_window_activation(window, |this, window, _| {
                if window.is_window_active() {
                    this.core.send(UiMsg::ReloadSettings);
                }
            }),
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.scroll.set_offset(Default::default());
                    cx.notify();
                }
            }),
            // focus listeners run after the frame is drawn, so what they change asks for another
            cx.on_focus_lost(window, |_, window, cx| {
                cx.defer_in(window, |this, window, cx| {
                    this.search.focus_handle(cx).focus(window, cx);
                    cx.notify();
                });
            }),
        ];

        let fonts: Vec<SharedString> = iter::once("System".into())
            .chain(
                cx.text_system()
                    .all_font_names()
                    .into_iter()
                    .map(Into::into),
            )
            .collect();
        let mut rows = BTreeMap::new();
        for spec in &REGISTRY {
            let key = spec.key;
            let (field, subscription) = match spec.control {
                Control::Toggle(_) => (Field::Toggle, None),
                Control::Choice(choices) => {
                    let items = choices.iter().map(|&(label, _)| label.into()).collect();
                    let (field, subscription) = select_field(spec, items, window, cx);
                    (field, Some(subscription))
                }
                Control::Font(_) => {
                    let (field, subscription) = select_field(spec, fonts.clone(), window, cx);
                    (field, Some(subscription))
                }
                Control::Number { min, max, make } => {
                    let (field, subscription) = number_field(key, min, max, make, window, cx);
                    (field, Some(subscription))
                }
            };
            subscriptions.extend(subscription);

            let focus = cx.focus_handle();
            subscriptions.push(cx.on_focus_in(&focus, window, move |_, window, cx| {
                // a select takes the focus on mouse down: scrolling then would lose the click
                if window.last_input_was_keyboard() {
                    cx.defer_in(window, move |this, _, cx| this.reveal(key, cx));
                }
            }));
            rows.insert(key, Row { field, focus });
        }

        let (accounts, account_subscriptions) = AccountsForm::new(window, cx);
        subscriptions.extend(account_subscriptions);
        let (remotes, remote_subscriptions) = RemotesForm::new(window, cx);
        subscriptions.extend(remote_subscriptions);

        let mut this = Self {
            core,
            state,
            scope: Scope::User,
            page: Page::Appearance,
            search,
            rows,
            scroll: ScrollHandle::new(),
            accounts,
            remotes,
            _subscriptions: subscriptions,
        };
        this.sync(None, window, cx);
        let old = this.state.clone();
        this.accounts_changed(&old, window, cx);
        this.remotes_changed(&old, window, cx);
        this
    }

    fn set_state(&mut self, state: Arc<State>, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown();
        let old = replace(&mut self.state, state);

        // a project that is still opening keeps the scope: the next state brings its values
        if self.scope == Scope::Project
            && project_key(&self.state).is_none()
            && !is_opening(&self.state)
        {
            self.scope = Scope::User;
        }

        let state = &self.state;
        if !Arc::ptr_eq(&old.settings, &state.settings)
            || !Arc::ptr_eq(&old.project_settings, &state.project_settings)
            || !Arc::ptr_eq(&old.notices, &state.notices)
            || !Arc::ptr_eq(&old.projects, &state.projects)
            || old.active_project_id != state.active_project_id
        {
            self.sync(Some(&shown), window, cx);
            cx.notify();
        }

        if old.account_check != self.state.account_check
            || !Arc::ptr_eq(&old.settings, &self.state.settings)
        {
            self.accounts_changed(&old, window, cx);
        }

        if old.remote_check != self.state.remote_check
            || !Arc::ptr_eq(&old.projects, &self.state.projects)
            || !Arc::ptr_eq(&old.ssh_hosts, &self.state.ssh_hosts)
            || old.active_project_id != self.state.active_project_id
        {
            self.remotes_changed(&old, window, cx);
        }
    }

    fn scoped(&self) -> Option<String> {
        project_key(&self.state).filter(|_| self.scope == Scope::Project)
    }

    fn shown_scope(&self) -> Scope {
        if self.scoped().is_some() {
            Scope::Project
        } else {
            Scope::User
        }
    }

    fn shown(&self) -> Settings {
        match self.scoped() {
            Some(project_key) => self.state.effective_settings(&project_key),
            None => (*self.state.settings).clone(),
        }
    }

    fn listed(&self, cx: &App) -> (bool, Vec<&'static SettingSpec>) {
        let query = self.search.read(cx).value();
        if query.trim().is_empty() {
            (false, settings_rows(self.shown_scope(), self.page))
        } else {
            (true, settings_search(self.shown_scope(), &query))
        }
    }

    fn reveal(&mut self, key: SettingKey, cx: &mut Context<Self>) {
        let (searching, specs) = self.listed(cx);
        if let Some(index) = specs.iter().position(|spec| spec.key == key) {
            // the handle counts the scrolling element's children, and the title is one
            self.scroll.scroll_to_item(index + usize::from(!searching));
            cx.notify();
        }
    }

    fn commit(&self, setting: Setting) {
        // an equal value would mark the row as overridden
        if self.shown().get(setting.key()) == setting {
            return;
        }
        match self.scoped() {
            Some(project_key) => self
                .core
                .send(UiMsg::SetProjectSetting(project_key, setting)),
            None => self.core.send(UiMsg::SetSetting(setting)),
        }
    }

    fn fill(&self, value: &Setting, window: &mut Window, cx: &mut Context<Self>) {
        match self.rows.get(&value.key()).map(|row| &row.field) {
            Some(Field::Select(select)) => {
                let label = select_label(value);
                if select.read(cx).selected_value() != Some(&label) {
                    select.update(cx, |select, cx| {
                        select.set_selected_value(&label, window, cx)
                    });
                }
            }
            Some(Field::Number(input)) => {
                if let Some(number) = value.number().map(|number| number.to_string())
                    && input.read(cx).value() != number
                {
                    input.update(cx, |input, cx| input.set_value(number, window, cx));
                }
            }
            Some(Field::Toggle) | None => {}
        }
    }

    fn sync(&self, old: Option<&Settings>, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown();
        for (&key, row) in &self.rows {
            let value = shown.get(key);
            if let Some(before) = old.map(|old| old.get(key)) {
                // a state from the core lags behind what is being typed
                let typing = matches!(&row.field, Field::Number(input)
                    if input.focus_handle(cx).is_focused(window)
                        && before.number().is_some_and(|number| input.read(cx).value() != number.to_string()));
                if before == value || typing {
                    continue;
                }
            }
            self.fill(&value, window, cx);
        }
    }

    // project scope has no Accounts or Remotes page
    pub(crate) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.set_scope(Scope::User, window, cx);
        self.go(page, window, cx);
        if page == Page::Remotes {
            self.focus_host(window, cx);
        }
    }

    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.scroll.set_offset(Default::default());
        if page == Page::Remotes {
            self.core.send(UiMsg::ListSshHosts);
        }
        cx.notify();
    }

    fn set_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        self.scope = scope;
        let pages = settings_pages(scope);
        if !pages.contains(&self.page)
            && let Some(&first) = pages.first()
        {
            self.page = first;
        }
        self.sync(None, window, cx);
        cx.notify();
    }

    fn row(
        &self,
        spec: &'static SettingSpec,
        value: Setting,
        overridden: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let palette = *cx.global::<Palette>();
        let key = spec.key;
        let row = &self.rows[&key];

        let control = match &row.field {
            Field::Toggle => Checkbox::new("check")
                .checked(value.flag().unwrap_or_default())
                .accessibility_label(spec.label)
                .on_click(cx.listener(move |this, on: &bool, _, _| {
                    if let Control::Toggle(make) = spec.control {
                        this.commit(make(*on));
                    }
                }))
                .into_any_element(),
            Field::Select(select) => div()
                .flex_none()
                .w(px(SELECT_WIDTH))
                .h(px(FIELD_HEIGHT))
                .child(
                    Select::new(select)
                        .accessibility_label(spec.label)
                        // shown when the configured font is not installed
                        .placeholder(display_text(&select_label(&value)))
                        .h(px(FIELD_HEIGHT))
                        .pl(px(SELECT_PADDING_LEFT))
                        .pr(px(SELECT_PADDING_RIGHT))
                        .py_0()
                        .text_base()
                        .rounded(px(RADIUS))
                        .bg(palette.editor)
                        .when(matches!(spec.control, Control::Font(_)), |select| {
                            select.menu_width(px(FONT_MENU_WIDTH))
                        }),
                )
                .into_any_element(),
            Field::Number(input) => div()
                .flex_none()
                .w(px(NUMBER_WIDTH))
                .h(px(FIELD_HEIGHT))
                .child(
                    NumberInput::new(input)
                        .stepper(false)
                        .accessibility_label(spec.label)
                        .with_size(window.rem_size() / NUMBER_TEXT_SCALE)
                        .h(px(FIELD_HEIGHT))
                        .rounded(px(RADIUS))
                        .bg(palette.editor),
                )
                .into_any_element(),
        };
        let reset = overridden.then(|| {
            icon_button("reset", IconName::Undo2, false, cx)
                .tooltip("Use the user setting")
                .accessibility_label(format!("Reset {}", spec.label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(project_key) = this.scoped() {
                        this.core.send(UiMsg::ResetProjectSetting(project_key, key));
                        // at once, also into a focused field, which no later state fills
                        this.fill(&this.state.settings.get(key), window, cx);
                    }
                }))
        });
        let description = if overridden {
            "Set for this project"
        } else {
            spec.description
        };

        setting_row(
            SharedString::from(format!("setting-{key:?}")),
            spec.label,
            description,
            h_flex()
                .gap(px(CONTROLS_GAP))
                .children(reset)
                .child(control),
            cx,
        )
        .track_focus(&row.focus)
        // a click on the label must not move the focus to the row, where typing goes nowhere
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let scope = self.shown_scope();
        let shown = self.shown();
        let (searching, specs) = self.listed(cx);
        let no_match = searching && specs.is_empty();
        let overrides = self
            .scoped()
            .and_then(|project_key| self.state.project_settings.get(&project_key))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let rows = match self.page {
            Page::Accounts if !searching => self.account_rows(cx),
            Page::Remotes if !searching => self.remote_rows(cx),
            _ => specs
                .into_iter()
                .map(|spec| {
                    let overridden = overrides.iter().any(|setting| setting.key() == spec.key);
                    self.row(spec, shown.get(spec.key), overridden, window, cx)
                        .into_any_element()
                })
                .collect::<Vec<_>>(),
        };

        let title = title_bar(cx).child(
            h_flex()
                .size_full()
                .items_center()
                .child(div().flex_1())
                .child(panel_title("Settings", cx).id("settings-title"))
                .child(
                    h_flex()
                        .flex_1()
                        .justify_end()
                        .child(window_controls(window, cx)),
                ),
        );

        let project = opened_project(&self.state)
            .map(|(project, _)| display_text(&project.name))
            .zip(project_name(&self.state));
        let segment = |id: &'static str, label: SharedString, shows: Scope| {
            segment_button(id, label, scope == shows, cx)
                .on_click(cx.listener(move |this, _, window, cx| this.set_scope(shows, window, cx)))
        };
        let bar = h_flex()
            .id("settings-bar")
            .test_support()
            .flex_none()
            .px(px(BAR_PADDING_X))
            .py(px(BAR_PADDING_Y))
            .gap(px(BAR_GAP))
            .bg(palette.panel)
            .border_b_1()
            .border_color(palette.line)
            .when_some(project, |bar, (full_name, folder_name)| {
                let user = segment("scope-user", "User".into(), Scope::User);
                let project =
                    segment("scope-project", folder_name, Scope::Project).tooltip(full_name);
                bar.child(segment_group("scope", vec![user, project], cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // Esc clears a filled search; an empty one lets it close the window
                    .on_action(cx.listener(|this, _: &Escape, window, cx| {
                        if this.search.read(cx).value().is_empty() {
                            cx.propagate();
                            return;
                        }
                        this.search
                            .update(cx, |search, cx| search.set_value("", window, cx));
                        cx.notify();
                    }))
                    .child(Styled::h(
                        Input::new(&self.search)
                            .id("settings-search")
                            .aria_label("Search settings")
                            .px(px(SEARCH_PADDING_X))
                            .py_0()
                            .text_base()
                            .rounded(px(RADIUS))
                            .bg(palette.editor),
                        px(FIELD_HEIGHT),
                    )),
            );

        let notices = self
            .state
            .notices
            .iter()
            .map(|notice| {
                let notice_id = notice.notice_id;
                let text = display_text(&notice.text);
                h_flex()
                    .flex_none()
                    .gap(px(BAR_GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(NOTICE_TEXT_SIZE))
                            .text_color(palette.error)
                            .child(text.clone())
                            .test_text(text),
                    )
                    .child(
                        icon_button(("notice", notice_id.0), IconName::Close, false, cx)
                            .tooltip("Dismiss")
                            .accessibility_label("Dismiss")
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.core.send(UiMsg::DismissNotice(notice_id));
                            })),
                    )
            })
            .collect::<Vec<_>>();
        let notices = (!notices.is_empty()).then(|| {
            v_flex()
                .id("settings-notices")
                .test_support()
                .flex_none()
                .max_h(px(NOTICES_MAX_HEIGHT))
                .overflow_y_scroll()
                .px(px(BAR_PADDING_X))
                .py(px(NOTICES_PADDING_Y))
                .bg(palette.panel)
                .border_b_1()
                .border_color(palette.line)
                .children(notices)
        });

        let tabs = settings_pages(scope).into_iter().map(|page| {
            page_tab(
                SharedString::from(format!("settings-nav-{page:?}")),
                page.title(),
                !searching && page == self.page,
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| this.go(page, window, cx)))
        });
        let nav = v_flex()
            .id("settings-nav")
            .test_support()
            .flex_none()
            .w(px(NAV_WIDTH))
            .px(px(NAV_PADDING_X))
            .py(px(NAV_PADDING_Y))
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.line)
            .child(
                Tabs::new("settings-tabs")
                    .axis(Axis::Vertical)
                    .flex()
                    .flex_col()
                    .gap(px(NAV_GAP))
                    .children(tabs),
            )
            .child(div().flex_1())
            .child(
                outline_button("edit-settings-file", "Edit in settings.toml", cx)
                    .flex_none()
                    .w_full()
                    .on_click(cx.listener(|this, _, _, _| this.core.send(UiMsg::EditSettingsFile))),
            );

        let page_title = (!searching).then(|| {
            let title = self.page.title();
            div()
                .id("settings-page-title")
                .test_support()
                .flex_none()
                .mt(px(PAGE_TITLE_MARGIN_TOP))
                .mb(px(PAGE_TITLE_MARGIN_BOTTOM))
                .text_size(px(PAGE_TITLE_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().child(title).test_text(title))
        });
        let no_match = no_match.then(|| {
            div()
                .id("settings-no-match")
                .test_support()
                .flex_none()
                .py(px(NO_MATCH_PADDING))
                .text_color(palette.faint)
                .child("No settings match")
        });
        let page = div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                v_flex()
                    .id("settings-page")
                    .test_support()
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(PAGE_PADDING_X))
                    .pt(px(PAGE_PADDING_TOP))
                    .pb(px(PAGE_PADDING_BOTTOM))
                    .children(page_title)
                    .children(no_match)
                    .children(rows),
            )
            .vertical_scrollbar(&self.scroll);

        v_flex()
            .size_full()
            .bg(palette.editor)
            .text_color(palette.text)
            .text_base()
            // the mockup's: with gpui's 1.62 the last row of Appearance falls below a 560 px window
            .line_height(relative(LINE_HEIGHT))
            .key_context("Settings")
            .on_action(cx.listener(|_, _: &CloseSettings, window, _| window.remove_window()))
            .child(title)
            .child(bar)
            .children(notices)
            .child(div().flex().flex_1().min_h_0().child(nav).child(page))
    }
}
