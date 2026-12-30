use std::{
    ops::Range,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    Action, Anchor, AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem,
    Context, Div, Entity, FocusHandle, Focusable as _, FontWeight, Global, Hsla,
    InteractiveElement as _, IntoElement, ListSizingBehavior, ParentElement as _,
    PathPromptOptions, Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, Subscription, Task, TestSupportExt as _, UniformListScrollHandle,
    Window, WindowAppearance, WindowBounds,
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, IconName, ThemeMode,
        button::Button,
        command::CommandState,
        diff::DiffMode,
        empty::{Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle},
        h_flex,
        input::{Textarea, TextareaState},
        menu::DropdownMenu as _,
        popover::Popover,
        radio::{Radio, RadioGroup},
        v_flex,
    },
    div, point,
    prelude::FluentBuilder as _,
    px, size, uniform_list,
};
use rever_core::{
    Anchor as DraftAnchor, Appearance, Change, Core, DiffView, DraftId, Files, ForgeWrite,
    GitCheck, JobId, Layout, Listing, Load, Page, PanelLayout, Part, PostState, Project,
    ProjectLoad, Rebase, Refresh, RemoteCheck, Repo, Review, Setting, Settings, Source, State,
    Target, Theme, UiMsg, Verdict, WindowLayout, Work, about_account, about_host, active_settings,
    blocked, has_hidden_new, is_shown, new_target, read_remote, reads_as_mr, target_choices,
};
use rever_ui::{
    EMPTY_MAX_WIDTH, KIT_REM_SCALE, Metrics, Palette, Panel, Panels, PanelsChanged, PickerOpened,
    PickerPicked, PickerRows, PickerSection, PickerState, Side, WorkbenchState, apply_theme,
    empty_state, failed_state, hint, icon_button, inset_ring, key_text, kit_rem, menu, menu_entry,
    muted_picker, notice_button, outline_button, palette_layer, panel_head, panel_title, picker,
    picker_popover, popover_frame, primary_button, rem_scope, set_fonts, start_row, status_bar,
    status_note, tab_button, text_button, title_bar, window_controls, workbench,
};
use tracing::{debug, info, warn};

use crate::{
    changes::ChangesView,
    commands::{self, Overlay, ThreadGoal, short_location, thread_rows},
    comment_view::press_like_a_button,
    commit_box::CommitBox,
    drafts::{Place, PlacedDraft, PlacedThread, export_markdown, place_drafts, place_threads},
    explorer::ExplorerView,
    file_view::{FileView, code_size},
    history::{HistoryView, rebase_toggle},
    keymap,
    review_pane::{
        AddComment, CancelComment, Comment, CommentNow, NextChange, NextFile, NextLine, NextThread,
        OpenInEditor, PaneEvent, PreviousChange, PreviousFile, PreviousLine, PreviousThread,
        ReviewPane, SPLIT_MIN_WIDTH, StageHunk, StageHunkAndPrevious, SuggestChange,
    },
    settings::{OpenSettings, SettingsView, settings_window_options},
    sidebar::{OVERVIEW, SidebarEvent, select_first, selected_file},
    submit::{Listed, SubmitForm, done_text, listed},
    targets::{
        active_project, active_review, display_text, listed_mr, mr_note, mr_sections, on_server,
        open_item, project_sections, review_label, split_name, target_items, target_label,
        text_tooltip, title_target,
    },
    thread_view::first_line,
};

const MESSAGE_SECONDS: u64 = 4;
const LOADING_DELAY_MS: u64 = 150;
const PORTAL_WAIT_MS: u64 = 1000;
const LOOK_EVERY: Duration = Duration::from_secs(30);
// the project picker's sections: projects, actions, the typed remote
const OPEN_FOLDER_ROW: usize = 0;
const ADD_REMOTE_ROW: usize = 1;
const TYPED_REMOTE_SECTION: usize = 2;
// far above the pickers' 1, so that a long host is cut before they are
const HOST_SHRINK: f32 = 100.;
// the target picker's sections: uncommitted, three of MRs, branches, the typed MR
const BRANCH_SECTION: usize = 4;
const TYPED_SECTION: usize = 5;
const EXPLORER_TAB: usize = 0;
const CHANGES_TAB: usize = 1;
const TOGGLE_WIDTH: f32 = 26.;
const TOGGLE_HEIGHT: f32 = 24.;
const TOGGLE_RADIUS: f32 = 4.;
const HEAD_BUTTON_HEIGHT: f32 = 24.;
const MESSAGE_PADDING: f32 = 2.;
const NOTICE_GAP: f32 = 2.;
const FAILED_BUTTON_GAP: f32 = 8.;
const TITLE_GAP: f32 = 2.;
const START_PADDING: f32 = 24.;
const START_WIDTH: f32 = 440.;
const START_GROUP_GAP: f32 = 28.;
const START_TITLE_PADDING: f32 = 10.;
const START_TITLE_GAP: f32 = 6.;
const TERMINAL_HEAD_GAP: f32 = 2.;
const DIFF_MIN_HEIGHT: f32 = 200.;
const EXPORT_WIDTH: f32 = 520.;
const EXPORT_PADDING: f32 = 16.;
const EXPORT_GAP: f32 = 12.;
const EXPORT_MIN_ROWS: usize = 3;
const EXPORT_MAX_ROWS: usize = 15;
const EXPORT_BUTTON_GAP: f32 = 8.;
const GONE_MAX_HEIGHT: f32 = 200.;
const GONE_PADDING_TOP: f32 = 6.;
const GONE_ROW_PADDING_X: f32 = 10.;
const GONE_ROW_PADDING_Y: f32 = 6.;
const GONE_ROW_GAP: f32 = 8.;
const GONE_LINE_GAP: f32 = 2.;
const GONE_META_SIZE: f32 = 12.;
const SUBMIT_WIDTH: f32 = 380.;
const SUBMIT_PADDING: f32 = 16.;
const SUBMIT_GAP: f32 = 12.;
// kept free below the popover
const SUBMIT_MARGIN: f32 = 16.;
const SUBMIT_FAILURE_LINES: usize = 5;
const FOCUS_RING_ROOM: f32 = 4.;

gpui_kit::actions!(
    rever,
    [
        ToggleSidebar,
        ToggleAssistant,
        ToggleTerminal,
        ToggleZen,
        ToggleTheme,
        OpenCommandPalette,
        ShowKeyboardShortcuts,
        ClosePalette,
        OpenFolder,
        ToggleDiffMode,
        ToggleWhitespace,
        MarkViewedAndNext,
        ToggleViewedHidden,
        GoToFile,
        ToggleFileTree,
        CloseFile,
        FocusSidebar,
        SwitchProject,
        SwitchReview,
        ToggleCommit,
        ShowNew,
        ShowAllCommits,
        ToggleRebaseChanges,
        GoToThread,
        ExportReview,
        SubmitReview,
        StageFile,
        StageAll,
        UnstageAll,
        WriteCommit,
        Commit,
        Push,
        RefreshReview,
        Quit
    ]
);

pub fn bind_keys(cx: &mut App) {
    keymap::init(cx);
    keymap::bind(&[], true, cx);
}

fn bind_keymap(core: &Core, state: &State, cx: &mut App) {
    let rejected = keymap::bind(&state.keymap, state.settings.single_key_shortcuts, cx);
    core.send(UiMsg::KeymapChecked(rejected));
}

struct SystemAppearance(Appearance);

impl Global for SystemAppearance {}

pub fn set_system_appearance(appearance: Appearance, cx: &mut App) {
    cx.set_global(SystemAppearance(appearance));
}

fn appearance_of(window: WindowAppearance) -> Appearance {
    match ThemeMode::from(window) {
        ThemeMode::Dark => Appearance::Dark,
        ThemeMode::Light => Appearance::Light,
    }
}

pub fn apply_settings(settings: &Settings, cx: &mut App) {
    let appearance = match settings.theme {
        Theme::Dark => Appearance::Dark,
        Theme::Light => Appearance::Light,
        Theme::System => match cx.try_global::<SystemAppearance>() {
            Some(system) => system.0,
            None => appearance_of(cx.window_appearance()),
        },
    };
    let (mode, palette) = match appearance {
        Appearance::Dark => (ThemeMode::Dark, Palette::dark()),
        Appearance::Light => (ThemeMode::Light, Palette::light()),
    };
    // gpui-component's Diff scales mono_font_size by rem / 16, and it is drawn at the kit's rem
    apply_theme(
        mode,
        palette,
        px(f32::from(settings.ui_font_size)),
        px(f32::from(settings.code_font_size) * 16.
            / (f32::from(settings.ui_font_size) * KIT_REM_SCALE)),
        cx,
    );
    let family = |name: &str| (!name.is_empty()).then(|| SharedString::from(name.to_string()));
    set_fonts(family(&settings.ui_font), family(&settings.code_font), cx);
    info!(
        theme = ?settings.theme,
        ?appearance,
        ui_font_size = settings.ui_font_size,
        code_font_size = settings.code_font_size,
        "settings applied"
    );
}

fn running_job(state: &State) -> Option<JobId> {
    if let ProjectLoad::Loading { job_id } = active_project(state)?.load {
        return Some(job_id);
    }
    let review = active_review(state)?;
    match (&review.load, &review.threads.load, state.refresh) {
        (Load::Loading { job_id }, ..) | (_, Load::Loading { job_id }, _) => Some(*job_id),
        (.., Refresh::Running(job_id)) => Some(job_id),
        _ => state.opening.as_ref().map(|opening| opening.job_id),
    }
}

fn git_blocks(state: &State) -> bool {
    // git on this computer is only needed for a repository on it
    state.git != GitCheck::Ready && !on_server(state)
}

pub(crate) fn opened_project(state: &State) -> Option<(&Project, &Arc<Repo>)> {
    let project = active_project(state)?;
    match &project.load {
        ProjectLoad::Ready(repo) => Some((project, repo)),
        _ => None,
    }
}

fn app_menu(cx: &App) -> impl IntoElement + use<> {
    icon_button("app-menu", IconName::Menu, false, cx)
        .tooltip("Menu")
        .accessibility_label("Application menu")
        .dropdown_menu(|popup, _, _| {
            let popup = menu(popup);
            let popup = menu_entry(popup, "Open folder…", Box::new(OpenFolder)).separator();
            let popup = menu_entry(popup, "Command palette", Box::new(OpenCommandPalette));
            let popup = menu_entry(popup, "Settings", Box::new(OpenSettings));
            let popup = menu_entry(popup, "Keyboard shortcuts", Box::new(ShowKeyboardShortcuts));
            menu_entry(popup.separator(), "Quit", Box::new(Quit))
        })
}

fn panel(layout: PanelLayout) -> Panel {
    Panel {
        open: layout.open,
        size: px(f32::from(layout.size)),
    }
}

fn panel_layout(panel: Panel) -> PanelLayout {
    PanelLayout {
        open: panel.open,
        size: f32::from(panel.size).round() as u16,
    }
}

pub fn layout_from_bounds(bounds: WindowBounds) -> WindowLayout {
    let rect = bounds.get_bounds();
    WindowLayout {
        x: f32::from(rect.origin.x).round() as i32,
        y: f32::from(rect.origin.y).round() as i32,
        width: f32::from(rect.size.width).round() as u32,
        height: f32::from(rect.size.height).round() as u32,
        maximized: !matches!(bounds, WindowBounds::Windowed(_)),
    }
}

pub fn bounds_from_layout(layout: WindowLayout) -> WindowBounds {
    let bounds = Bounds {
        origin: point(px(layout.x as f32), px(layout.y as f32)),
        size: size(px(layout.width as f32), px(layout.height as f32)),
    };
    if layout.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

enum SettingsWindow {
    Closed,
    Opening,
    Open {
        handle: AnyWindowHandle,
        view: Entity<SettingsView>,
        _closed: Subscription,
    },
}

struct Export {
    markdown: Arc<str>,
    text: Entity<TextareaState>,
}

pub struct Workspace {
    core: Arc<Core>,
    state: Arc<State>,
    workbench: Entity<WorkbenchState>,
    focus: FocusHandle,
    sidebar_tab: usize,
    message: Option<SharedString>,
    message_task: Option<Task<()>>,
    window_layout: WindowLayout,
    overlay: Option<Overlay>,
    before_overlay: Option<FocusHandle>,
    project_picker: Entity<PickerState>,
    target_picker: Entity<PickerState>,
    target_choices: Vec<Target>,
    loading_note: bool,
    loading_task: Option<Task<()>>,
    retry_focus: FocusHandle,
    settings_window: SettingsWindow,
    review_pane: Entity<ReviewPane>,
    changes: Entity<ChangesView>,
    explorer: Entity<ExplorerView>,
    history: Entity<HistoryView>,
    commit_box: Entity<CommitBox>,
    file_view: Entity<FileView>,
    split_hid_assistant: bool,
    drafts: Arc<[PlacedDraft]>,
    threads: Arc<[PlacedThread]>,
    export: Option<Export>,
    copy_focus: FocusHandle,
    submit_form: Entity<SubmitForm>,
    submit_scroll: UniformListScrollHandle,
    submit_focused: Option<usize>,
    undo: Option<(&'static str, UiMsg)>,
    looked: Option<Instant>,
    editor_watch: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(core: Core, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Arc::new(core);
        let mut receiver = core.state();
        let state = receiver.borrow().clone();
        bind_keymap(&core, &state, cx);
        let workbench = cx.new(|cx| {
            WorkbenchState::new(
                Panels {
                    left: panel(state.layout.sidebar),
                    bottom: panel(state.layout.terminal),
                    right: panel(state.layout.assistant),
                },
                cx,
            )
        });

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

        let project_picker = cx.new(|cx| PickerState::new(window, cx));
        let target_picker = cx.new(|cx| PickerState::new(window, cx));

        let mut subscriptions = vec![
            cx.subscribe(&workbench, |this, _, event: &PanelsChanged, cx| {
                let panels = event.0;
                if panels.right.open && this.split_hid_assistant {
                    this.split_hid_assistant = false;
                    cx.notify();
                }
                this.core.send(UiMsg::SetLayout(Layout {
                    sidebar: panel_layout(panels.left),
                    terminal: panel_layout(panels.bottom),
                    assistant: panel_layout(panels.right),
                    window: this.state.layout.window,
                    appearance: this.state.layout.appearance,
                }));
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.core.send(UiMsg::ReloadSettings);
                    this.core.send(UiMsg::ReloadKeymap);
                    this.look(cx);
                }
            }),
            cx.observe_window_bounds(window, |this, window, _| {
                this.window_layout = layout_from_bounds(window.window_bounds());
            }),
            cx.observe(&project_picker, |_, _, cx| cx.notify()),
            cx.observe(&target_picker, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &project_picker,
                window,
                |this, picker, event: &PickerPicked, window, cx| {
                    // before the popover closes, or it hands the focus back to a text field
                    this.restore_focus(window, cx);
                    match (event.section, event.row) {
                        (0, row) => {
                            if let Some(project) = this.state.projects.get(row) {
                                let message = UiMsg::OpenProject(project.source.clone());
                                this.send(message, cx);
                            }
                        }
                        (1, OPEN_FOLDER_ROW) => this.open_folder(cx),
                        (1, ADD_REMOTE_ROW) => this.open_settings(Some(Page::Remotes), window, cx),
                        (TYPED_REMOTE_SECTION, _) => {
                            let query = picker.read(cx).query(cx);
                            if let Some(source) = read_remote(query.trim()) {
                                this.send(UiMsg::OpenProject(source), cx);
                            }
                        }
                        _ => {}
                    }
                },
            ),
            cx.subscribe_in(
                &target_picker,
                window,
                |this, _, event: &PickerPicked, window, cx| {
                    this.restore_focus(window, cx);
                    let Some(project_id) = this.state.active_project_id else {
                        return;
                    };
                    let list = this.state.mr_lists.get(&project_id);
                    let choice = |row: usize| {
                        let target = this.target_choices.get(row)?.clone();
                        Some(UiMsg::OpenReview(project_id, target))
                    };
                    let message = match event.section {
                        0 => choice(event.row),
                        BRANCH_SECTION => choice(event.row + 1),
                        TYPED_SECTION => {
                            let query = this.target_picker.read(cx).query(cx);
                            Some(UiMsg::OpenMr(project_id, query.to_string()))
                        }
                        // as if typed: the open review can be older than the list
                        section => list
                            .and_then(|list| listed_mr(list, section - 1, event.row))
                            .map(|number| UiMsg::OpenMr(project_id, format!("!{number}"))),
                    };
                    if let Some(message) = message {
                        this.send(message, cx);
                    }
                },
            ),
            cx.subscribe(&target_picker, |this, _, _: &PickerOpened, _| {
                if let Some(project_id) = this.state.active_project_id {
                    this.core.send(UiMsg::ListMrs(project_id));
                }
            }),
        ];

        let main_window = window.window_handle();
        App::on_action(cx, move |_: &Quit, cx| {
            // the window is taken while it runs its own action
            cx.defer(move |cx| {
                main_window
                    .update(cx, |_, window, _| window.remove_window())
                    .ok();
            });
        });

        let submit_form = cx.new(|cx| SubmitForm::new(window, cx));
        subscriptions.push(cx.subscribe(&submit_form, |this, _, message: &UiMsg, _| {
            this.core.send(message.clone());
        }));
        subscriptions.push(cx.observe(&submit_form, |_, _, cx| cx.notify()));

        // Linux says light until the desktop portal answers, and the first call comes without a change
        let mut first_call = cfg!(target_os = "linux");
        subscriptions.push(
            cx.observe_window_appearance(window, move |this, window, cx| {
                let appearance = appearance_of(window.appearance());
                let unsettled = std::mem::take(&mut first_call)
                    && appearance == Appearance::Light
                    && this.state.layout.appearance == Some(Appearance::Dark);
                if !unsettled {
                    this.follow_appearance(appearance, cx);
                    return;
                }
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(PORTAL_WAIT_MS))
                        .await;
                    this.update_in(cx, |this, window, cx| {
                        this.follow_appearance(appearance_of(window.appearance()), cx)
                    })
                    .ok();
                })
                .detach();
            }),
        );

        let focus = cx.focus_handle();
        let retry_focus = cx.focus_handle();
        focus.focus(window, cx);
        // a click on chrome focuses the root, where the diff's and the editor's keys are dead
        subscriptions.push(cx.on_focus(&focus, window, |this, window, cx| {
            this.restore_focus(window, cx)
        }));
        // the focused element is no longer drawn, so gpui sends keys to nobody
        subscriptions.push(cx.on_focus_lost(window, |this, window, cx| {
            // a popover takes `Esc` only while the focus is inside it
            if this.submit_form.read(cx).is_open() {
                let summary = this.submit_form.focus_handle(cx);
                summary.focus(window, cx);
            } else if this.export.is_some() && !this.drafts.is_empty() {
                this.copy_focus.focus(window, cx);
            } else {
                let drawn = !git_blocks(&this.state) && this.diff_on_screen();
                let away = drawn
                    && this
                        .review_pane
                        .update(cx, |pane, cx| pane.focus_away(window, cx));
                if !away {
                    this.restore_focus(window, cx);
                }
            }
            // gpui doesn't redraw after a focus change made here
            window.defer(cx, |window, _| window.refresh());
        }));
        let review_pane = cx.new(|cx| ReviewPane::new(focus.clone(), window, cx));
        subscriptions.push(cx.subscribe(&review_pane, |this, _, message: &UiMsg, cx| {
            if matches!(message, UiMsg::SaveDraft(..)) {
                this.undo = None;
                cx.notify();
            }
            this.say_opening(message, cx);
            this.core.send(message.clone());
        }));
        subscriptions.push(cx.subscribe(
            &review_pane,
            |this, _, event: &PaneEvent, cx| match event {
                PaneEvent::Say(text) => this.say(*text, cx),
                PaneEvent::Change { change, seen, back } => {
                    this.change_seen(change.clone(), *seen, *back, cx);
                }
                PaneEvent::Discarded(label, message) => {
                    this.undo = Some((label, message.clone()));
                    cx.notify();
                }
                PaneEvent::Active(path) => {
                    this.changes
                        .update(cx, |changes, cx| changes.set_active(path.clone(), cx));
                    this.explorer
                        .update(cx, |explorer, cx| explorer.set_active(path.clone(), cx));
                }
            },
        ));

        // runs before `Drop`, which stops the core
        subscriptions.push(cx.on_release(|this, cx| {
            let comment = this
                .review_pane
                .update(cx, |pane, cx| pane.take_comment(cx));
            if let Some(message) = comment {
                this.core.send(message);
            }
            this.save_message(cx);
        }));

        let changes = cx.new(|cx| ChangesView::new(window, cx));
        let explorer = cx.new(|cx| ExplorerView::new(window, cx));
        let history = cx.new(HistoryView::new);
        let file_view = cx.new(|cx| FileView::new(window, cx));
        let commit_box = cx.new(|cx| CommitBox::new(window, cx));
        subscriptions.push(cx.subscribe_in(
            &commit_box,
            window,
            |this, _, event: &SidebarEvent, window, cx| this.handle_sidebar(event, window, cx),
        ));
        subscriptions.push(cx.subscribe_in(
            &changes,
            window,
            |this, _, event: &SidebarEvent, window, cx| this.handle_sidebar(event, window, cx),
        ));
        subscriptions.push(cx.subscribe_in(
            &explorer,
            window,
            |this, _, event: &SidebarEvent, window, cx| this.handle_sidebar(event, window, cx),
        ));
        subscriptions.push(cx.subscribe_in(
            &history,
            window,
            |this, _, event: &SidebarEvent, window, cx| this.handle_sidebar(event, window, cx),
        ));
        subscriptions.push(cx.subscribe_in(
            &file_view,
            window,
            |this, _, event: &SidebarEvent, window, cx| this.handle_sidebar(event, window, cx),
        ));

        for handle in [
            changes.read(cx).tree.read(cx).focus_handle(cx),
            explorer.read(cx).tree.read(cx).focus_handle(cx),
            history.read(cx).focus.clone(),
            commit_box.read(cx).message().read(cx).focus_handle(cx),
            submit_form.focus_handle(cx),
        ] {
            subscriptions
                .push(cx.on_focus_in(&handle, window, |this, _, cx| this.stop_writing(cx)));
        }

        let mut this = Self {
            core,
            state,
            workbench,
            focus,
            sidebar_tab: CHANGES_TAB,
            message: None,
            message_task: None,
            window_layout: layout_from_bounds(window.window_bounds()),
            overlay: None,
            before_overlay: None,
            project_picker,
            target_picker,
            target_choices: Vec::new(),
            loading_note: false,
            loading_task: None,
            retry_focus,
            settings_window: SettingsWindow::Closed,
            review_pane,
            changes,
            explorer,
            history,
            commit_box,
            file_view,
            split_hid_assistant: false,
            drafts: Arc::default(),
            threads: Arc::default(),
            export: None,
            copy_focus: cx.focus_handle(),
            submit_form,
            submit_scroll: UniformListScrollHandle::new(),
            submit_focused: None,
            undo: None,
            looked: None,
            editor_watch: None,
            _subscriptions: subscriptions,
        };
        this.sync(&State::default(), window, cx);
        this
    }

    fn follow_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        if cx
            .try_global::<SystemAppearance>()
            .is_some_and(|system| system.0 == appearance)
        {
            return;
        }
        set_system_appearance(appearance, cx);
        self.core.send(UiMsg::SetAppearance(appearance));
        if self.state.settings.theme == Theme::System {
            apply_settings(&self.state.settings, cx);
        }
    }

    fn set_state(&mut self, state: Arc<State>, window: &mut Window, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.state.settings, &state.settings) {
            apply_settings(&state.settings, cx);
        }
        if !Arc::ptr_eq(&self.state.keymap, &state.keymap)
            || self.state.settings.single_key_shortcuts != state.settings.single_key_shortcuts
        {
            bind_keymap(&self.core, &state, cx);
        }

        let old = std::mem::replace(&mut self.state, state);
        self.sync(&old, window, cx);

        if active_settings(&old).diff_view == DiffView::Unified
            && active_settings(&self.state).diff_view == DiffView::Split
            && self.diff_on_screen()
            && self.review_pane.read(cx).mode() == DiffMode::Unified
        {
            self.say("Split needs a wider pane", cx);
        }
        cx.notify();
    }

    fn sync(&mut self, old: &State, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        if old.remote_check != state.remote_check
            && let RemoteCheck::Added(source) = &state.remote_check
        {
            self.send(UiMsg::OpenProject(source.clone()), cx);
        }
        let review = active_review(&state);
        let review_changed = match (active_review(old), review) {
            (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        if review_changed || !Arc::ptr_eq(&old.projects, &state.projects) {
            self.target_choices =
                match (active_project(&state).map(|project| &project.load), review) {
                    (Some(ProjectLoad::Ready(repo)), Some(_)) => target_choices(repo),
                    _ => Vec::new(),
                };
        }

        if active_review(old).map(|review| review.review_id)
            != review.map(|review| review.review_id)
        {
            self.undo = None;
            self.export = None;
            self.submit_form
                .update(cx, |form, cx| form.set_open(false, cx));
        }
        let drafts_changed = match (active_review(old), review) {
            (Some(old), Some(new)) => {
                !Arc::ptr_eq(&old.drafts, &new.drafts) || !Arc::ptr_eq(&old.files, &new.files)
            }
            (None, None) => false,
            _ => true,
        };
        if drafts_changed {
            let had_drafts = !self.drafts.is_empty();
            self.drafts = review.map_or_else(Arc::default, |review| {
                place_drafts(&review.files, &review.drafts)
            });
            if had_drafts && self.drafts.is_empty() {
                self.export = None;
            }
            if let (Some(export), Some(review)) = (&mut self.export, review) {
                export.markdown = markdown(review, &self.drafts);
                let value = SharedString::from(export.markdown.clone());
                export
                    .text
                    .update(cx, |text, cx| text.set_value(value, window, cx));
            }

            let before = active_review(old);
            let newly_outdated = review.map_or(0, |review| {
                review
                    .drafts
                    .iter()
                    .filter(|draft| {
                        draft.outdated
                            && before.is_some_and(|before| {
                                before
                                    .drafts
                                    .iter()
                                    .any(|kept| kept.draft_id == draft.draft_id && !kept.outdated)
                            })
                    })
                    .count()
            });
            if newly_outdated == 1 {
                self.say("1 draft is outdated", cx);
            } else if newly_outdated > 1 {
                self.say(format!("{newly_outdated} drafts are outdated"), cx);
            }
        }

        let threads_changed = match (active_review(old), review) {
            (Some(old), Some(new)) => {
                old.review_id != new.review_id
                    || !Arc::ptr_eq(&old.files, &new.files)
                    || old.target != new.target
                    || old.threads.found != new.threads.found
                    || old.diff_refs != new.diff_refs
            }
            (None, None) => false,
            _ => true,
        };
        if threads_changed {
            self.threads = review.map_or_else(Arc::default, |review| place_threads(review));
        }

        let job = running_job(&state);
        // a finished job leaves the note: the pane still parses the diff
        if job.is_some() && running_job(old).is_none() {
            self.loading_note = false;
            self.loading_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(LOADING_DELAY_MS))
                    .await;
                this.update(cx, |this, cx| {
                    this.loading_note = true;
                    cx.notify();
                })
                .ok();
            }));
        }

        let new_notice = state
            .notices
            .iter()
            .any(|notice| !old.notices.contains(notice));
        if new_notice {
            self.message = None;
            self.message_task = None;
        }
        if matches!(state.refresh, Refresh::Done(_)) && old.refresh != state.refresh {
            self.say("Up to date", cx);
        }

        for project in state.projects.iter() {
            let before = old
                .projects
                .iter()
                .find(|old| old.project_id == project.project_id);
            if before.is_none_or(|old| old.work != project.work)
                && let Work::Done { text, .. } | Work::Failed { text, .. } = &project.work
            {
                self.say(display_text(text), cx);
            }
        }

        let opened_name = opened_project(&state).and_then(|(project, repo)| {
            let reopened = opened_project(old).is_some_and(|(_, old)| Arc::ptr_eq(old, repo));
            (!reopened).then(|| display_text(&project.name))
        });
        if let Some(name) = opened_name {
            self.say(format!("Opened {name}"), cx);
        }

        match (git_blocks(old), git_blocks(&state)) {
            (false, true) => self.retry_focus.focus(window, cx),
            (true, false) => self.focus.focus(window, cx),
            _ => {}
        }

        if self.target_picker.read(cx).is_open()
            && !(opened_project(&state).is_some() && active_review(&state).is_some())
        {
            self.close_pickers(window, cx);
        }

        let shown = review.filter(|review| {
            review.load == Load::Ready || !review.files.is_empty() || review.mr.is_some()
        });
        let diff = self.review_pane.read(cx).diff().read(cx).focus_handle(cx);
        let editor = self.file_view.read(cx).editor_focus(cx);
        let diff_gone = diff_shown(old) && !diff_shown(&state) && diff.contains_focused(window, cx);
        // the close button or a file without text leaves focus on the root, not in the editor
        let file_gone = file_shown(old)
            && !file_shown(&state)
            && (self.focus.is_focused(window)
                || editor.is_some_and(|editor| editor.contains_focused(window, cx)));
        if diff_gone || file_gone {
            self.restore_focus(window, cx);
        }
        if let Some(review) = shown {
            let settings = active_settings(&state);
            // staging that failed leaves `Idle`: this load didn't take a hunk out of the view
            let hunk_failed =
                active_project(&state).is_some_and(|project| project.work == Work::Idle);
            self.review_pane.update(cx, |pane, cx| {
                if hunk_failed {
                    pane.hunk_failed(review.load_id);
                }
                pane.show(
                    review,
                    &settings,
                    state.hide_whitespace,
                    state.hide_viewed,
                    window,
                    cx,
                );
                if drafts_changed {
                    pane.show_drafts(self.drafts.clone(), cx);
                }
            });
        }
        if let Some(review) = review.filter(|_| review_changed) {
            self.review_pane.update(cx, |pane, cx| {
                pane.show_threads(review, self.threads.clone(), cx)
            });
            // the diff takes the focus with its files, which come later or never
            if self.overview_on_screen(cx) && self.focus.is_focused(window) {
                self.restore_focus(window, cx);
            }
        }
        let posts_changed = !Arc::ptr_eq(&old.posts, &state.posts);
        if let Some(review) = review.filter(|_| review_changed || posts_changed) {
            let posts: Vec<_> = state
                .posts_of(review)
                .map(|(job_id, post)| (job_id, post.clone()))
                .collect();
            self.review_pane
                .update(cx, |pane, cx| pane.show_posts(posts, window, cx));
        }
        if let Some((project, review)) = active_project(&state).zip(review) {
            self.commit_box.update(cx, |commit_box, cx| {
                commit_box.show(project, review, window, cx)
            });
        }
        if let Some(review) = review {
            self.submit_form
                .update(cx, |form, cx| form.show(review, window, cx));
        }
        let posted = self
            .submit_form
            .update(cx, |form, cx| form.follow(&state, window, cx));
        if let Some((comments, verdict)) = posted
            && let Some(Target::Mr { forge, number, .. }) = review.map(|review| &review.history)
        {
            if self.submit_form.read(cx).is_open() {
                self.set_submit(false, cx);
                self.focus_diff(window, cx);
            }
            self.say(done_text(*forge, *number, comments, verdict), cx);
        }

        if let Some(review) = review {
            let hide_viewed = state.hide_viewed;
            self.changes
                .update(cx, |changes, cx| changes.show(review, hide_viewed, cx));
            self.explorer
                .update(cx, |explorer, cx| explorer.show(review, cx));
            let tree = self.explorer.read(cx).tree.clone();
            if tree.read(cx).focus_handle(cx).is_focused(window) {
                select_first(&tree, cx);
            }
            self.history
                .update(cx, |history, cx| history.show(review, cx));
            if let Some(file) = &review.open_file {
                self.file_view
                    .update(cx, |view, cx| view.show(review.review_id, file, window, cx));
                // the file view has no editor to watch until a file has text
                if self.editor_watch.is_none()
                    && let Some(editor) = self.file_view.read(cx).editor_focus(cx)
                {
                    self.editor_watch =
                        Some(cx.on_focus_in(&editor, window, |this, _, cx| this.stop_writing(cx)));
                }
            }
        }
        self.list_files_if_shown(false);
    }

    fn handle_sidebar(
        &mut self,
        event: &SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SidebarEvent::Send(message) => {
                self.say_opening(message, cx);
                self.send(message.clone(), cx);
            }
            SidebarEvent::Jump(path) => self.jump(path.clone(), window, cx),
            SidebarEvent::Say(text) => self.say(*text, cx),
            SidebarEvent::Show(part, path) => self.show_file(*part, path.clone(), window, cx),
            SidebarEvent::Change(change) => self.change(change.clone(), cx),
            SidebarEvent::Overview => {
                self.close_file();
                self.review_pane
                    .update(cx, |pane, cx| pane.open_overview(window, cx));
            }
            SidebarEvent::ShowNew => self.show_new(cx),
        }
    }

    fn show_file(
        &mut self,
        part: Part,
        path: Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = active_review(&self.state) else {
            return;
        };
        let on_screen = || review.files.iter().any(|file| file.new_path == path);
        if review.part == part && (review.load == Load::Ready || on_screen()) {
            self.jump(path, window, cx);
            return;
        }
        self.close_file();
        self.core.send(UiMsg::ShowPart(review.review_id, part));
        let path = SharedString::from(path);
        self.review_pane
            .update(cx, |pane, cx| pane.jump_when(part, path, cx));
        self.focus_diff(window, cx);
    }

    fn show_all(&mut self) {
        if let Some(review) = active_review(&self.state) {
            self.core.send(UiMsg::ShowPart(review.review_id, Part::All));
        }
    }

    fn show_new(&mut self, cx: &mut Context<Self>) {
        let Some(review) = active_review(&self.state) else {
            return;
        };
        let Some(target) = new_target(review) else {
            return;
        };
        let rewritten = review.past.since.rewritten;
        if target != review.target {
            self.send(UiMsg::OpenReview(review.project_id, target), cx);
        }
        // after `send`, which can say that the comment is kept
        if rewritten {
            self.say("History was rewritten, showing the full diff", cx);
        }
    }

    fn show_all_commits(&mut self, cx: &mut Context<Self>) {
        let Some(review) = active_review(&self.state) else {
            return;
        };
        let message = UiMsg::OpenReview(review.project_id, review.history.clone());
        self.send(message, cx);
    }

    fn toggle_rebase_changes(&mut self, cx: &mut Context<Self>) {
        let Some(review) = active_review(&self.state) else {
            return;
        };
        let Some((_, target)) = rebase_toggle(review) else {
            return;
        };
        self.send(UiMsg::OpenReview(review.project_id, target), cx);
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        let seen = self.review_pane.read(cx).shown();
        self.change_seen(change, seen, false, cx);
    }

    // a menu's line numbers belong to the load it was built on, which may no longer be on screen
    fn change_seen(
        &mut self,
        change: Change,
        seen: Option<JobId>,
        back: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((project, review)) = active_project(&self.state).zip(active_review(&self.state))
        else {
            return false;
        };
        let why_not = blocked(project, review, self.state.hide_whitespace, &change);
        let review_id = review.review_id;
        if let Some(text) = why_not {
            self.say(display_text(&text), cx);
            return false;
        }
        let Some(seen) = seen else {
            self.say("Wait for git to finish", cx);
            return false;
        };
        self.core
            .send(UiMsg::Write(review_id, seen, change.clone()));
        self.review_pane
            .update(cx, |pane, cx| pane.sent(&change, back, cx));
        true
    }

    // the view decides, never the state of the file, so pressing twice never undoes
    fn stage_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.diff_on_screen() {
            return;
        }
        let highlighted = self.highlighted_file(window, cx);
        let Some(path) = self.review_pane.read(cx).target(highlighted) else {
            return;
        };
        let files = Files::One(Arc::from(&*path));
        let part = active_review(&self.state).map(|review| review.part);
        let change = match part {
            Some(Part::Staged) => Change::Unstage(files),
            _ => Change::Stage(files),
        };
        let seen = self.review_pane.read(cx).shown();
        // the file stays in `All`, so no reload would move on
        if self.change_seen(change, seen, false, cx) && part == Some(Part::All) {
            self.review_pane
                .update(cx, |pane, cx| pane.move_file_from(Some(&path), true, cx));
        }
    }

    fn highlighted_file(&self, window: &Window, cx: &App) -> Option<Arc<str>> {
        self.changes
            .read(cx)
            .selected_row(window, cx)
            .map(|(_, path)| path)
            .filter(|path| &**path != OVERVIEW)
            .or_else(|| selected_file(&self.explorer.read(cx).tree, window, cx))
    }

    fn save_message(&mut self, cx: &mut App) {
        let text = self
            .commit_box
            .update(cx, |commit_box, cx| commit_box.take_unsaved(cx));
        if let Some((text, review)) = text.zip(active_review(&self.state)) {
            self.core.send(UiMsg::SetMessage(review.review_id, text));
        }
        self.save_summary(cx);
    }

    fn save_summary(&mut self, cx: &mut App) {
        let message = self
            .submit_form
            .update(cx, |form, cx| form.take_unsaved(cx));
        if let Some(message) = message {
            self.core.send(message);
        }
    }

    fn set_submit(&mut self, open: bool, cx: &mut Context<Self>) {
        let review_id = active_review(&self.state)
            .filter(|review| open && matches!(review.history, Target::Mr { .. }))
            .map(|review| review.review_id);
        match review_id {
            Some(review_id) => self.core.send(UiMsg::CheckSubmit(review_id)),
            None => self.save_summary(cx),
        }
        self.submit_form
            .update(cx, |form, cx| form.set_open(review_id.is_some(), cx));
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(review) = active_review(&self.state) else {
            return;
        };
        let review_id = review.review_id;
        let rows = self.submit_rows(review);
        let draft_ids: Vec<_> = rows
            .sent
            .iter()
            .map(|placed| placed.draft.draft_id)
            .collect();
        let browser: Vec<_> = self
            .state
            .submission
            .browser
            .iter()
            .map(|draft| draft.draft_note_id)
            .collect();

        let verdict = self.verdict(cx);

        // a press moves no focus, so no blur saves the summary, and saved later it would come back
        self.save_summary(cx);
        let input = self
            .submit_form
            .update(cx, |form, cx| form.input(draft_ids, browser, verdict, cx));
        self.core.send(UiMsg::Submit(review_id, input));
    }

    fn verdict(&self, cx: &App) -> Verdict {
        let selected = self.submit_form.read(cx).selected();
        self.state.submission.verdict(selected)
    }

    // only a comment on its way by itself leaves the list
    fn submit_rows(&self, review: &Review) -> Listed<'_> {
        let comments: Vec<_> = self
            .state
            .posts_of(review)
            .filter(|(_, post)| post.state == PostState::Running)
            .map(|(_, post)| &post.write)
            .filter(|write| matches!(write, ForgeWrite::Comment { .. }))
            .collect();
        listed(review, &self.drafts, |draft| {
            comments
                .iter()
                .any(|write| write.carries(&draft.anchor, &draft.body))
        })
    }

    fn change_rows(&self) -> Vec<(&'static str, Box<dyn Action>)> {
        let Some(review) = drawn_review(&self.state) else {
            return Vec::new();
        };
        if matches!(review.history, Target::Mr { .. }) {
            let rebase = rebase_toggle(review).map(|(label, _)| label);
            let rows: [(bool, &'static str, Box<dyn Action>); 3] = [
                (
                    has_hidden_new(review),
                    "Show changes since last review",
                    Box::new(ShowNew),
                ),
                (
                    review.target != review.history,
                    "Show all changes",
                    Box::new(ShowAllCommits),
                ),
                (
                    rebase.is_some(),
                    rebase.unwrap_or_default(),
                    Box::new(ToggleRebaseChanges),
                ),
            ];
            return listed_rows(rows);
        }
        if review.target != Target::WorkingTree || review.staging.conflicts {
            return Vec::new();
        }
        let staging = &review.staging;
        let staged = !staging.staged.is_empty();
        let file_label = if review.part == Part::Staged {
            "Unstage file"
        } else {
            "Stage file"
        };
        let hunk_label = if review.part == Part::Staged {
            "Unstage hunk"
        } else {
            "Stage hunk"
        };
        let rows: [(bool, &'static str, Box<dyn Action>); 7] = [
            (self.diff_on_screen(), file_label, Box::new(StageFile)),
            (self.diff_on_screen(), hunk_label, Box::new(StageHunk)),
            (
                !staging.unstaged.is_empty(),
                "Stage all",
                Box::new(StageAll),
            ),
            (staged, "Unstage all", Box::new(UnstageAll)),
            (staged, "Commit", Box::new(Commit)),
            (staged, "Write commit message", Box::new(WriteCommit)),
            (staging.push.is_some(), "Push", Box::new(Push)),
        ];
        listed_rows(rows)
    }

    fn stop_writing(&mut self, cx: &mut Context<Self>) {
        self.review_pane.update(cx, |pane, _| pane.stop_writing());
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let owed = owed_by_server(&self.state);
        // an MR that is still opening takes no look, so it must not start the wait
        let message = owed.or_else(|| {
            active_review(&self.state)
                .filter(|review| {
                    matches!(review.history, Target::Mr { .. }) && review.diff_refs.is_some()
                })
                .map(|review| UiMsg::Look(review.review_id))
        });
        let Some(message) = message else {
            return;
        };
        let now = cx.background_executor().now();
        if self
            .looked
            .is_some_and(|at| now.duration_since(at) < LOOK_EVERY)
        {
            return;
        }
        self.looked = Some(now);
        self.send(message, cx);
    }

    fn refresh_review(&mut self, cx: &mut Context<Self>) {
        let Some(review) = active_review(&self.state) else {
            return;
        };
        let message = match review.load {
            Load::Failed(_) => UiMsg::OpenReview(review.project_id, review.target.clone()),
            _ => UiMsg::Refresh(review.review_id),
        };
        self.send(message, cx);
    }

    fn send(&mut self, message: UiMsg, cx: &mut Context<Self>) {
        let closes_review = matches!(
            message,
            UiMsg::OpenProject(_)
                | UiMsg::OpenReview(..)
                | UiMsg::CheckCommit(..)
                | UiMsg::OpenMr(..)
        );
        // sent first: once the core has dropped the review, the comment has nowhere to go
        if closes_review
            && let Some(comment) = self
                .review_pane
                .update(cx, |pane, cx| pane.take_comment(cx))
        {
            self.core.send(comment);
            self.say("Comment kept as a draft", cx);
        }
        if closes_review {
            self.save_message(cx);
        }
        self.core.send(message);
    }

    fn say_opening(&mut self, message: &UiMsg, cx: &mut Context<Self>) {
        if let UiMsg::OpenInEditor(_, path, line) = message {
            self.say(format!("Opening {}:{line}", display_text(path)), cx);
        }
    }

    fn list_files_if_shown(&self, retry_failed: bool) {
        if self.sidebar_tab != EXPLORER_TAB {
            return;
        }
        let Some(review) = active_review(&self.state) else {
            return;
        };
        if matches!(review.target, Target::Mr { .. }) && review.diff_refs.is_none() {
            return;
        }
        let list = match review.listing {
            Listing::Idle => true,
            Listing::Failed(_) => retry_failed,
            _ => false,
        };
        if list {
            self.core.send(UiMsg::ListFiles(review.review_id));
        }
    }

    pub fn review_pane(&self) -> &Entity<ReviewPane> {
        &self.review_pane
    }

    fn jump(&mut self, path: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_file();
        self.review_pane.update(cx, |pane, cx| pane.jump(&path, cx));
        self.focus_diff(window, cx);
    }

    fn go_to_draft(&mut self, draft_id: DraftId, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self
            .drafts
            .iter()
            .find(|placed| placed.draft.draft_id == draft_id && placed.place == Place::Gone)
            .and_then(|placed| match &placed.draft.anchor {
                DraftAnchor::Line { path, .. } | DraftAnchor::File { path } => Some(path.clone()),
                DraftAnchor::Reply { .. } | DraftAnchor::Edit { .. } | DraftAnchor::General => None,
            });
        if let Some(path) = gone {
            // in a part view the file may just be in the other part
            if active_review(&self.state).is_some_and(|review| review.part != Part::All) {
                self.show_file(Part::All, path, window, cx);
            } else if active_review(&self.state)
                .is_some_and(|review| matches!(review.history, Target::Mr { .. }))
            {
                self.set_submit(true, cx);
            } else {
                self.set_export(true, window, cx);
            }
            return;
        }
        self.close_file();
        self.review_pane
            .update(cx, |pane, cx| pane.go_to_draft(draft_id, cx));
        self.focus_diff(window, cx);
    }

    fn go_to_thread(&mut self, thread_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_file();
        self.review_pane
            .update(cx, |pane, cx| pane.go_to_thread(thread_id, cx));
        self.focus_diff(window, cx);
    }

    fn close_file(&self) {
        if let Some(review) = active_review(&self.state)
            && review.open_file.is_some()
        {
            self.core.send(UiMsg::CloseFile(review.review_id));
        }
    }

    fn focus_diff(&self, window: &mut Window, cx: &mut Context<Self>) {
        let diff = self.review_pane.read(cx).diff().read(cx).focus_handle(cx);
        diff.focus(window, cx);
    }

    fn go_to_paths(&self) -> Vec<Arc<str>> {
        let Some(review) = active_review(&self.state) else {
            return Vec::new();
        };
        review
            .files
            .iter()
            .filter(|file| is_shown(review, file, self.state.hide_viewed))
            .map(|file| file.new_path.clone())
            .collect()
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = paths.await else {
                return;
            };
            this.update(cx, |this, cx| match result {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.send(UiMsg::OpenProject(Source::Local { path }), cx);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    warn!(error = ?error, "folder picker failed");
                    this.say(format!("Couldn't open the folder picker: {error}"), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn close_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut closed = self.export.take().is_some();
        if self.submit_form.read(cx).is_open() {
            self.set_submit(false, cx);
            closed = true;
        }
        for picker in [self.project_picker.clone(), self.target_picker.clone()] {
            if picker.read(cx).is_open() {
                picker.update(cx, |picker, cx| picker.set_open(false, window, cx));
                closed = true;
            }
        }
        closed
    }

    fn sidebar_focus(&self, cx: &App) -> FocusHandle {
        match self.sidebar_tab {
            EXPLORER_TAB => self.explorer.read(cx).tree.read(cx).focus_handle(cx),
            CHANGES_TAB => self.changes.read(cx).tree.read(cx).focus_handle(cx),
            _ => self.history.read(cx).focus.clone(),
        }
    }

    fn focus_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_focus(cx).contains_focused(window, cx) {
            self.restore_focus(window, cx);
            return;
        }
        self.reveal_sidebar(window, cx);
        self.sidebar_focus(cx).focus(window, cx);
        match self.sidebar_tab {
            EXPLORER_TAB => select_first(&self.explorer.read(cx).tree.clone(), cx),
            CHANGES_TAB => select_first(&self.changes.read(cx).tree.clone(), cx),
            _ => self
                .history
                .update(cx, |history, cx| history.select_first(cx)),
        }
    }

    fn write_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let staged =
            active_review(&self.state).is_some_and(|review| !review.staging.staged.is_empty());
        if !staged {
            self.say("Nothing is staged", cx);
            return;
        }

        self.reveal_sidebar(window, cx);
        self.sidebar_tab = CHANGES_TAB;
        self.message_focus(cx).focus(window, cx);
        cx.notify();
    }

    fn message_focus(&self, cx: &App) -> FocusHandle {
        self.commit_box.read(cx).message().read(cx).focus_handle(cx)
    }

    // closed first: a palette row runs before the palette hands the focus back
    fn reveal_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_pickers(window, cx);
        self.close(window, cx);

        // `toggle` also ends zen mode, and would close an open panel
        let workbench = self.workbench.read(cx);
        if !workbench.panels().left.open {
            self.toggle(Side::Left, window, cx);
        } else if workbench.zen() {
            self.workbench
                .update(cx, |workbench, cx| workbench.toggle_zen(cx));
        }
    }

    // `close` first: the popover hands the focus back to what had it, and a palette's field is gone by then
    fn open_picker(
        &mut self,
        picker: Entity<PickerState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // closing and reopening in one update is no change for the popover
        if picker.read(cx).is_open() {
            return;
        }
        self.close_pickers(window, cx);
        self.close(window, cx);
        picker.update(cx, |picker, cx| picker.set_open(true, window, cx));
    }

    fn has_diff(&self) -> bool {
        diff_shown(&self.state)
    }

    // a plain file opened from Explorer lies over the diff
    fn diff_on_screen(&self) -> bool {
        self.has_diff() && !file_shown(&self.state)
    }

    // the pane may still hold an older merge request behind a failed one
    fn overview_on_screen(&self, cx: &App) -> bool {
        drawn_review(&self.state).is_some_and(|review| review.open_file.is_none())
            && self.review_pane.read(cx).on_overview()
    }

    fn target_rows(&self, review: &Review, cx: &App) -> PickerRows {
        let query = self.target_picker.read(cx).query(cx);
        let current = title_target(review);
        let list = self.state.mr_lists.get(&review.project_id);
        let plain = |items| PickerSection {
            heading: None,
            items,
        };

        let mut choices = target_items(&self.target_choices, current);
        // without a list the picker is as before: every choice in the first section
        let branches = list.map_or_else(PickerSection::default, |_| PickerSection {
            heading: Some("Local".into()),
            items: choices.split_off(1),
        });
        let [requested, mine, open] = mr_sections(list, current);
        let typed = reads_as_mr(&query).then(|| open_item(&query));

        PickerRows {
            sections: vec![
                plain(choices),
                requested,
                mine,
                open,
                branches,
                plain(typed.into_iter().collect()),
            ],
            note: mr_note(list),
        }
    }

    fn open_in_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = drawn_review(&self.state) else {
            return;
        };
        let tree_path = self.highlighted_file(window, cx);
        let target = match (tree_path, &review.open_file) {
            (Some(path), _) => Some((path, 1)),
            (None, Some(file)) => Some((file.path.clone(), self.file_view.read(cx).line(cx))),
            (None, None) => None,
        };
        match target {
            Some((path, line)) => {
                let message = UiMsg::OpenInEditor(review.review_id, path, line);
                self.handle_sidebar(&SidebarEvent::Send(message), window, cx);
            }
            None => self.drive_pane(cx, |pane, cx| pane.open_in_editor(cx)),
        }
    }

    // the pane's keys are handled on the root: they also work while a sidebar tree has the focus
    fn drive_pane(
        &self,
        cx: &mut Context<Self>,
        drive: impl FnOnce(&mut ReviewPane, &mut Context<ReviewPane>),
    ) {
        if self.diff_on_screen() || self.overview_on_screen(cx) {
            self.review_pane.update(cx, drive);
        }
    }

    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if git_blocks(&self.state) {
            self.retry_focus.focus(window, cx);
        } else if file_shown(&self.state) {
            self.file_view
                .read(cx)
                .editor_focus(cx)
                .unwrap_or_else(|| self.focus.clone())
                .focus(window, cx);
        } else {
            self.focus_review(window, cx);
        }
    }

    fn focus_review(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_diff() || self.overview_on_screen(cx) {
            self.review_pane
                .update(cx, |pane, cx| pane.focus(window, cx));
        } else {
            self.focus.focus(window, cx);
        }
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_pickers(window, cx) {
            self.restore_focus(window, cx);
        } else {
            self.close(window, cx);
            if let Some(focus) = self.before_overlay.take() {
                focus.focus(window, cx);
            }
        }
    }

    fn open_settings(&mut self, page: Option<Page>, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_pickers(window, cx) {
            self.restore_focus(window, cx);
        }

        match &self.settings_window {
            SettingsWindow::Opening => return,
            SettingsWindow::Open { handle, view, .. } => {
                let view = view.clone();
                handle
                    .update(cx, |_, window, cx| {
                        window.activate_window();
                        if let Some(page) = page {
                            view.update(cx, |view, cx| view.show_page(page, window, cx));
                        }
                    })
                    .ok();
                return;
            }
            SettingsWindow::Closed => {}
        }

        self.settings_window = SettingsWindow::Opening;
        let core = self.core.clone();
        let options = settings_window_options(cx);
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            let view = cx.new(|cx| SettingsView::new(core, window, cx));
            if let Some(page) = page {
                view.update(cx, |view, cx| view.show_page(page, window, cx));
            }
            view
        });
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            this.update(cx, |this, cx| {
                this.settings_window = match opened {
                    Ok((handle, view)) => {
                        debug!("settings window opened");
                        let workspace = cx.weak_entity();
                        let closed = cx.on_window_closed(move |cx, window_id| {
                            if window_id == handle.window_id() {
                                workspace
                                    .update(cx, |this, _| {
                                        this.settings_window = SettingsWindow::Closed
                                    })
                                    .ok();
                            }
                        });
                        SettingsWindow::Open {
                            handle,
                            view,
                            _closed: closed,
                        }
                    }
                    Err(error) => {
                        warn!(error = ?error, "settings window failed to open");
                        SettingsWindow::Closed
                    }
                };
            })
            .ok();
        })
        .detach();
    }

    fn loading_text(&self, cx: &App) -> Option<String> {
        let parsing = self.diff_on_screen() && !self.review_pane.read(cx).is_ready();
        if !self.loading_note || (running_job(&self.state).is_none() && !parsing) {
            return None;
        }
        if let Some(opening) = &self.state.opening {
            let name = opening.forge.mr_name(opening.number);
            return Some(format!("Checking out {name}…"));
        }
        let project = active_project(&self.state)?;
        let what = match &project.load {
            ProjectLoad::Loading { .. } => display_text(&project.name).to_string(),
            _ => {
                let review = active_review(&self.state)?;
                // a refresh is of the whole MR, whatever is narrowed on screen
                let refreshing = matches!(self.state.refresh, Refresh::Running(_));
                target_label(if refreshing {
                    &review.history
                } else {
                    &review.target
                })
            }
        };
        Some(format!("Loading {what}…"))
    }

    fn failed(
        &self,
        title: String,
        error: SharedString,
        retry: UiMsg,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let retry = outline_button("retry-load", "Retry", cx)
            .on_click(cx.listener(move |this, _, _, cx| this.send(retry.clone(), cx)));

        let accounts = about_account(&error).then(|| {
            outline_button("open-accounts", "Open Accounts", cx).on_click(cx.listener(
                |this, _, window, cx| this.open_settings(Some(Page::Accounts), window, cx),
            ))
        });

        failed_state(title, display_text(&error), cx)
            .child(
                h_flex()
                    .gap(px(FAILED_BUTTON_GAP))
                    .child(retry)
                    .children(accounts),
            )
            .into_any_element()
    }

    fn start_screen(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = "Open a project";
        let open_folder = start_row("open-folder", "Open folder…", None, cx)
            .on_click(cx.listener(|this, _, _, cx| this.open_folder(cx)));
        let add_ssh = start_row("add-ssh", "Add ssh remote…", None, cx).on_click(
            cx.listener(|this, _, window, cx| this.open_settings(Some(Page::Remotes), window, cx)),
        );
        let palette = start_row(
            "start-palette",
            "Command palette",
            key_text(&OpenCommandPalette, cx),
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.open(Overlay::Commands, window, cx)));
        let settings = start_row(
            "start-settings",
            "Settings",
            key_text(&OpenSettings, cx),
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.open_settings(None, window, cx)));
        let shortcuts = start_row(
            "start-shortcuts",
            "Keyboard shortcuts",
            key_text(&ShowKeyboardShortcuts, cx),
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.open(Overlay::Shortcuts, window, cx)));

        div()
            .id("start")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .p(px(START_PADDING))
            .child(
                v_flex()
                    .flex_none()
                    // unlike `justify_center`, keeps the top reachable when the center is short
                    .my_auto()
                    .w(px(START_WIDTH))
                    .max_w_full()
                    .gap(px(START_GROUP_GAP))
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .px(px(START_TITLE_PADDING))
                                    .mb(px(START_TITLE_GAP))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title)
                                    .test_text(title),
                            )
                            .child(open_folder)
                            .child(add_ssh),
                    )
                    .child(v_flex().child(palette).child(settings).child(shortcuts)),
            )
            .test_support()
            .into_any_element()
    }

    fn center(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(project) = active_project(&self.state) else {
            return self.start_screen(cx);
        };

        if let ProjectLoad::Failed(error) = &project.load {
            return self.failed(
                format!("Couldn't load {}", display_text(&project.name)),
                error.to_string().into(),
                UiMsg::OpenProject(project.source.clone()),
                cx,
            );
        }

        match active_review(&self.state) {
            Some(review) => match &review.load {
                Load::Failed(error) => self.failed(
                    format!("Couldn't load {}", target_label(&review.target)),
                    error.to_string().into(),
                    UiMsg::OpenReview(review.project_id, review.target.clone()),
                    cx,
                ),
                // the keymap reaches the plain file's editor only through the diff's context
                _ if review.open_file.is_some() => div()
                    .key_context("Diff")
                    .size_full()
                    .child(self.file_view.clone())
                    .into_any_element(),
                _ if !review.files.is_empty() || self.review_pane.read(cx).on_overview() => self
                    .review_pane
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
                Load::Ready => self.no_changes(review, cx),
                Load::Loading { .. } => div().size_full().into_any_element(),
            },
            None => div().size_full().into_any_element(),
        }
    }

    fn no_changes(&self, review: &Review, cx: &mut Context<Self>) -> AnyElement {
        let target = &review.target;
        let compared = match target {
            Target::Pushes { from, to, .. } => Some((from.number, to.number)),
            _ => None,
        };
        let title: SharedString = if self.state.hide_whitespace {
            "No changes with whitespace hidden".into()
        } else if let Some((from, to)) = compared {
            format!("No changes between push {from} and push {to}").into()
        } else if review.part == Part::Staged {
            "Nothing is staged".into()
        } else if review.part == Part::Unstaged {
            "Everything is staged".into()
        } else if !review.staging.staged.is_empty() {
            "The staged changes are undone on disk".into()
        } else if *target == Target::WorkingTree {
            "No uncommitted changes".into()
        } else {
            "No changed files".into()
        };
        let narrowed = compared.is_some() || review.part != Part::All;
        let show_all = (!self.state.hide_whitespace && narrowed).then(|| {
            outline_button("show-all", "Show all changes", cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if compared.is_some() {
                        this.show_all_commits(cx);
                    } else {
                        this.show_all();
                    }
                },
            ))
        });
        let offers_another = self.target_choices.iter().any(|choice| choice != target);
        let pick_branch = outline_button("pick-branch", "Pick a branch", cx).on_click(cx.listener(
            |this, _, window, cx| {
                this.target_picker
                    .update(cx, |picker, cx| picker.set_open(true, window, cx));
            },
        ));

        empty_state(title, cx)
            .when(
                *target == Target::WorkingTree
                    && offers_another
                    && !self.state.hide_whitespace
                    && review.part == Part::All
                    && review.staging.staged.is_empty(),
                |view| view.child(pick_branch),
            )
            .children(show_all)
            .into_any_element()
    }

    fn toggle_diff_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.diff_on_screen() {
            return;
        }
        let pane = self.review_pane.read(cx);

        let ask = match pane.mode() {
            DiffMode::Split => DiffMode::Unified,
            _ => DiffMode::Split,
        };
        let width = pane.width();
        if ask == DiffMode::Split && width < px(SPLIT_MIN_WIDTH) {
            let workbench = self.workbench.read(cx);
            let right = workbench.panels().right;
            if right.open && !workbench.zen() && width + right.size >= px(SPLIT_MIN_WIDTH) {
                self.toggle(Side::Right, window, cx);
                self.split_hid_assistant = true;
            } else {
                self.say("Split needs a wider pane", cx);
            }
        }

        self.review_pane
            .update(cx, |pane, cx| pane.ask_mode(ask, cx));
    }

    fn blocker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !git_blocks(&self.state) {
            return None;
        }
        let detail = match &self.state.git {
            GitCheck::Ready => return None,
            GitCheck::Missing => "No git found on PATH. Install git 2.41 or newer with your package manager, then retry.".to_string(),
            GitCheck::TooOld { version, path } => format!(
                "Found git {version} at {}. Install a newer git with your package manager, then retry.",
                path.display()
            ),
        };
        let retry = primary_button("retry-git", "Retry", cx)
            .track_focus(&self.retry_focus)
            .on_click(cx.listener(|this, _, _, _| this.core.send(UiMsg::CheckGit)));

        Some(
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .bg(cx.global::<Palette>().editor)
                .child(
                    Empty::new()
                        .flex_none()
                        .max_w(px(EMPTY_MAX_WIDTH))
                        .header(
                            EmptyHeader::new()
                                .title(
                                    EmptyTitle::new()
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("rever needs git 2.41 or newer"),
                                )
                                .description(EmptyDescription::new().text_base().child(detail)),
                        )
                        .content(EmptyContent::new().child(retry)),
                )
                .into_any_element(),
        )
    }

    fn open(
        &mut self,
        overlay: fn(Entity<CommandState>) -> Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.is_none() {
            // a popover closes below, so its focus is nothing to go back to
            let popover = self.export.is_some() || self.submit_form.read(cx).is_open();
            self.before_overlay = window.focused(cx).filter(|_| !popover);
        }
        self.close_pickers(window, cx);
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.focus_handle(cx).focus(window, cx);
        self.overlay = Some(overlay(state));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.message = Some(text.into());
        self.message_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(MESSAGE_SECONDS))
                .await;
            this.update(cx, |this, cx| {
                this.message = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle(&self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        self.workbench
            .update(cx, |workbench, cx| workbench.toggle(side, window, cx));
    }

    fn unavailable(&self, button: Button, cx: &mut Context<Self>) -> Button {
        button.on_click(cx.listener(|this, _, _, cx| this.say("Not available yet", cx)))
    }

    fn panel_toggle(
        &self,
        id: &'static str,
        icon: IconName,
        side: Side,
        label: &'static str,
        action: &dyn Action,
        cx: &mut Context<Self>,
    ) -> Button {
        let panels = self.workbench.read(cx).panels();
        let open = match side {
            Side::Left => panels.left.open,
            Side::Bottom => panels.bottom.open,
            Side::Right => panels.right.open,
        };

        icon_button(id, icon, open, cx)
            .w(px(TOGGLE_WIDTH))
            .h(px(TOGGLE_HEIGHT))
            .rounded(px(TOGGLE_RADIUS))
            .toggled(open)
            .tooltip(hint(label, action, cx))
            .accessibility_label(format!("Toggle {}", label.to_lowercase()))
            .on_click(cx.listener(move |this, _, window, cx| this.toggle(side, window, cx)))
    }

    fn close_button(
        &self,
        id: &'static str,
        side: Side,
        label: &'static str,
        action: &dyn Action,
        cx: &mut Context<Self>,
    ) -> Button {
        icon_button(id, IconName::Close, false, cx)
            .h(px(HEAD_BUTTON_HEIGHT))
            .tooltip(hint("Close", action, cx))
            .accessibility_label(label)
            .on_click(cx.listener(move |this, _, window, cx| this.toggle(side, window, cx)))
    }

    fn comment(&mut self, suggest: bool, window: &mut Window, cx: &mut Context<Self>) {
        // the shortcut sheet runs its row before it closes, and closing would take the focus back
        if self.overlay.is_some() {
            self.close(window, cx);
        }
        self.drive_pane(cx, |pane, cx| pane.comment(suggest, window, cx));
    }

    fn end_comment(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        // closed first, or the shortcut sheet takes the focus back from the diff
        if self.overlay.is_some() {
            self.escape(window, cx);
        }
        if self.review_pane.read(cx).composer_text().is_some() {
            self.drive_pane(cx, |pane, cx| {
                if keep {
                    pane.add_comment(window, cx);
                } else {
                    pane.cancel_comment(window, cx);
                }
            });
        }
    }

    fn comment_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // closed first, or the shortcut sheet takes the focus back from the composer
        if self.overlay.is_some() {
            self.escape(window, cx);
        }
        if self.review_pane.read(cx).composer_text().is_some() {
            self.drive_pane(cx, |pane, cx| pane.comment_now(window, cx));
        } else if active_review(&self.state)
            .is_some_and(|review| review.mr.is_some() && review.target != review.history)
        {
            self.say("Check all commits to comment now", cx);
        }
    }

    fn set_export(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let exported = active_review(&self.state)
            .filter(|review| open && !matches!(review.history, Target::Mr { .. }));
        self.export = exported.map(|review| {
            let markdown = markdown(review, &self.drafts);
            let text = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(EXPORT_MIN_ROWS, EXPORT_MAX_ROWS)
                    .default_value(markdown.clone())
            });
            Export { markdown, text }
        });
        cx.notify();
    }

    fn copy_export(&mut self, cx: &mut Context<Self>) {
        if let Some(export) = self.export.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(export.markdown.to_string()));
            self.say("Review copied", cx);
        }
    }

    fn save_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Export { markdown, .. }) = self.export.take() else {
            return;
        };
        cx.notify();

        let folder = self.core.home_dir().unwrap_or(Path::new(""));
        let answer = cx.prompt_for_new_path(folder, Some("review.md"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = answer.await else {
                return;
            };
            this.update(cx, |this, cx| match result {
                Ok(Some(path)) => {
                    let name =
                        display_text(&path.file_name().unwrap_or_default().to_string_lossy());
                    this.core.send(UiMsg::Export(path, markdown));
                    this.say(format!("Saving {name}"), cx);
                }
                Ok(None) => {}
                Err(error) => {
                    warn!(error = ?error, "save dialog failed");
                    this.say(format!("Couldn't open the save dialog: {error}"), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn export_popover(&self, review: &Review, cx: &mut Context<Self>) -> Popover {
        let pane = self.review_pane.read(cx);
        let count = self
            .drafts
            .iter()
            .filter(|placed| !pane.posting(&placed.draft))
            .count();
        let trigger = counted(primary_button("export-review", "Export review", cx), count);

        let popover = Popover::new("export-popover")
            .anchor(Anchor::TopRight)
            .trigger(trigger)
            .open(self.export.is_some())
            // Copy is drawn only with drafts, and `Esc` needs the focus on something drawn
            .when(!self.drafts.is_empty(), |popover| {
                popover.track_focus(&self.copy_focus)
            })
            .on_open_change(
                cx.listener(|this, open: &bool, window, cx| this.set_export(*open, window, cx)),
            )
            .when_some(self.export.as_ref(), |popover, export| {
                popover.child(self.export_body(review, export, cx))
            });

        popover_frame(popover, cx)
            .p(px(EXPORT_PADDING))
            .w(px(EXPORT_WIDTH))
    }

    fn export_body(&self, review: &Review, export: &Export, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.global::<Palette>();
        if self.drafts.is_empty() {
            let text = "No comments to export";
            return div()
                .text_color(palette.muted)
                .child(text)
                .test_text(text)
                .into_any_element();
        }

        // until the files are there every draft looks gone
        let gone = self
            .drafts
            .iter()
            .filter(|placed| {
                review.load == Load::Ready
                    && review.part == Part::All
                    && placed.place == Place::Gone
            })
            .map(|placed| {
                self.gone_row(
                    review,
                    placed,
                    "Not in this diff",
                    "Not in this diff",
                    true,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let save = outline_button("export-save", "Save as…", cx)
            .on_click(cx.listener(|this, _, window, cx| this.save_export(window, cx)));
        let copy = primary_button("export-copy", "Copy", cx)
            .track_focus(&self.copy_focus)
            .on_click(cx.listener(|this, _, _, cx| this.copy_export(cx)));

        v_flex()
            .gap(px(EXPORT_GAP))
            .child(
                Textarea::new(&export.text)
                    .readonly(true)
                    .aria_label("Review markdown")
                    .bg(cx.global::<Palette>().editor)
                    .text_size(code_size(cx))
                    .font_family(cx.theme().mono_font_family.clone()),
            )
            .when(!gone.is_empty(), |body| {
                body.child(
                    v_flex()
                        .id("export-gone")
                        .max_h(px(GONE_MAX_HEIGHT))
                        .overflow_y_scroll()
                        .pt(px(GONE_PADDING_TOP))
                        .border_t_1()
                        .border_color(palette.line)
                        .children(gone),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(EXPORT_BUTTON_GAP))
                    .child(save)
                    .child(copy),
            )
            .into_any_element()
    }

    fn submit_popover(
        &self,
        review: &Review,
        project: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Popover {
        let trigger = if self.state.submitting(review) {
            primary_button("submit-review", "Submitting…", cx)
        } else {
            let count = self.submit_rows(review).sent.len();
            counted(primary_button("submit-review", "Submit review", cx), count)
        };
        let open = self.submit_form.read(cx).is_open();
        let summary = self.submit_form.focus_handle(cx);
        // neither the kit nor the frame limits the height
        let max_height =
            window.viewport_size().height - cx.global::<Metrics>().title_bar - px(SUBMIT_MARGIN);

        let popover = Popover::new("submit-popover")
            .anchor(Anchor::TopRight)
            .trigger(trigger)
            .open(open)
            .track_focus(&summary)
            .on_open_change(cx.listener(|this, open: &bool, _, cx| this.set_submit(*open, cx)))
            .when(open, |popover| {
                popover.child(self.submit_body(review, project, cx))
            });

        popover_frame(popover, cx)
            .p(px(SUBMIT_PADDING))
            .w(px(SUBMIT_WIDTH))
            .max_h(max_height)
    }

    fn submit_body(&self, review: &Review, project: &str, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let review_id = review.review_id;
        let submission = &self.state.submission;
        let submitting = self.state.submitting(review);
        let rows = self.submit_rows(review);
        let host = display_text(project.split('/').next().unwrap_or_default());
        let textarea = self.submit_form.read(cx).summary().clone();

        let verdict = self.verdict(cx);
        let verdicts = (submission.verdicts.len() > 1).then(|| {
            let offered = submission.verdicts.clone();
            let radios = offered.iter().map(|choice| {
                let (id, label) = match choice {
                    Verdict::Comment => ("verdict-comment", "Comment"),
                    Verdict::Approve => ("verdict-approve", "Approve"),
                    Verdict::RequestChanges => ("verdict-request-changes", "Request changes"),
                };
                Radio::new(id).label(label).text_base()
            });
            let group = RadioGroup::vertical("verdict-radios")
                .selected_index(offered.iter().position(|choice| *choice == verdict))
                .disabled(submitting)
                .children(radios)
                .on_click(cx.listener(move |this, &index: &usize, _, cx| {
                    this.submit_form
                        .update(cx, |form, cx| form.select(offered[index], cx));
                }));
            // the kit's group takes no name of its own
            div()
                .id("verdict")
                .flex_none()
                .role(Role::Group)
                .aria_label("Verdict")
                .child(group)
                .test_support()
        });

        let summary = div().flex_none().child(
            Textarea::new(&textarea)
                .readonly(submitting)
                .aria_label("Summary")
                .text_base()
                .bg(palette.editor),
        );

        let heading = (!submission.browser.is_empty()).then(|| {
            let text = format!("Your drafts on {host} are posted too");
            div()
                .px(px(GONE_ROW_PADDING_X))
                .text_size(px(GONE_META_SIZE))
                .text_color(palette.faint)
                .child(text.clone())
                .test_text(text)
        });
        let count = submission.browser.len() + rows.sent.len() + rows.gone.len();
        let render = cx.processor(Self::submit_list);
        let list = (count > 0).then(|| {
            div()
                .flex_none()
                .pt(px(GONE_PADDING_TOP))
                .border_t_1()
                .border_color(palette.line)
                .children(heading)
                .child(
                    uniform_list("submit-list", count, render)
                        .with_sizing_behavior(ListSizingBehavior::Infer)
                        .track_scroll(&self.submit_scroll)
                        .w_full()
                        .max_h(px(GONE_MAX_HEIGHT)),
                )
        });

        let problem = submission
            .problem
            .as_ref()
            .map(|text| div().flex_none().child(failure_text(text, palette.error)));

        // the check reads the comments too, and either can fail
        let failed = match (&submission.load, &review.threads.load) {
            (Some(Load::Failed(reason)), _) | (_, Load::Failed(reason)) => Some(reason),
            _ => None,
        };
        let ready = submission.load == Some(Load::Ready)
            && review.threads.load == Load::Ready
            && !review.placing();
        let checking = (failed.is_none() && !ready && !submitting).then(|| {
            let text = format!("Checking {host}…");
            div()
                .text_size(px(GONE_META_SIZE))
                .text_color(palette.faint)
                .child(text.clone())
                .test_text(text)
        });
        let reason = failed.map(|reason| {
            div()
                .id("submit-reason")
                .tooltip(text_tooltip(display_text(reason)))
                .child(failure_text(reason, palette.muted))
        });
        let retry = failed.is_some().then(|| {
            text_button("submit-retry", "Retry", cx).on_click(cx.listener(move |this, _, _, _| {
                this.core.send(UiMsg::CheckSubmit(review_id));
            }))
        });

        let narrowed = review.target != review.history;
        let nothing = verdict == Verdict::Comment
            && rows.sent.is_empty()
            && submission.browser.is_empty()
            && textarea.read(cx).value().trim().is_empty();
        let why_not = if submitting {
            None
        } else if narrowed {
            Some("Check all commits to submit")
        } else {
            (ready && nothing).then_some("Nothing to submit yet")
        };
        let label = if submitting {
            "Submitting…"
        } else {
            "Submit review"
        };
        let send = primary_button("submit-send", label, cx)
            // without its files the diff can't say which drafts it shows
            .disabled(submitting || narrowed || !ready || nothing || review.load != Load::Ready)
            .when_some(why_not, |button, why_not| button.tooltip(why_not))
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));

        v_flex()
            .min_h_0()
            .gap(px(SUBMIT_GAP))
            // in a low window these scroll, and the reason and the button stay
            .child(
                v_flex()
                    .id("submit-fields")
                    .min_h_0()
                    .overflow_y_scroll()
                    // else it would cut off the focus ring of the summary
                    .m(px(-FOCUS_RING_ROOM))
                    .p(px(FOCUS_RING_ROOM))
                    .gap(px(SUBMIT_GAP))
                    .children(verdicts)
                    .child(summary)
                    .children(list),
            )
            .children(problem)
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap(px(EXPORT_BUTTON_GAP))
                    .child(div().flex_1().min_w_0().children(reason).children(checking))
                    .children(retry)
                    .child(send),
            )
            .into_any_element()
    }

    fn submit_list(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut focused = None;
        let rows = range
            .filter_map(|index| {
                let focus = window.use_keyed_state(index, cx, |_, cx| cx.focus_handle());
                let focus = focus.read(cx).clone();
                let row = self.submit_entry(index, &focus, cx)?;
                if focus.contains_focused(window, cx) {
                    focused = Some(index);
                }
                let row = div().w_full().child(row);
                Some(row.into_any_element())
            })
            .collect();

        if let Some(index) = focused.filter(|_| focused != self.submit_focused) {
            let before = self.submit_focused.replace(index);
            // `Tab` reaches only rows that are drawn, so the next one has to be in view
            let next = if before.is_some_and(|before| before > index) {
                index.saturating_sub(1)
            } else {
                index + 1
            };
            self.submit_scroll
                .scroll_to_item(next, ScrollStrategy::Nearest);
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        rows
    }

    fn submit_entry(
        &self,
        index: usize,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let review = active_review(&self.state)?;
        let browser = &self.state.submission.browser;
        if let Some(draft) = browser.get(index) {
            let palette = *cx.global::<Palette>();
            let title = first_line(&draft.body);
            let location = short_location(&draft.anchor);
            let row = submit_row(title.clone(), location, false, palette)
                .id(("browser-draft", draft.draft_note_id))
                .tooltip(text_tooltip(title));
            return Some(row.into_any_element());
        }
        let rows = self.submit_rows(review);
        let index = index - browser.len();
        if let Some(placed) = rows.sent.get(index) {
            return Some(self.sent_row(placed, focus, cx));
        }
        let placed = rows.gone.get(index - rows.sent.len())?;
        let deletable = !self.state.submitting(review);
        // in this list only a GitHub review puts an outdated draft here
        let (why, hint) = if placed.draft.outdated {
            (
                "Outdated, not sent",
                "It is on an older version: edit it in the diff and use Comment now",
            )
        } else {
            ("Not in this diff", "Not in this diff")
        };
        let row = self.gone_row(review, placed, why, hint, deletable, cx);
        // around `Delete`, which takes the focus
        Some(div().track_focus(focus).child(row).into_any_element())
    }

    fn sent_row(
        &self,
        placed: &PlacedDraft,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let draft_id = placed.draft.draft_id;
        let title = first_line(&placed.draft.body);
        let location = short_location(&placed.draft.anchor);
        submit_row(title.clone(), location, placed.draft.outdated, palette)
            .id(("submit-row", draft_id.0))
            .role(Role::Button)
            .aria_label(title.clone())
            .on_any_mouse_down(press_like_a_button)
            .focus_visible(move |row| row.shadow(inset_ring(palette.accent)))
            .hover(|row| row.bg(palette.hover))
            .tooltip(text_tooltip(title))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_submit(false, cx);
                this.go_to_draft(draft_id, window, cx);
            }))
            .test_support()
            .track_focus(&focus.clone().tab_stop(true))
            .into_any_element()
    }

    fn gone_row(
        &self,
        review: &Review,
        placed: &PlacedDraft,
        why: &'static str,
        hint: &'static str,
        deletable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let (review_id, draft_id) = (review.review_id, placed.draft.draft_id);
        let body = display_text(placed.draft.body.lines().next().unwrap_or_default());
        let location = short_location(&placed.draft.anchor);
        let restore = UiMsg::RestoreDraft(review_id, placed.draft.clone());
        let delete = deletable.then(|| {
            text_button(("delete-draft", draft_id.0), "Delete", cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.core.send(UiMsg::DeleteDraft(review_id, draft_id));
                    this.undo = Some(("Draft deleted", restore.clone()));
                    cx.notify();
                },
            ))
        });

        h_flex()
            .flex_none()
            .gap(px(GONE_ROW_GAP))
            .px(px(GONE_ROW_PADDING_X))
            .py(px(GONE_ROW_PADDING_Y))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(GONE_LINE_GAP))
                    .child(div().truncate().child(body.clone()).test_text(body))
                    .child(
                        h_flex()
                            .gap(px(GONE_ROW_GAP))
                            .text_size(px(GONE_META_SIZE))
                            .text_color(palette.faint)
                            .child(div().child(location.clone()).test_text(location))
                            .child(
                                div()
                                    .id(("gone-why", draft_id.0))
                                    .min_w_0()
                                    .truncate()
                                    .text_color(palette.modified)
                                    .tooltip(text_tooltip(hint.into()))
                                    .child(why)
                                    .test_text(why),
                            ),
                    ),
            )
            .children(delete)
            .into_any_element()
    }
}

// rever's drafts that a press would post, or that the export holds
fn counted(button: Button, count: usize) -> Button {
    button.when(count > 0, |button| {
        let count = count.to_string();
        button.child(
            div()
                .text_base()
                .font_weight(FontWeight::NORMAL)
                .child(count.clone())
                .test_text(count),
        )
    })
}

fn submit_row(
    title: SharedString,
    location: SharedString,
    outdated: bool,
    palette: Palette,
) -> Div {
    let mark = outdated.then(|| {
        let text = "Outdated";
        div()
            .text_color(palette.modified)
            .child(text)
            .test_text(text)
    });
    v_flex()
        .flex_none()
        .min_w_0()
        .gap(px(GONE_LINE_GAP))
        .px(px(GONE_ROW_PADDING_X))
        .py(px(GONE_ROW_PADDING_Y))
        .child(div().truncate().child(title.clone()).test_text(title))
        .child(
            h_flex()
                .gap(px(GONE_ROW_GAP))
                .text_size(px(GONE_META_SIZE))
                .text_color(palette.faint)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(location.clone())
                        .test_text(location),
                )
                .children(mark),
        )
}

fn failure_text(text: &str, color: Hsla) -> impl IntoElement + use<> {
    let text = display_text(text);
    div()
        .line_clamp(SUBMIT_FAILURE_LINES)
        .text_color(color)
        .child(text.clone())
        .test_text(text)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let zen = self.workbench.read(cx).zen();
        let metrics = cx.global::<Metrics>();
        let bottom_max = window.viewport_size().height
            - metrics.title_bar
            - metrics.status_bar
            - px(DIFF_MIN_HEIGHT);

        let project = active_project(&self.state);
        let project_name = project.map(|project| display_text(&project.name));
        let project_label = project_name.as_ref().map_or_else(
            || "Open a project".to_string(),
            |name| split_name(name).0.to_string(),
        );
        let host = project.and_then(|project| match &project.source {
            Source::Ssh { host, .. } => Some(display_text(host)),
            Source::Local { .. } => None,
        });
        let host = host.map(|host| {
            div()
                .id("project-host")
                .min_w_0()
                .flex_shrink(HOST_SHRINK)
                .text_color(palette.muted)
                .tooltip(text_tooltip(host.clone()))
                .test_support()
                .child(div().truncate().child(host.clone()).test_text(host))
        });
        let project_trigger = picker("project-picker", project_label, cx)
            .font_weight(FontWeight::SEMIBOLD)
            .when_some(project_name, |trigger, name| trigger.tooltip(name));
        let project_picker = picker_popover(
            "project-popover",
            project_trigger,
            &self.project_picker,
            if self.project_picker.read(cx).is_open() {
                let mut sections = project_sections(&self.state);
                let query = self.project_picker.read(cx).query(cx);
                let typed = read_remote(query.trim()).map(|_| open_item(&query));
                sections.push(typed.into_iter().collect());
                sections
            } else {
                Vec::new()
            },
            cx,
        );
        let target_picker = project
            .is_some_and(|project| matches!(project.load, ProjectLoad::Ready(_)))
            .then(|| active_review(&self.state))
            .flatten()
            .map(|review| {
                let label = review_label(review);
                picker_popover(
                    "target-popover",
                    muted_picker("target-picker", "icons/git-branch.svg", label.clone(), cx)
                        .tooltip(label),
                    &self.target_picker,
                    if self.target_picker.read(cx).is_open() {
                        self.target_rows(review, cx)
                    } else {
                        PickerRows::default()
                    },
                    cx,
                )
            });
        // macOS has these in its menu bar
        let app_menu = (!cfg!(target_os = "macos")).then(|| app_menu(cx));
        let title = title_bar(cx).child(
            h_flex()
                .h_full()
                // from zero width, so that long titles shrink instead of widening the bar
                .w_0()
                .flex_1()
                .items_center()
                .gap(px(TITLE_GAP))
                .children(app_menu)
                .child(project_picker)
                .children(host)
                .children(target_picker)
                .child(div().flex_1())
                .children(
                    active_review(&self.state).map(|review| match &review.history {
                        Target::Mr { project, .. } => {
                            self.submit_popover(review, project, window, cx)
                        }
                        _ => self.export_popover(review, cx),
                    }),
                )
                .child(window_controls(window, cx)),
        );

        let tabs = ["Explorer", "Changes", "History"]
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                tab_button(
                    format!("sidebar-tab-{}", label.to_lowercase()),
                    label,
                    self.sidebar_tab == index,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar_tab = index;
                    this.list_files_if_shown(true);
                    cx.notify();
                }))
            })
            .collect::<Vec<_>>();
        let left = v_flex()
            .size_full()
            .child(panel_head(cx).children(tabs))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .children(active_review(&self.state).map(|_| match self.sidebar_tab {
                        EXPLORER_TAB => self.explorer.clone().into_any_element(),
                        CHANGES_TAB => self.changes.clone().into_any_element(),
                        _ => self.history.clone().into_any_element(),
                    })),
            )
            .when(
                self.sidebar_tab == CHANGES_TAB && active_review(&self.state).is_some(),
                |column| column.child(self.commit_box.clone()),
            );

        let center = self.center(cx);

        let close_terminal = self.close_button(
            "close-terminal",
            Side::Bottom,
            "Close terminal panel",
            &ToggleTerminal,
            cx,
        );
        let bottom = v_flex()
            .size_full()
            .child(
                panel_head(cx)
                    .bg(palette.panel)
                    .gap(px(TERMINAL_HEAD_GAP))
                    .child(panel_title("Terminal", cx))
                    .child(div().flex_1())
                    .child(close_terminal),
            )
            .child(div().flex_1());

        let new_chat = self.unavailable(
            icon_button("new-chat", IconName::Plus, false, cx)
                .tooltip("New conversation")
                .accessibility_label("New conversation")
                .h(px(HEAD_BUTTON_HEIGHT)),
            cx,
        );
        let close_assistant = self.close_button(
            "close-assistant",
            Side::Right,
            "Close assistant panel",
            &ToggleAssistant,
            cx,
        );
        let right = v_flex()
            .size_full()
            .child(
                panel_head(cx)
                    .child(panel_title("Assistant", cx))
                    .child(div().flex_1())
                    .child(new_chat)
                    .child(close_assistant),
            )
            .child(div().flex_1());

        let notices = self
            .state
            .notices
            .iter()
            .map(|notice| {
                let notice_id = notice.notice_id;
                let color = cx.global::<Palette>().error;
                let text = display_text(&notice.text);
                let account = about_account(&notice.text);
                let click = if account {
                    "click to open Accounts"
                } else {
                    "click to dismiss"
                };
                let button = notice_button(("notice", notice_id.0), text.clone(), color, cx)
                    .min_w_0()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.core.send(UiMsg::DismissNotice(notice_id));
                        if account {
                            this.open_settings(Some(Page::Accounts), window, cx);
                        }
                    }));
                div()
                    .id(("notice-tip", notice_id.0))
                    .min_w_0()
                    .tooltip(text_tooltip(format!("{text} ({click})").into()))
                    .child(button)
            })
            .collect::<Vec<_>>();
        let offline_note = active_review(&self.state)
            .and_then(|review| review.offline.as_deref())
            .map(|text| {
                let text = display_text(text);
                let note = div()
                    .id("offline")
                    .min_w_0()
                    .text_color(cx.global::<Palette>().error)
                    .tooltip(text_tooltip(text.clone()))
                    .test_support()
                    .child(div().truncate().child(text.clone()).test_text(text));
                let retry = notice_button("offline-retry", "Retry", palette.muted, cx)
                    .flex_none()
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_review(cx)));
                h_flex()
                    .min_w_0()
                    .gap(px(NOTICE_GAP))
                    .child(note)
                    .child(retry)
            });
        let newer_note = active_review(&self.state)
            .filter(|review| self.state.newer.as_ref() == Some(&review.history))
            .map(|_| {
                notice_button(
                    "newer-head",
                    "New push: refresh to see it",
                    palette.muted,
                    cx,
                )
                .tooltip(hint("Refresh the review", &RefreshReview, cx))
                .on_click(cx.listener(|this, _, _, cx| this.refresh_review(cx)))
            });
        let note = self.loading_text(cx).map(|text| status_note(text, cx));
        let blocker = self.blocker(cx);
        let workbench_visible = blocker.is_none();
        let split_note = self.split_hid_assistant.then(|| {
            notice_button(
                "split-note",
                "Assistant panel hidden for split",
                palette.muted,
                cx,
            )
            .tooltip("Show the assistant panel")
            .on_click(cx.listener(|this, _, window, cx| this.toggle(Side::Right, window, cx)))
        });
        let whitespace_note = self.state.hide_whitespace.then(|| {
            notice_button("whitespace-hidden", "Whitespace hidden", palette.muted, cx)
                .tooltip("Show whitespace changes")
                .on_click(cx.listener(|this, _, _, _| {
                    this.core.send(UiMsg::HideWhitespace(false));
                }))
        });
        let viewed_note = self.state.hide_viewed.then(|| {
            notice_button("viewed-hidden", "Viewed files hidden", palette.muted, cx)
                .tooltip("Show viewed files")
                .on_click(cx.listener(|this, _, _, _| {
                    this.core.send(UiMsg::HideViewed(false));
                }))
        });
        let undo_note = self.undo.as_ref().map(|(label, _)| {
            notice_button("undo-comment", *label, palette.muted, cx)
                .tooltip("Put it back")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some((_, message)) = this.undo.take() {
                        this.core.send(message);
                        cx.notify();
                    }
                }))
        });
        let work_note = active_project(&self.state)
            .and_then(|project| match &project.work {
                Work::Running {
                    change: Change::Commit(_),
                    ..
                } => Some("Committing…"),
                Work::Running {
                    change: Change::Push,
                    ..
                } => Some("Pushing…"),
                _ => None,
            })
            .map(|text| status_note(text, cx));
        let part_note = active_review(&self.state)
            .and_then(|review| match review.part {
                Part::All => None,
                Part::Staged => Some("Staged changes only"),
                Part::Unstaged => Some("Unstaged changes only"),
            })
            .map(|label| {
                notice_button("part-hidden", label, palette.muted, cx)
                    .tooltip("Show all changes")
                    .on_click(cx.listener(|this, _, _, _| this.show_all()))
            });
        let commits_note = active_review(&self.state)
            .filter(|review| *title_target(review) != review.target)
            .map(|review| {
                let (project_id, history) = (review.project_id, review.history.clone());
                let (label, tooltip): (SharedString, SharedString) = match &review.target {
                    Target::Pushes { from, to, rebase } => {
                        let pair = format!("Push {} to push {}", from.number, to.number);
                        let label = if from.diff_refs.base_sha == to.diff_refs.base_sha {
                            pair
                        } else if *rebase == Rebase::Hidden {
                            format!("{pair}, rebase-only changes hidden")
                        } else {
                            format!("{pair}, rebase changes included")
                        };
                        let tooltip = if *rebase == Rebase::Conflicts {
                            format!(
                                "Push {} conflicts with the new base. Click to show all changes",
                                from.number
                            )
                            .into()
                        } else {
                            "Show all changes".into()
                        };
                        (label.into(), tooltip)
                    }
                    _ => ("Some commits hidden".into(), "Show all commits".into()),
                };
                notice_button("commits-hidden", label, palette.muted, cx)
                    .tooltip(tooltip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send(UiMsg::OpenReview(project_id, history.clone()), cx);
                    }))
            });
        let pane = self.review_pane.read(cx);
        let diff_mode = self.diff_on_screen().then(|| pane.mode());
        let edit = pane.composer_edits();
        let whitespace_row = active_review(&self.state).map(|_| self.state.hide_whitespace);
        let viewed_row = active_review(&self.state).map(|_| self.state.hide_viewed);
        let mr = active_review(&self.state)
            .is_some_and(|review| matches!(review.history, Target::Mr { .. }));
        let sidebar = self.panel_toggle(
            "toggle-sidebar",
            IconName::PanelLeft,
            Side::Left,
            "Files panel",
            &ToggleSidebar,
            cx,
        );
        let terminal = self.panel_toggle(
            "toggle-terminal",
            IconName::PanelBottom,
            Side::Bottom,
            "Terminal panel",
            &ToggleTerminal,
            cx,
        );
        let assistant = self.panel_toggle(
            "toggle-assistant",
            IconName::PanelRight,
            Side::Right,
            "Assistant panel",
            &ToggleAssistant,
            cx,
        );

        v_flex()
            .size_full()
            .relative()
            .text_base()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.toggle(Side::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleAssistant, window, cx| {
                this.toggle(Side::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleTerminal, window, cx| {
                this.toggle(Side::Bottom, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleZen, _, cx| {
                this.workbench
                    .update(cx, |workbench, cx| workbench.toggle_zen(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| {
                let theme = if cx.theme().is_dark() {
                    Theme::Light
                } else {
                    Theme::Dark
                };
                this.core.send(UiMsg::SetSetting(Setting::Theme(theme)));
            }))
            .on_action(
                cx.listener(|this, _: &ToggleDiffMode, window, cx| {
                    this.toggle_diff_mode(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleWhitespace, _, _| {
                this.core
                    .send(UiMsg::HideWhitespace(!this.state.hide_whitespace));
            }))
            .on_action(cx.listener(|this, _: &StageFile, window, cx| this.stage_file(window, cx)))
            .on_action(cx.listener(|this, _: &StageHunk, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.stage_hunk(false, cx));
            }))
            .on_action(cx.listener(|this, _: &StageHunkAndPrevious, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.stage_hunk(true, cx));
            }))
            .on_action(cx.listener(|this, _: &StageAll, _, cx| {
                this.change(Change::Stage(Files::All), cx);
            }))
            .on_action(cx.listener(|this, _: &UnstageAll, _, cx| {
                this.change(Change::Unstage(Files::All), cx);
            }))
            .on_action(
                cx.listener(|this, _: &WriteCommit, window, cx| this.write_commit(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Commit, _, cx| {
                this.commit_box
                    .update(cx, |commit_box, cx| commit_box.commit(cx));
            }))
            .on_action(cx.listener(|this, _: &Push, _, cx| this.change(Change::Push, cx)))
            .on_action(cx.listener(|this, _: &RefreshReview, _, cx| this.refresh_review(cx)))
            .on_action(cx.listener(|this, _: &ShowNew, _, cx| this.show_new(cx)))
            .on_action(cx.listener(|this, _: &ShowAllCommits, _, cx| this.show_all_commits(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleRebaseChanges, _, cx| this.toggle_rebase_changes(cx)),
            )
            .on_action(cx.listener(|this, _: &MarkViewedAndNext, window, cx| {
                if this.diff_on_screen() {
                    let highlighted = this.highlighted_file(window, cx);
                    this.review_pane
                        .update(cx, |pane, cx| pane.mark_viewed_and_next(highlighted, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &NextLine, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_line(true, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousLine, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_line(false, cx));
            }))
            .on_action(cx.listener(|this, _: &NextChange, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_change(true, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_change(false, cx));
            }))
            .on_action(cx.listener(|this, _: &NextFile, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_file(true, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousFile, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_file(false, cx));
            }))
            .on_action(cx.listener(|this, _: &Comment, window, cx| this.comment(false, window, cx)))
            .on_action(
                cx.listener(|this, _: &SuggestChange, window, cx| this.comment(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &AddComment, window, cx| this.end_comment(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &CommentNow, window, cx| this.comment_now(window, cx)))
            .on_action(cx.listener(|this, _: &CancelComment, window, cx| {
                this.end_comment(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextThread, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_thread(true, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousThread, _, cx| {
                this.drive_pane(cx, |pane, cx| pane.move_thread(false, cx));
            }))
            .on_action(cx.listener(|this, _: &GoToThread, window, cx| {
                if !thread_rows(&this.threads, &this.drafts).is_empty() {
                    this.open(Overlay::Threads, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &ExportReview, window, cx| this.set_export(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &SubmitReview, _, cx| this.set_submit(true, cx)))
            .on_action(
                cx.listener(|this, _: &OpenInEditor, window, cx| this.open_in_editor(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleViewedHidden, _, _| {
                if active_review(&this.state).is_some() {
                    this.core.send(UiMsg::HideViewed(!this.state.hide_viewed));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleFileTree, _, cx| {
                this.changes
                    .update(cx, |changes, cx| changes.toggle_tree(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseFile, window, cx| {
                match active_review(&this.state).filter(|review| review.open_file.is_some()) {
                    Some(review) => {
                        this.core.send(UiMsg::CloseFile(review.review_id));
                        let tree = this.explorer.read(cx).tree.read(cx).focus_handle(cx);
                        tree.focus(window, cx);
                    }
                    None if this.sidebar_focus(cx).contains_focused(window, cx)
                        || this.message_focus(cx).contains_focused(window, cx) =>
                    {
                        this.restore_focus(window, cx)
                    }
                    None => cx.propagate(),
                }
            }))
            .on_action(
                cx.listener(|this, _: &FocusSidebar, window, cx| this.focus_sidebar(window, cx)),
            )
            .on_action(cx.listener(|this, _: &SwitchProject, window, cx| {
                this.open_picker(this.project_picker.clone(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &SwitchReview, window, cx| {
                // without a review the picker isn't drawn
                if active_review(&this.state).is_some() {
                    this.open_picker(this.target_picker.clone(), window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &GoToFile, window, cx| {
                if this.has_diff() {
                    this.open(Overlay::Files, window, cx);
                } else if drawn_review(&this.state)
                    .is_some_and(|review| review.load == Load::Ready && review.files.is_empty())
                {
                    this.say("No changed files", cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                this.open(Overlay::Commands, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowKeyboardShortcuts, window, cx| {
                this.open(Overlay::Shortcuts, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenFolder, _, cx| this.open_folder(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_settings(None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ClosePalette, window, cx| this.escape(window, cx)))
            .child(title)
            .when_some(blocker, |root, blocker| root.child(blocker))
            .when(workbench_visible, |root| {
                root.child(div().flex_1().min_h_0().child(workbench(
                    &self.workbench,
                    left,
                    center,
                    bottom,
                    right,
                    bottom_max,
                    cx,
                )))
            })
            .when(
                workbench_visible && !zen && self.state.settings.status_bar,
                |root| {
                    root.child(
                        status_bar(cx)
                            .child(sidebar)
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(NOTICE_GAP))
                                    // first, so that nothing before it moves it off the pointer
                                    .when_some(undo_note, |row, note| row.child(note))
                                    .when_some(split_note, |row, note| row.child(note))
                                    .when_some(note, |row, note| row.child(note))
                                    .when_some(work_note, |row, note| row.child(note))
                                    .when_some(newer_note, |row, note| row.child(note))
                                    .when_some(offline_note, |row, note| row.child(note))
                                    .children(notices),
                            )
                            .when_some(self.message.clone(), |bar, message| {
                                bar.child(
                                    div()
                                        .id("status-message")
                                        .role(Role::Label)
                                        .aria_label(message.clone())
                                        .tooltip(text_tooltip(message.clone()))
                                        .min_w_0()
                                        .truncate()
                                        .px(px(MESSAGE_PADDING))
                                        .child(message)
                                        .test_support(),
                                )
                            })
                            .child(div().flex_1())
                            .when_some(part_note, |bar, note| bar.child(note))
                            .when_some(whitespace_note, |bar, note| bar.child(note))
                            .when_some(viewed_note, |bar, note| bar.child(note))
                            .when_some(commits_note, |bar, note| bar.child(note))
                            .child(terminal)
                            .child(assistant),
                    )
                },
            )
            .when_some(self.overlay.as_ref(), |root, overlay| {
                let this = cx.entity().downgrade();
                let overlay_id = overlay.state().entity_id();
                let dismiss = this.clone();
                let files = match overlay {
                    Overlay::Files(_) => self.go_to_paths(),
                    _ => Vec::new(),
                };
                let rows = match overlay {
                    Overlay::Commands(_) | Overlay::Threads(_) => {
                        thread_rows(&self.threads, &self.drafts)
                    }
                    _ => Vec::new(),
                };
                let command = commands::view(
                    overlay,
                    diff_mode,
                    whitespace_row,
                    viewed_row,
                    &files,
                    &rows,
                    mr,
                    edit,
                    self.change_rows(),
                    window,
                    cx,
                )
                .on_confirm(move |index, window, cx| {
                    this.update(cx, |this, cx| {
                        let current = this
                            .overlay
                            .as_ref()
                            .map(|overlay| overlay.state().entity_id());
                        if current != Some(overlay_id) {
                            return;
                        }
                        let path = match this.overlay {
                            Some(Overlay::Files(_)) => this.go_to_paths().get(index.row).cloned(),
                            _ => None,
                        };
                        let goal = match this.overlay {
                            Some(Overlay::Threads(_)) => thread_rows(&this.threads, &this.drafts)
                                .get(index.row)
                                .map(|row| row.goal.clone()),
                            _ => None,
                        };
                        this.close(window, cx);
                        if let Some(path) = path {
                            this.jump(path, window, cx);
                        }
                        match goal {
                            Some(ThreadGoal::Thread(thread_id)) => {
                                this.go_to_thread(&thread_id, window, cx)
                            }
                            Some(ThreadGoal::Draft(draft_id)) => {
                                this.go_to_draft(draft_id, window, cx)
                            }
                            None => {}
                        }
                    })
                    .ok();
                });

                // only the shortcut list has group headings, which the kit draws in text_xs
                let command = match overlay {
                    Overlay::Shortcuts(_) => rem_scope(kit_rem(cx), command).into_any_element(),
                    _ => command.into_any_element(),
                };

                root.child(palette_layer(
                    command,
                    move |window, cx| {
                        dismiss.update(cx, |this, cx| this.close(window, cx)).ok();
                    },
                    cx,
                ))
            })
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.core.send(UiMsg::SetWindow(self.window_layout));
        self.core.shutdown();
    }
}

// drafts belong to the history, not to the commits checked right now
fn markdown(review: &Review, drafts: &[PlacedDraft]) -> Arc<str> {
    export_markdown(&target_label(&review.history), drafts).into()
}

fn listed_rows<const COUNT: usize>(
    rows: [(bool, &'static str, Box<dyn Action>); COUNT],
) -> Vec<(&'static str, Box<dyn Action>)> {
    rows.into_iter()
        .filter(|(listed, ..)| *listed)
        .map(|(_, label, action)| (label, action))
        .collect()
}

// what a server that was out of reach didn't deliver, asked for as its Retry button does
fn owed_by_server(state: &State) -> Option<UiMsg> {
    let project = active_project(state).filter(|_| on_server(state))?;
    if let ProjectLoad::Failed(error) = &project.load {
        return about_host(error).then(|| UiMsg::OpenProject(project.source.clone()));
    }
    let review = active_review(state)?;
    match &review.load {
        Load::Failed(error) if about_host(error) => {
            Some(UiMsg::OpenReview(review.project_id, review.target.clone()))
        }
        Load::Ready if review.offline.is_some() => Some(UiMsg::Refresh(review.review_id)),
        Load::Failed(_) | Load::Ready | Load::Loading { .. } => None,
    }
}

// the review `center` draws: a failed project or review shows its error instead
fn drawn_review(state: &State) -> Option<&Arc<Review>> {
    active_project(state).filter(|project| !matches!(project.load, ProjectLoad::Failed(_)))?;
    active_review(state).filter(|review| !matches!(review.load, Load::Failed(_)))
}

fn diff_shown(state: &State) -> bool {
    drawn_review(state).is_some_and(|review| !review.files.is_empty())
}

fn file_shown(state: &State) -> bool {
    drawn_review(state).is_some_and(|review| review.open_file.is_some())
}
