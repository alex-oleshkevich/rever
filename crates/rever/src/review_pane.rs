use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Subscription, Task, TestSupportExt as _, WeakEntity, Window,
    base::TestTextExt as _,
    canvas,
    component::{
        ActiveTheme as _, IconName, Sizable as _,
        button::{Toggle, ToggleGroup},
        diff::{
            Diff, DiffEvent, DiffFile, DiffFileStatus, DiffInlineUnit, DiffLinePosition,
            DiffLineRange, DiffMode, DiffParseOptions, DiffSide, DiffState,
        },
        h_flex,
        input::Copy,
        menu::{ContextMenuExt as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use rever_core::{
    DiffView, FileDiff, Review, ReviewId, Settings, UiMsg, is_viewed, starts_collapsed,
};
use rever_ui::{
    Palette, disabled_option_row, icon_button, key_text, menu, menu_entry, option_row, panel_head,
};
use tracing::{info, warn};

use crate::workspace::{MarkViewedAndNext, ToggleDiffMode, ToggleWhitespace};

pub const SPLIT_MIN_WIDTH: f32 = 760.;
const HEADER_GAP: f32 = 8.;
const COPY_ROW_HEIGHT: f32 = 30.;
const COUNT_TEXT_SIZE: f32 = 12.;

pub struct ReviewPane {
    diff: Entity<DiffState>,
    review_id: Option<ReviewId>,
    files: Arc<[Arc<FileDiff>]>,
    totals: (u64, u64),
    asked: DiffMode,
    view_setting: Option<DiffView>,
    context_setting: Option<u16>,
    hide_whitespace: bool,
    width: Rc<Cell<Pixels>>,
    hovered: Option<DiffLinePosition>,
    ready: bool,
    viewed: Arc<BTreeSet<Arc<str>>>,
    viewed_map: Arc<BTreeMap<Arc<str>, Arc<str>>>,
    hide_viewed: bool,
    active: Option<SharedString>,
    top: Option<SharedString>,
    jumped: bool,
    track_pending: bool,
    workspace_focus: FocusHandle,
    _parse: Option<Task<()>>,
    _diff_subscriptions: Vec<Subscription>,
}

pub enum PaneEvent {
    Active(Option<SharedString>),
    Say(&'static str),
}

impl EventEmitter<UiMsg> for ReviewPane {}

impl EventEmitter<PaneEvent> for ReviewPane {}

pub fn shown_mode(asked: DiffMode, width: Pixels) -> DiffMode {
    if asked == DiffMode::Split && width < px(SPLIT_MIN_WIDTH) {
        DiffMode::Unified
    } else {
        asked
    }
}

impl ReviewPane {
    pub fn new(workspace_focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let diff = cx.new(|cx| DiffState::new([], cx));
        let mut pane = Self {
            diff,
            review_id: None,
            files: Arc::from([]),
            totals: (0, 0),
            asked: DiffMode::Unified,
            view_setting: None,
            context_setting: None,
            hide_whitespace: false,
            width: Rc::new(Cell::new(px(0.))),
            hovered: None,
            ready: false,
            viewed: Arc::default(),
            viewed_map: Arc::default(),
            hide_viewed: false,
            active: None,
            top: None,
            jumped: false,
            track_pending: false,
            workspace_focus,
            _parse: None,
            _diff_subscriptions: Vec::new(),
        };
        pane.watch_diff(window, cx);
        pane
    }

    pub fn show(
        &mut self,
        review: &Review,
        settings: &Settings,
        hide_whitespace: bool,
        hide_viewed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_settings(settings, hide_whitespace, cx);

        let collapse_generated = settings.collapse_generated;
        let new_review = self.review_id != Some(review.review_id);
        let new_files = new_review || !Arc::ptr_eq(&self.files, &review.files);
        let viewed_changed = new_files || !Arc::ptr_eq(&self.viewed_map, &review.viewed);
        let old_viewed = self.viewed.clone();
        if viewed_changed {
            self.viewed_map = review.viewed.clone();
            self.viewed = Arc::new(
                review
                    .files
                    .iter()
                    .filter(|file| is_viewed(review, file))
                    .map(|file| file.new_path.clone())
                    .collect(),
            );
        }
        let hide_turned_on = hide_viewed && !self.hide_viewed;
        let hide_changed = self.hide_viewed != hide_viewed;
        self.hide_viewed = hide_viewed;

        if !new_files {
            if viewed_changed || hide_changed {
                self.recount();
                cx.notify();
                if self.ready {
                    self.collapse_viewed(&old_viewed, hide_turned_on, collapse_generated, cx);
                }
            }
            return;
        }

        let fresh = new_review || !self.ready;
        self.review_id = Some(review.review_id);
        self.files = review.files.clone();
        self.recount();
        if fresh {
            self.ready = false;
        }
        cx.notify();

        let files = review.files.clone();
        let review_id = review.review_id;
        self._parse = Some(cx.spawn_in(window, async move |this, cx| {
            let (parsed, parse_ms) = cx
                .background_spawn({
                    let files = files.clone();
                    async move {
                        let started = Instant::now();
                        (parse(&files), started.elapsed().as_millis())
                    }
                })
                .await;
            this.update_in(cx, |pane, window, cx| {
                let started = Instant::now();
                if fresh {
                    pane.install(&files, parsed, collapse_generated, window, cx);
                } else {
                    pane.replace(parsed, cx);
                    pane.collapse_viewed(&old_viewed, false, collapse_generated, cx);
                }
                pane.ready = true;
                cx.notify();
                info!(
                    review_id = review_id.0,
                    files = files.len(),
                    parse_ms,
                    set_files_ms = started.elapsed().as_millis(),
                    "diff shown"
                );
            })
            .ok();
        }));
    }

    pub fn ask_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.asked = mode;
        self.apply_mode(cx);
        cx.notify();
    }

    pub fn mode(&self) -> DiffMode {
        shown_mode(self.asked, self.width())
    }

    pub fn width(&self) -> Pixels {
        self.width.get()
    }

    pub fn diff(&self) -> &Entity<DiffState> {
        &self.diff
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn active_file(&self) -> Option<&SharedString> {
        self.active.as_ref()
    }

    pub fn jump(&mut self, path: &str, cx: &mut Context<Self>) {
        let (Some(review_id), Some(file)) = (
            self.review_id,
            self.files
                .iter()
                .find(|file| file.new_path.as_ref() == path)
                .cloned(),
        ) else {
            return;
        };

        if self.hide_viewed && self.viewed.contains(path) {
            self.hide_viewed = false;
            self.recount();
            cx.emit(UiMsg::HideViewed(false));
        }
        if self.diff.read(cx).is_file_collapsed(path) {
            self.diff
                .update(cx, |diff, cx| diff.set_file_collapsed(path, false, cx));
            if !file.full_context {
                cx.emit(UiMsg::ExpandFile(review_id, file.new_path.clone()));
            }
        }
        self.diff
            .update(cx, |diff, cx| diff.scroll_to_file(path, cx));

        let path = SharedString::from(path.to_string());
        self.active = Some(path.clone());
        self.jumped = true;
        cx.emit(PaneEvent::Active(Some(path)));
        cx.notify();
    }

    pub fn mark_viewed_and_next(&mut self, cx: &mut Context<Self>) {
        let Some(review_id) = self.review_id else {
            return;
        };
        let Some(target) = self.active.clone().or_else(|| {
            self.files
                .first()
                .map(|file| SharedString::from(file.new_path.to_string()))
        }) else {
            return;
        };

        cx.emit(UiMsg::MarkViewed(
            review_id,
            Arc::from(target.as_ref()),
            true,
        ));
        let len = self.files.len();
        let at = self
            .files
            .iter()
            .position(|file| file.new_path.as_ref() == target.as_ref())
            .unwrap_or(0);
        let next = (1..len)
            .map(|step| &self.files[(at + step) % len].new_path)
            .find(|path| !self.viewed.contains(*path))
            .cloned();
        if let Some(next) = next {
            self.jump(&next, cx);
        }
    }

    fn set_viewed(&mut self, path: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(review_id) = self.review_id {
            cx.emit(UiMsg::MarkViewed(review_id, Arc::from(path), on));
        }
    }

    fn recount(&mut self) {
        let hide = self.hide_viewed;
        self.totals = self
            .files
            .iter()
            .filter(|file| !(hide && self.viewed.contains(&file.new_path)))
            .fold((0, 0), |(added, removed), file| {
                (
                    added + u64::from(file.added),
                    removed + u64::from(file.removed),
                )
            });
    }

    fn collapse_viewed(
        &mut self,
        old: &BTreeSet<Arc<str>>,
        hide_turned_on: bool,
        collapse_generated: bool,
        cx: &mut Context<Self>,
    ) {
        let mut collapse = Vec::new();
        let mut expand = Vec::new();
        for file in self.files.iter() {
            let now = self.viewed.contains(&file.new_path);
            let was = old.contains(&file.new_path);
            let path = SharedString::from(file.new_path.to_string());
            if now && (!was || hide_turned_on) {
                collapse.push(path);
            } else if was
                && !now
                && !self.hide_viewed
                && !starts_collapsed(file, collapse_generated)
            {
                if let Some(review_id) = self.review_id
                    && !file.full_context
                {
                    cx.emit(UiMsg::ExpandFile(review_id, file.new_path.clone()));
                }
                expand.push(path);
            }
        }

        self.diff.update(cx, |diff, cx| {
            if !collapse.is_empty() {
                diff.set_files_collapsed(collapse, true, cx);
            }
            if !expand.is_empty() {
                diff.set_files_collapsed(expand, false, cx);
            }
        });
    }

    fn track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.track_pending {
            return;
        }
        self.track_pending = true;
        cx.on_next_frame(window, |pane, _, cx| {
            pane.track_pending = false;
            pane.read_top(cx);
        });
    }

    fn read_top(&mut self, cx: &mut Context<Self>) {
        let diff = self.diff.read(cx);
        let Some(top) = diff
            .top_visible_line(DiffSide::Modified)
            .or_else(|| diff.top_visible_line(DiffSide::Original))
        else {
            return;
        };

        let path = top.path().clone();
        if std::mem::take(&mut self.jumped) {
            self.top = Some(path);
            return;
        }
        if self.top.as_ref() == Some(&path) {
            return;
        }
        self.top = Some(path.clone());
        self.active = Some(path.clone());
        cx.emit(PaneEvent::Active(Some(path)));
        cx.notify();
    }

    fn apply_settings(
        &mut self,
        settings: &Settings,
        hide_whitespace: bool,
        cx: &mut Context<Self>,
    ) {
        let mut changed = self.hide_whitespace != hide_whitespace;
        self.hide_whitespace = hide_whitespace;

        if self.view_setting != Some(settings.diff_view) {
            self.view_setting = Some(settings.diff_view);
            self.asked = match settings.diff_view {
                DiffView::Unified => DiffMode::Unified,
                DiffView::Split => DiffMode::Split,
            };
            self.apply_mode(cx);
            changed = true;
        }

        if self.context_setting != Some(settings.context_lines) {
            self.context_setting = Some(settings.context_lines);
            let lines = usize::from(settings.context_lines);
            self.diff
                .update(cx, |diff, cx| diff.set_context_lines(Some(lines), cx));
            changed = true;
        }

        if changed {
            cx.notify();
        }
    }

    fn apply_mode(&mut self, cx: &mut Context<Self>) {
        let mode = self.mode();
        if self.diff.read(cx).mode() != mode {
            self.diff.update(cx, |diff, cx| diff.set_mode(mode, cx));
            cx.notify();
        }
    }

    fn watch_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._diff_subscriptions = vec![
            cx.subscribe_in(
                &self.diff,
                window,
                |pane, _, event: &DiffEvent, window, cx| match event {
                    DiffEvent::FileExpanded(path) => {
                        if pane.hide_viewed && pane.viewed.contains(&**path) {
                            pane.diff
                                .update(cx, |diff, cx| diff.set_file_collapsed(path, true, cx));
                            return;
                        }
                        let (Some(review_id), Some(file)) = (
                            pane.review_id,
                            pane.files
                                .iter()
                                .find(|file| file.new_path.as_ref() == path.as_ref()),
                        ) else {
                            return;
                        };
                        if !file.full_context {
                            cx.emit(UiMsg::ExpandFile(review_id, file.new_path.clone()));
                        }
                    }
                    DiffEvent::Scrolled => pane.track(window, cx),
                    _ => {}
                },
            ),
            cx.observe_in(&self.diff, window, |pane, _, window, cx| {
                cx.notify();
                pane.track(window, cx);
            }),
        ];
    }

    fn install(
        &mut self,
        files: &[Arc<FileDiff>],
        parsed: Vec<DiffFile>,
        collapse_generated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old_focus = self.diff.read(cx).focus_handle(cx);
        let refocus = window
            .focused(cx)
            .is_none_or(|focused| focused == self.workspace_focus || focused == old_focus);

        let mode = self.mode();
        let context = self.context_setting.map(usize::from);
        self.diff = cx.new(|cx| {
            DiffState::new([], cx)
                .with_mode(mode)
                .with_context_lines(context)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });
        self.watch_diff(window, cx);
        self.top = None;
        self.active = None;
        self.jumped = false;

        let collapsed = files
            .iter()
            .filter(|file| {
                starts_collapsed(file, collapse_generated) || self.viewed.contains(&file.new_path)
            })
            .map(|file| SharedString::from(file.new_path.to_string()))
            .collect::<Vec<_>>();
        self.diff.update(cx, |diff, cx| {
            diff.set_files(parsed, cx);
            diff.set_files_collapsed(collapsed, true, cx);
        });

        if refocus && !files.is_empty() {
            self.diff.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    fn replace(&mut self, parsed: Vec<DiffFile>, cx: &mut Context<Self>) {
        self.diff.update(cx, |diff, cx| {
            let anchor = diff.top_visible_line(DiffSide::Modified);
            diff.set_files(parsed, cx);
            let Some(anchor) = anchor.filter(|anchor| diff.has_line(anchor)) else {
                return;
            };
            // the kit's scroll_to_line clears the pinned header, so the top line may end up two earlier
            diff.scroll_to_line(anchor, cx);
        });
    }
}

impl Render for ReviewPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let mono = cx.theme().mono_font_family.clone();
        let mode = self.mode();
        let pane = cx.entity().downgrade();
        let header_pane = pane.clone();
        let viewed = self.viewed.clone();

        let count = |text: String, color| {
            div()
                .text_size(px(COUNT_TEXT_SIZE))
                .font_family(mono.clone())
                .text_color(color)
                .child(text.clone())
                .test_text(text)
        };
        let diff_focus = self.diff.read(cx).focus_handle(cx);
        let tooltip = |name: &str, shown: bool| {
            let key = key_text(&ToggleDiffMode, cx);
            match (shown, key) {
                (true, _) => "Split needs a wider pane".to_string(),
                (false, Some(key)) => format!("{name}  {key}"),
                (false, None) => name.to_string(),
            }
        };
        let split_blocked = self.asked == DiffMode::Split && mode == DiffMode::Unified;
        let toolbar = panel_head(cx)
            .child(count(format!("+{}", self.totals.0), palette.add))
            .child(count(format!("−{}", self.totals.1), palette.error))
            .child(div().flex_1())
            .child(
                ToggleGroup::new("diff-mode")
                    .segmented()
                    .single()
                    .small()
                    .child(
                        Toggle::new("unified")
                            .label("Unified")
                            .tooltip(tooltip("Unified", false))
                            .checked(mode == DiffMode::Unified),
                    )
                    .child(
                        Toggle::new("split")
                            .label("Split")
                            .tooltip(tooltip("Split", split_blocked))
                            .checked(mode == DiffMode::Split),
                    )
                    .on_click(move |checks, window, cx| {
                        if !checks.contains(&true) {
                            return;
                        }
                        diff_focus.focus(window, cx);
                        window.dispatch_action(Box::new(ToggleDiffMode), cx);
                    }),
            );

        let hover_pane = pane.clone();
        let menu_pane = pane.clone();
        let diff = Diff::new(&self.diff)
            .bg(palette.editor)
            .render_header(move |file, _, cx| {
                let is_viewed = viewed.contains(&**file.path());
                header(file, is_viewed, palette, header_pane.clone(), cx)
            })
            .on_line_hover(move |position, _, cx| {
                hover_pane
                    .update(cx, |pane, _| pane.hovered = position.cloned())
                    .ok();
            });

        let width = self.width.clone();
        let measure = canvas(
            move |bounds, window, cx| {
                if width.replace(bounds.size.width) != bounds.size.width {
                    window.defer(cx, move |_, cx| {
                        pane.update(cx, |pane, cx| pane.apply_mode(cx)).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let state = self.diff.clone();
        let whitespace_label = if self.hide_whitespace {
            "Show whitespace changes"
        } else {
            "Hide whitespace changes"
        };
        let body = div()
            .id("review-body")
            .flex_1()
            .min_h_0()
            .relative()
            .child(diff)
            .child(measure)
            .test_support()
            .context_menu(move |popup, _, cx| {
                let hovered = menu_pane.update(cx, |pane, _| pane.hovered.clone());
                let copied = state.update(cx, |diff, cx| {
                    if let Some(position) = hovered.ok().flatten()
                        && diff.selected_text(cx).is_empty()
                    {
                        let range = DiffLineRange::new(
                            position.path().clone(),
                            position.side(),
                            position.line(),
                            position.line(),
                        );
                        diff.set_selected_lines(Some(range), cx);
                    }
                    diff.selected_text(cx)
                });
                let popup = menu(popup).action_context(state.read(cx).focus_handle(cx));
                let disabled = copied.is_empty();
                // the click on the menu clears the diff's selection before an action could read it
                let copy = PopupMenuItem::element(move |_, cx| {
                    let row = if disabled {
                        disabled_option_row("Copy", key_text(&Copy, cx), cx)
                    } else {
                        option_row("Copy", key_text(&Copy, cx), cx)
                    };
                    row.h(px(COPY_ROW_HEIGHT))
                })
                .accessibility_label("Copy")
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                });
                let popup = popup.item(copy).separator();
                menu_entry(popup, whitespace_label, Box::new(ToggleWhitespace))
            });

        v_flex()
            .id("review-pane")
            .size_full()
            .child(toolbar)
            .child(body)
            .test_support()
    }
}

fn header(
    file: &DiffFile,
    viewed: bool,
    palette: Palette,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let file_path = file.path().clone();
    let path: &str = &file_path;
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut dir = dir.to_string();
    if file.status() == DiffFileStatus::Renamed
        && let Some(original) = file.original_path()
    {
        dir = format!("{dir} ← {original}");
    }

    let key = key_text(&MarkViewedAndNext, cx);
    let (icon, label) = if viewed {
        (IconName::Check, "Viewed")
    } else {
        (IconName::Eye, "Mark as viewed")
    };
    let tooltip = match key {
        Some(key) => format!("{label}  {key}"),
        None => label.to_string(),
    };
    let toggle_pane = pane.clone();
    let toggle_path = file_path.clone();
    let toggle = icon_button(
        SharedString::from(format!("viewed-{file_path}")),
        icon,
        false,
        cx,
    )
    .toggled(viewed)
    .accessibility_label("Viewed")
    .tooltip(tooltip)
    .when(viewed, |button| button.text_color(palette.add))
    .on_click(move |_, _, cx| {
        toggle_pane
            .update(cx, |pane, cx| pane.set_viewed(&toggle_path, !viewed, cx))
            .ok();
    });

    let row_label = if viewed {
        "Mark as not viewed"
    } else {
        "Mark as viewed"
    };
    h_flex()
        .id(SharedString::from(format!("header-{file_path}")))
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(HEADER_GAP))
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_color(palette.text)
                .child(name.to_string()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(palette.faint)
                .child(dir),
        )
        .child(div().flex_1())
        .child(toggle)
        .context_menu(move |popup, _, _| {
            let mark_pane = pane.clone();
            let mark_path = file_path.clone();
            let mark = PopupMenuItem::element(move |_, cx| {
                option_row(row_label, key_text(&MarkViewedAndNext, cx), cx).h(px(COPY_ROW_HEIGHT))
            })
            .accessibility_label(row_label)
            .on_click(move |_, _, cx| {
                mark_pane
                    .update(cx, |pane, cx| pane.set_viewed(&mark_path, !viewed, cx))
                    .ok();
            });

            let copy_pane = pane.clone();
            let copy_path = file_path.clone();
            let copy = PopupMenuItem::element(move |_, cx| {
                option_row("Copy path", None, cx).h(px(COPY_ROW_HEIGHT))
            })
            .accessibility_label("Copy path")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_path.to_string()));
                copy_pane
                    .update(cx, |_, cx| cx.emit(PaneEvent::Say("Path copied")))
                    .ok();
            });

            menu(popup).item(mark).separator().item(copy)
        })
        .into_any_element()
}

fn parse(files: &[Arc<FileDiff>]) -> Vec<DiffFile> {
    files
        .iter()
        .flat_map(
            |file| match DiffFile::parse_with(&file.patch, DiffParseOptions::new()) {
                Ok(parsed) => parsed,
                Err(error) => {
                    warn!(path = %file.new_path, error = %error, "patch parse failed");
                    Vec::new()
                }
            },
        )
        .collect()
}
