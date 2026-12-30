use std::{
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    Action, App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, WeakEntity,
    Window,
    base::{TestTextExt as _, actions::Confirm},
    component::{
        Icon, IconName, h_flex,
        list::ListItem,
        menu::PopupMenuItem,
        tree::{Tree, TreeEvent, TreeItem, TreeState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use rever_core::{
    Change, Entry, FileDiff, FileStatus, Files, Part, Review, ReviewId, Target, UiMsg, is_shown,
    is_viewed,
};
use rever_ui::{MENU_ROW_HEIGHT, Palette, key_text, menu, option_row, path_tree};

use crate::{
    explorer::tree_note,
    review_pane::OpenInEditor,
    sidebar::{
        OVERVIEW, ROW_HEIGHT, SidebarEvent, TREE_ICON_SIZE, TREE_PADDING_BOTTOM, TREE_PADDING_TOP,
        copy_path_item, file_color, focus_border, folder_icon, menu_row, select_first_on_focus,
        select_on_right_press, selected_file, tree_row,
    },
    targets::{display_text, text_tooltip},
    workspace::{MarkViewedAndNext, StageAll, StageFile, UnstageAll},
};

const MARK_LABEL_GAP: f32 = 4.;

pub struct ChangesView {
    pub(crate) tree: Entity<TreeState>,
    review: Option<Arc<Review>>,
    by_path: Rc<HashMap<Arc<str>, Arc<FileDiff>>>,
    rows: Rc<HashMap<SharedString, (Part, Entry)>>,
    grouped: bool,
    hide_viewed: bool,
    all_viewed: bool,
    as_tree: bool,
    closed: BTreeSet<SharedString>,
    active: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SidebarEvent> for ChangesView {}

impl ChangesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let subscription = cx.subscribe(&tree, |this, _, event: &TreeEvent, _| match event {
            TreeEvent::Collapsed(id) => {
                this.closed.insert(id.clone());
            }
            TreeEvent::Expanded(id) => {
                this.closed.remove(id);
            }
        });
        // a deactivated window blurs too, and the place in the tree has to survive that
        let focus_out = cx.on_focus_out(&tree.focus_handle(cx), window, |_, _, window, cx| {
            if window.is_window_active() {
                // a change made while the focus moves asks for no new frame
                cx.defer_in(window, |this, _, cx| this.select_active(cx));
            }
        });

        let focus_in = select_first_on_focus(&tree, window, cx);

        Self {
            tree,
            review: None,
            by_path: Rc::default(),
            rows: Rc::default(),
            grouped: false,
            hide_viewed: false,
            all_viewed: false,
            as_tree: true,
            closed: BTreeSet::new(),
            active: None,
            _subscriptions: vec![subscription, focus_out, focus_in],
        }
    }

    pub fn show(&mut self, review: &Arc<Review>, hide_viewed: bool, cx: &mut Context<Self>) {
        let hide_changed = self.hide_viewed != hide_viewed;
        if !hide_changed
            && self
                .review
                .as_ref()
                .is_some_and(|old| Arc::ptr_eq(old, review))
        {
            return;
        }

        let (files_changed, viewed_changed, groups_changed) =
            self.review.as_ref().map_or((true, true, true), |old| {
                (
                    !Arc::ptr_eq(&old.files, &review.files),
                    !Arc::ptr_eq(&old.viewed, &review.viewed),
                    !Arc::ptr_eq(&old.staging, &review.staging) || old.part != review.part,
                )
            });
        let overview_changed = self
            .review
            .as_ref()
            .is_none_or(|old| old.mr.is_some() != review.mr.is_some());
        self.review = Some(review.clone());
        self.hide_viewed = hide_viewed;
        if files_changed {
            self.by_path = Rc::new(
                review
                    .files
                    .iter()
                    .map(|file| (file.new_path.clone(), file.clone()))
                    .collect(),
            );
        }
        if files_changed
            || hide_changed
            || (viewed_changed && hide_viewed)
            || groups_changed
            || overview_changed
        {
            self.rebuild(cx);
        }
        cx.notify();
    }

    pub fn set_active(&mut self, path: Option<SharedString>, cx: &mut Context<Self>) {
        self.active = path;
        self.select_active(cx);
    }

    pub fn toggle_tree(&mut self, cx: &mut Context<Self>) {
        self.as_tree = !self.as_tree;
        self.rebuild(cx);
        cx.notify();
    }

    pub fn selected_row(&self, window: &Window, cx: &App) -> Option<(Part, Arc<str>)> {
        let id = selected_file(&self.tree, window, cx)?;
        // the kit takes a group with every row hidden for a file
        if path_of(&id, self.grouped).is_empty() {
            return None;
        }
        Some(match self.rows.get(&*id) {
            Some((part, entry)) => (*part, entry.path.clone()),
            None => (Part::All, id),
        })
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.review else {
            return;
        };
        let hide = self.hide_viewed;
        let as_tree = self.as_tree;
        let closed = &self.closed;
        let by_path = &self.by_path;
        let grouped = has_groups(review);
        let mut rows: HashMap<SharedString, (Part, Entry)> = HashMap::new();
        let mut items = if grouped {
            let mut heads = Vec::new();
            for (part, label, entries) in [
                (Part::Staged, "Staged", &review.staging.staged),
                (Part::Unstaged, "Unstaged", &review.staging.unstaged),
            ] {
                if entries.is_empty() {
                    continue;
                }
                let shown: Vec<&Entry> = entries
                    .iter()
                    .filter(|&entry| {
                        !(hide && viewed_row(review, by_path, Some((part, entry)), &entry.path))
                    })
                    .collect();
                let mut children = if as_tree {
                    path_tree(shown.iter().map(|&entry| &*entry.path), true, |dir| {
                        !closed.contains(&*row_id(part, dir))
                    })
                } else {
                    shown
                        .iter()
                        .map(|entry| TreeItem::new(entry.path.to_string(), entry.path.to_string()))
                        .collect()
                };
                prefix_ids(&mut children, &row_id(part, ""));
                rows.extend(
                    shown
                        .iter()
                        .map(|&entry| (row_id(part, &entry.path), (part, entry.clone()))),
                );
                let head = row_id(part, "");
                heads.push(
                    TreeItem::new(head.clone(), label)
                        .expanded(!closed.contains(&head))
                        .children(children),
                );
            }
            heads
        } else {
            let paths = review
                .files
                .iter()
                .filter(|file| is_shown(review, file, hide))
                .map(|file| file.new_path.clone())
                .collect::<Vec<_>>();
            if as_tree {
                path_tree(paths.iter().map(|path| &**path), true, |dir| {
                    !closed.contains(dir)
                })
            } else {
                paths
                    .iter()
                    .map(|path| TreeItem::new(path.to_string(), path.to_string()))
                    .collect()
            }
        };
        self.all_viewed = items.is_empty() && !review.files.is_empty();
        if review.mr.is_some() {
            items.insert(0, TreeItem::new(OVERVIEW, "Overview"));
        }
        self.rows = Rc::new(rows);
        self.grouped = grouped;

        self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        self.select_active(cx);
    }

    fn jump(&mut self, part: Part, path: Arc<str>, cx: &mut Context<Self>) {
        if &*path == OVERVIEW {
            cx.emit(SidebarEvent::Overview);
            return;
        }
        // the pane reports the file only once its diff is parsed
        self.active = Some(path.clone().into());
        cx.emit(SidebarEvent::Show(part, path));
    }

    fn select_active(&mut self, cx: &mut Context<Self>) {
        let part = self.review.as_ref().map_or(Part::All, |review| review.part);
        let parts: &[Part] = match (self.grouped, part) {
            (false, _) => &[Part::All],
            (true, Part::All) => &[Part::Unstaged, Part::Staged],
            (true, Part::Staged) => &[Part::Staged],
            (true, Part::Unstaged) => &[Part::Unstaged],
        };
        let active = self.active.clone();
        self.tree.update(cx, |tree, cx| {
            let index = active.as_ref().and_then(|active| {
                parts
                    .iter()
                    .find_map(|part| tree.index_of(&row_id(*part, active)))
            });
            tree.set_selected_index(index, cx);
            if let Some(index) = index {
                tree.scroll_to_item(index, ScrollStrategy::Nearest);
            }
        });
    }
}

fn has_groups(review: &Review) -> bool {
    !review.staging.conflicts && (!review.staging.staged.is_empty() || review.part != Part::All)
}

fn row_id(part: Part, path: &str) -> SharedString {
    let prefix = match part {
        Part::All => "",
        Part::Staged => "staged:",
        Part::Unstaged => "unstaged:",
    };
    format!("{prefix}{path}").into()
}

// a path may have a colon too, so only the first one counts
fn path_of(id: &str, grouped: bool) -> &str {
    if grouped {
        id.split_once(':').map_or(id, |(_, path)| path)
    } else {
        id
    }
}

fn prefix_ids(items: &mut [TreeItem], prefix: &str) {
    for item in items {
        item.id = format!("{prefix}{}", item.id).into();
        prefix_ids(&mut item.children, prefix);
    }
}

fn viewed_row(
    review: &Review,
    by_path: &HashMap<Arc<str>, Arc<FileDiff>>,
    group: Option<(Part, &Entry)>,
    path: &str,
) -> bool {
    let on_screen = by_path
        .get(path)
        .is_some_and(|file| is_viewed(review, file));
    match group {
        None => on_screen,
        Some((Part::Staged, entry)) => review.viewed.get(&entry.path) == Some(&entry.blob),
        Some(_) => review.part != Part::Staged && on_screen,
    }
}

// a mark records the text on screen, so it shows on a row only when that text is the row's
fn can_mark(
    review: &Review,
    by_path: &HashMap<Arc<str>, Arc<FileDiff>>,
    group: Option<(Part, &Entry)>,
    path: &str,
    viewed: bool,
) -> bool {
    let on_screen = by_path.get(path);
    match group {
        Some((Part::Staged, entry)) if !viewed => {
            on_screen.is_some_and(|file| file.blob == entry.blob)
        }
        Some((Part::Unstaged, _)) => review.part != Part::Staged && on_screen.is_some(),
        _ => on_screen.is_some(),
    }
}

pub(crate) fn open_in_editor_item<V: EventEmitter<SidebarEvent>>(
    view: WeakEntity<V>,
    review_id: ReviewId,
    path: Arc<str>,
) -> PopupMenuItem {
    PopupMenuItem::element(|_, cx| {
        option_row("Open in editor", key_text(&OpenInEditor, cx), cx).h(px(MENU_ROW_HEIGHT))
    })
    .accessibility_label("Open in editor")
    .on_click(move |_, _, cx| {
        let message = UiMsg::OpenInEditor(review_id, path.clone(), 1);
        view.update(cx, |_, cx| cx.emit(SidebarEvent::Send(message)))
            .ok();
    })
}

fn change_item<V: EventEmitter<SidebarEvent>, A: Action + 'static>(
    view: WeakEntity<V>,
    label: &'static str,
    key: Option<A>,
    change: Change,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        let key = key.as_ref().and_then(|key| key_text(key, cx));
        option_row(label, key, cx).h(px(MENU_ROW_HEIGHT))
    })
    .accessibility_label(label)
    .on_click(move |_, _, cx| {
        view.update(cx, |_, cx| cx.emit(SidebarEvent::Change(change.clone())))
            .ok();
    })
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let view = cx.entity().downgrade();
        let as_tree = self.as_tree;
        let grouped = self.grouped;
        let by_path = self.by_path.clone();
        let rows = self.rows.clone();
        let review = self.review.clone();
        let row_view = view.clone();
        let row_review = review.clone();
        let menu_by_path = by_path.clone();
        let menu_rows = rows.clone();
        let tree_state = self.tree.clone();
        let tree_focus = self.tree.focus_handle(cx);

        let tree = Tree::new(&self.tree, move |index, entry, selected, window, _| {
            let item = entry.item();
            let id = item.id.clone();
            let path = path_of(&id, grouped);
            let text = if path.is_empty() || path == OVERVIEW {
                &*item.label
            } else {
                path
            };
            let group = rows.get(&id).map(|(part, found)| (*part, found));
            let (folder, label) = match path.rsplit_once('/') {
                Some((folder, name)) if !as_tree && path != OVERVIEW => {
                    (Some(display_text(folder)), display_text(name))
                }
                _ => (None, display_text(&item.label)),
            };
            let focused_row = selected && tree_focus.is_focused(window);
            let row = ListItem::new(SharedString::from(format!("change-{id}")))
                .aria_selected(selected)
                .h(px(ROW_HEIGHT))
                .py_0()
                .px_0()
                .accessibility_label(display_text(text));
            let name = |color: Hsla| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(label.clone())
                    .test_text(label.clone())
            };

            if entry.is_folder() || path.is_empty() {
                return row.child(
                    tree_row(&id, entry.depth(), &palette)
                        .child(folder_icon(&id, entry.is_expanded(), &palette))
                        .child(name(palette.text))
                        .when(focused_row, |row| row.child(focus_border(&palette)))
                        .id("folder-tip")
                        .tooltip(text_tooltip(display_text(text))),
                );
            }

            let (status, old_path) = match group {
                Some((_, found)) => (Some(found.status), found.old_path.clone()),
                None => {
                    let file = by_path.get(path);
                    (
                        file.map(|file| file.status),
                        file.filter(|file| file.status == FileStatus::Renamed)
                            .map(|file| file.old_path.clone()),
                    )
                }
            };
            let viewed = row_review
                .as_ref()
                .is_some_and(|review| viewed_row(review, &by_path, group, path));
            let color = if viewed {
                palette.faint
            } else {
                status.map_or(palette.text, |status| file_color(status, &palette))
            };
            let renamed_from = old_path.as_deref().map(|old| {
                let base = old.rsplit_once('/').map_or(old, |(_, base)| base);
                display_text(&format!("← {base}"))
            });
            let tip = old_path.as_deref().map_or_else(
                || display_text(text),
                |old| display_text(&format!("{path} ← {old}")),
            );
            let jump_view = row_view.clone();
            let jump_path: Arc<str> = Arc::from(path);
            let part = group.map_or(Part::All, |(part, _)| part);

            select_on_right_press(row, &tree_state, index)
                .on_click(move |_, _, cx| {
                    jump_view
                        .update(cx, |this, cx| this.jump(part, jump_path.clone(), cx))
                        .ok();
                })
                .child(
                    tree_row(&id, entry.depth(), &palette)
                        .id("file-tip")
                        .when(path != OVERVIEW, |row| row.tooltip(text_tooltip(tip)))
                        .child(
                            Icon::new(IconName::File)
                                .size(px(TREE_ICON_SIZE))
                                .text_color(palette.faint),
                        )
                        .child(name(color))
                        .when(folder.is_some() || renamed_from.is_some(), |row| {
                            // basis 0: these get only the space the name leaves
                            row.child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .when_some(folder, |rest, folder| {
                                        rest.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(palette.faint)
                                                .child(folder.clone())
                                                .test_text(folder),
                                        )
                                    })
                                    .when_some(renamed_from, |rest, old| {
                                        rest.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .ml(px(MARK_LABEL_GAP))
                                                .text_color(palette.faint)
                                                .child(old),
                                        )
                                    }),
                            )
                        })
                        .when(viewed, |row| {
                            row.child(
                                div()
                                    .id(SharedString::from(format!("viewed-mark-{id}")))
                                    .flex_none()
                                    .ml_auto()
                                    .child(
                                        Icon::new(IconName::Check)
                                            .size(px(TREE_ICON_SIZE))
                                            .text_color(palette.faint),
                                    )
                                    .test_support(),
                            )
                        })
                        .when(focused_row, |row| row.child(focus_border(&palette))),
                )
        })
        .pt(px(TREE_PADDING_TOP))
        .pb(px(TREE_PADDING_BOTTOM))
        .context_menu(move |_, entry, popup, _, _| {
            let Some(review) = &review else {
                return popup;
            };
            let id = entry.item().id.clone();
            let path = path_of(&id, grouped);
            if path == OVERVIEW {
                return popup;
            }
            if entry.is_folder() || path.is_empty() {
                let head = if id == row_id(Part::Staged, "") {
                    change_item(
                        view.clone(),
                        "Unstage all",
                        Some(UnstageAll),
                        Change::Unstage(Files::All),
                    )
                } else if id == row_id(Part::Unstaged, "") {
                    change_item(
                        view.clone(),
                        "Stage all",
                        Some(StageAll),
                        Change::Stage(Files::All),
                    )
                } else {
                    return popup;
                };
                return menu(popup).item(head);
            }
            let group = menu_rows.get(&id).map(|(part, found)| (*part, found));
            let viewed = viewed_row(review, &menu_by_path, group, path);
            let label = if viewed {
                "Mark as not viewed"
            } else {
                "Mark as viewed"
            };
            let toggle_label = if as_tree {
                "Show as list"
            } else {
                "Show as tree"
            };

            let review_id = review.review_id;
            let path: Arc<str> = Arc::from(path);
            let mark_view = view.clone();
            let mark_path = path.clone();
            let mark = PopupMenuItem::element(move |_, cx| {
                option_row(label, key_text(&MarkViewedAndNext, cx), cx).h(px(MENU_ROW_HEIGHT))
            })
            .accessibility_label(label)
            .on_click(move |_, _, cx| {
                mark_view
                    .update(cx, |_, cx| {
                        cx.emit(SidebarEvent::Send(UiMsg::MarkViewed(
                            review_id,
                            mark_path.clone(),
                            !viewed,
                        )))
                    })
                    .ok();
            });
            let toggle_view = view.clone();
            let toggle = menu_row(toggle_label, move |cx| {
                toggle_view.update(cx, |this, cx| this.toggle_tree(cx)).ok();
            });

            let mut items = menu(popup);
            if can_mark(review, &menu_by_path, group, &path, viewed) {
                items = items.item(mark);
            }
            if matches!(review.target, Target::WorkingTree) {
                let stage = match group {
                    Some((Part::Staged, _)) => change_item(
                        view.clone(),
                        "Unstage file",
                        (review.part == Part::Staged).then_some(StageFile),
                        Change::Unstage(Files::One(path.clone())),
                    ),
                    _ => change_item(
                        view.clone(),
                        "Stage file",
                        (review.part != Part::Staged).then_some(StageFile),
                        Change::Stage(Files::One(path.clone())),
                    ),
                };
                items = items.item(stage);
                if group.is_none() {
                    items = items.item(change_item(
                        view.clone(),
                        "Stage all",
                        Some(StageAll),
                        Change::Stage(Files::All),
                    ));
                }
            }

            items
                .item(open_in_editor_item(view.clone(), review_id, path.clone()))
                .item(copy_path_item(view.clone(), path))
                .separator()
                .item(toggle)
        });

        div()
            .id("changes")
            .key_context("Sidebar")
            .size_full()
            .relative()
            .capture_action(cx.listener(|this, _: &Confirm, window, cx| {
                if let Some((part, path)) = this.selected_row(window, cx) {
                    this.jump(part, path, cx);
                }
            }))
            .child(tree)
            .when(self.all_viewed, |root| {
                let overview = self
                    .review
                    .as_ref()
                    .is_some_and(|review| review.mr.is_some());
                root.child(
                    tree_note("Every file is viewed", &palette)
                        .when(overview, |note| note.top(px(ROW_HEIGHT))),
                )
            })
            .test_support()
    }
}
