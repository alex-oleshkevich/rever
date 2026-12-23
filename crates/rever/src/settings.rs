use std::{cell::RefCell, iter, mem::replace, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StyleRefinement, Styled as _, Subscription, TestSupportExt as _, Window, WindowBounds,
    WindowOptions,
    component::{
        h_flex,
        setting::{
            NumberFieldOptions, SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage,
            Settings, SettingsState,
        },
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, size,
};
use rever_core::{
    Control, Core, Scope, Setting, SettingKey, SettingSpec, Settings as UserSettings, State, UiMsg,
    settings_pages, settings_rows,
};
use rever_ui::{
    Palette, notice_button, outline_button, panel_title, segment_button, segment_group, title_bar,
    window_controls,
};

use crate::{targets::display_text, workspace::opened_project};

const WIDTH: f32 = 820.;
const HEIGHT: f32 = 560.;
const MIN_WIDTH: f32 = 640.;
const MIN_HEIGHT: f32 = 420.;
const NUMBER_STEP: f64 = 1.;
const SIDEBAR_WIDTH: f32 = 190.;
const BAR_PADDING_X: f32 = 14.;
const BAR_PADDING_Y: f32 = 10.;
const BAR_GAP: f32 = 8.;
const PAGE_TITLE_SIZE: f32 = 15.;
const PAGE_PADDING_X: f32 = 32.;
const PAGE_PADDING_TOP: f32 = 20.;
const PAGE_PADDING_BOTTOM: f32 = 6.;
// with the kit's own `px_4` around it, the rows line up with the page title
const GROUP_PADDING_X: f32 = 18.;

gpui_kit::actions!(rever, [OpenSettings, CloseSettings]);

struct Reset {
    core: Arc<Core>,
    project_key: String,
    key: SettingKey,
    overridden: bool,
}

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

fn with_reset<T>(field: SettingField<T>, reset: Option<Reset>) -> SettingField<T> {
    match reset {
        Some(Reset {
            core,
            project_key,
            key,
            overridden,
        }) => field.on_reset(
            move |_| overridden,
            move |_, _| core.send(UiMsg::ResetProjectSetting(project_key.clone(), key)),
        ),
        None => field,
    }
}

pub struct SettingsView {
    core: Arc<Core>,
    state: Arc<State>,
    scope: Scope,
    pending: Rc<RefCell<Option<Setting>>>,
    fonts: Vec<(SharedString, SharedString)>,
    settings_state: Entity<SettingsState>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(core: Arc<Core>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut receiver = core.state();
        let state = receiver.borrow().clone();
        let settings_state = cx.new(|cx| SettingsState::new(window, cx));
        settings_state.focus_handle(cx).focus(window, cx);

        cx.spawn(async move |this, cx| {
            while receiver.changed().await.is_ok() {
                let state = receiver.borrow_and_update().clone();
                if this
                    .update(cx, |this, cx| this.set_state(state, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let subscriptions = vec![cx.observe_window_activation(window, |this, window, _| {
            if window.is_window_active() {
                this.core.send(UiMsg::ReloadSettings);
            }
        })];

        let installed = cx.text_system().all_font_names().into_iter();
        let fonts = iter::once((SharedString::default(), SharedString::from("System")))
            .chain(installed.map(|name| {
                let name = SharedString::from(name);
                (name.clone(), name)
            }))
            .collect();

        Self {
            core,
            state,
            scope: Scope::User,
            pending: Rc::default(),
            fonts,
            settings_state,
            _subscriptions: subscriptions,
        }
    }

    fn set_state(&mut self, state: Arc<State>, cx: &mut Context<Self>) {
        let old = replace(&mut self.state, state);
        let state = &self.state;

        if self.scope == Scope::Project && project_key(state).is_none() {
            self.scope = Scope::User;
        }

        let settings_changed = !Arc::ptr_eq(&old.settings, &state.settings)
            || !Arc::ptr_eq(&old.project_settings, &state.project_settings);
        if settings_changed {
            self.pending.take();
        }

        if settings_changed
            || !Arc::ptr_eq(&old.notices, &state.notices)
            || !Arc::ptr_eq(&old.projects, &state.projects)
            || old.active_project_id != state.active_project_id
        {
            cx.notify();
        }
    }

    fn item(
        &self,
        spec: &SettingSpec,
        values: &Arc<UserSettings>,
        project_key: Option<&str>,
        overridden: bool,
    ) -> SettingItem {
        let core = self.core.clone();
        let key = spec.key;
        let values = values.clone();
        let reset = project_key.map(|project_key| Reset {
            core: core.clone(),
            project_key: project_key.to_owned(),
            key,
            overridden,
        });
        let project_key = project_key.map(str::to_owned);
        let sent = self.pending.clone();
        let send = move |setting: Setting| {
            sent.replace(Some(setting.clone()));
            match &project_key {
                Some(project_key) => {
                    core.send(UiMsg::SetProjectSetting(project_key.clone(), setting))
                }
                None => core.send(UiMsg::SetSetting(setting)),
            }
        };
        let sent = self.pending.clone();
        let shown = move || {
            sent.borrow()
                .as_ref()
                .filter(|setting| setting.key() == key)
                .cloned()
                .unwrap_or_else(|| values.get(key))
        };

        let item = match spec.control {
            Control::Choice(choices) => {
                let options = choices
                    .iter()
                    .map(|&(label, _)| (SharedString::from(label), SharedString::from(label)))
                    .collect();
                let field = SettingField::dropdown(
                    options,
                    move |_| {
                        choices
                            .iter()
                            .find(|(_, setting)| *setting == shown())
                            .map(|&(label, _)| SharedString::from(label))
                            .unwrap_or_default()
                    },
                    move |label, _| {
                        if let Some((_, setting)) = choices
                            .iter()
                            .find(|&&(choice, _)| choice == label.as_ref())
                        {
                            send(setting.clone());
                        }
                    },
                );
                SettingItem::new(spec.label, with_reset(field, reset))
            }
            Control::Number { min, max, make } => {
                let field = SettingField::number_input(
                    NumberFieldOptions {
                        min: f64::from(min),
                        max: f64::from(max),
                        step: NUMBER_STEP,
                    },
                    move |_| shown().number().map_or(0., f64::from),
                    move |number, _| send(make(number as u16)),
                );
                SettingItem::new(spec.label, with_reset(field, reset))
            }
            Control::Toggle(make) => {
                let field = SettingField::checkbox(
                    move |_| shown().flag().unwrap_or_default(),
                    move |on, _| send(make(on)),
                );
                SettingItem::new(spec.label, with_reset(field, reset))
            }
            Control::Font(make) => {
                let field = SettingField::scrollable_dropdown(
                    self.fonts.clone(),
                    move |_| match shown() {
                        Setting::UiFont(font) | Setting::CodeFont(font) => font.into(),
                        _ => SharedString::default(),
                    },
                    move |font, _| send(make(font.into())),
                );
                SettingItem::new(spec.label, with_reset(field, reset))
            }
        };

        let item = item.id(SharedString::from(format!("setting-{key:?}")));
        item.description(if overridden {
            "Set for this project"
        } else {
            spec.description
        })
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let project_name = project_name(&self.state);
        let scoped = match (self.scope, project_key(&self.state)) {
            (Scope::Project, Some(project_key)) => Some(project_key),
            _ => None,
        };
        let scope = if scoped.is_some() {
            Scope::Project
        } else {
            Scope::User
        };

        let values = match &scoped {
            Some(project_key) => Arc::new(self.state.effective_settings(project_key)),
            None => self.state.settings.clone(),
        };
        let overrides = scoped
            .as_ref()
            .and_then(|project_key| self.state.project_settings.get(project_key))
            .map(Vec::as_slice)
            .unwrap_or_default();

        let header = StyleRefinement::default()
            .px(px(PAGE_PADDING_X))
            .pt(px(PAGE_PADDING_TOP))
            .pb(px(PAGE_PADDING_BOTTOM))
            .border_b_0()
            .text_size(px(PAGE_TITLE_SIZE))
            .font_weight(FontWeight::SEMIBOLD);
        let pages = settings_pages(scope).into_iter().map(|page| {
            let items = settings_rows(scope, page).into_iter().map(|spec| {
                let overridden = overrides.iter().any(|setting| setting.key() == spec.key);
                self.item(spec, &values, scoped.as_deref(), overridden)
            });
            SettingPage::new(page.title())
                .header_style(&header)
                .group(SettingGroup::new().px(px(GROUP_PADDING_X)).items(items))
        });
        let settings_id = match &scoped {
            Some(project_key) => SharedString::from(format!("settings-project-{project_key}")),
            None => SharedString::from("settings-user"),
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

        let notices = self
            .state
            .notices
            .iter()
            .map(|notice| {
                let notice_id = notice.notice_id;
                notice_button(
                    ("notice", notice_id.0),
                    SharedString::from(notice.text.clone()),
                    palette.error,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, _| {
                    this.core.send(UiMsg::DismissNotice(notice_id));
                }))
            })
            .collect::<Vec<_>>();
        let segment = |id: &'static str, label: SharedString, shows: Scope| {
            segment_button(id, label, scope == shows, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.scope = shows;
                    this.pending.take();
                    this.settings_state.update(cx, |state, cx| {
                        state.set_selected_index(SelectIndex::default(), cx)
                    });
                    cx.notify();
                },
            ))
        };
        let scope_bar = h_flex()
            .id("settings-bar")
            .test_support()
            .flex_none()
            .px(px(BAR_PADDING_X))
            .py(px(BAR_PADDING_Y))
            .gap(px(BAR_GAP))
            .bg(palette.panel)
            .border_b_1()
            .border_color(palette.line)
            .when_some(project_name, |bar, project_name| {
                let user = segment("scope-user", "User".into(), Scope::User);
                let project = segment("scope-project", project_name, Scope::Project);
                bar.child(segment_group("scope", vec![user, project], cx))
            })
            .children(notices)
            .child(div().flex_1())
            .child(
                outline_button("edit-settings-file", "Edit in settings.toml", cx)
                    .on_click(cx.listener(|this, _, _, _| this.core.send(UiMsg::EditSettingsFile))),
            );

        v_flex()
            .size_full()
            .bg(palette.editor)
            .text_color(palette.text)
            .text_base()
            .key_context("Settings")
            .on_action(cx.listener(|_, _: &CloseSettings, window, _| window.remove_window()))
            .child(title)
            .child(scope_bar)
            .child(
                div().flex_1().min_h_0().child(
                    Settings::new(settings_id)
                        .state(&self.settings_state)
                        .sidebar_width(px(SIDEBAR_WIDTH))
                        .pages(pages),
                ),
            )
    }
}
