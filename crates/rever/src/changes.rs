use std::{
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, Focusable as _, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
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
use rever_core::{FileDiff, FileStatus, Review, ReviewId, UiMsg, is_shown, is_viewed};
use rever_ui::{MENU_ROW_HEIGHT, Palette, key_text, menu, option_row, path_tree};

use crate::{
    explorer::tree_note,
    review_pane::OpenInEditor,
    sidebar::{
        ROW_HEIGHT, SidebarEvent, TREE_ICON_SIZE, TREE_PADDING_BOTTOM, TREE_PADDING_TOP,
        copy_path_item, file_color, focus_border, folder_icon, menu_row, select_first_on_focus,
        select_on_right_press, selected_file, tree_row,
    },
    targets::{display_text, text_tooltip},
    workspace::MarkViewedAndNext,
};

const MARK_LABEL_GAP: f32 = 4.;

pub struct ChangesView {
    pub(crate) tree: Entity<TreeState>,
    review: Option<Arc<Review>>,
    by_path: Rc<HashMap<Arc<str>, Arc<FileDiff>>>,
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

        let (files_changed, viewed_changed) = self.review.as_ref().map_or((true, true), |old| {
            (
                !Arc::ptr_eq(&old.files, &review.files),
                !Arc::ptr_eq(&old.viewed, &review.viewed),
            )
        });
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
        if files_changed || hide_changed || (viewed_changed && hide_viewed) {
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

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.review else {
            return;
        };
        let hide = self.hide_viewed;
        let paths = review
            .files
            .iter()
            .filter(|file| is_shown(review, file, hide))
            .map(|file| file.new_path.clone())
            .collect::<Vec<_>>();
        self.all_viewed = paths.is_empty() && !review.files.is_empty();
        let items = if self.as_tree {
            path_tree(paths.iter().map(|path| &**path), true, |dir| {
                !self.closed.contains(dir)
            })
        } else {
            paths
                .iter()
                .map(|path| TreeItem::new(path.to_string(), path.to_string()))
                .collect()
        };

        self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        self.select_active(cx);
    }

    fn jump(&mut self, path: Arc<str>, cx: &mut Context<Self>) {
        // the pane reports the file only once its diff is parsed
        self.active = Some(path.clone().into());
        cx.emit(SidebarEvent::Jump(path));
    }

    fn select_active(&mut self, cx: &mut Context<Self>) {
        let active = self.active.clone();
        self.tree.update(cx, |tree, cx| {
            let index = active.as_ref().and_then(|active| tree.index_of(active));
            tree.set_selected_index(index, cx);
            if let Some(index) = index {
                tree.scroll_to_item(index, ScrollStrategy::Nearest);
            }
        });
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

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let view = cx.entity().downgrade();
        let as_tree = self.as_tree;
        let by_path = self.by_path.clone();
        let review = self.review.clone();
        let row_view = view.clone();
        let row_review = review.clone();
        let menu_by_path = by_path.clone();
        let tree_state = self.tree.clone();
        let tree_focus = self.tree.focus_handle(cx);

        let tree = Tree::new(&self.tree, move |index, entry, selected, window, _| {
            let item = entry.item();
            let path = item.id.clone();
            let (folder, label) = match path.rsplit_once('/') {
                Some((folder, name)) if !as_tree => {
                    (Some(display_text(folder)), display_text(name))
                }
                _ => (None, display_text(&item.label)),
            };
            let depth = if as_tree { entry.depth() } else { 0 };
            let focused_row = selected && tree_focus.is_focused(window);
            let row = ListItem::new(SharedString::from(format!("change-{path}")))
                .aria_selected(selected)
                .h(px(ROW_HEIGHT))
                .py_0()
                .px_0()
                .accessibility_label(display_text(&path));
            let name = |color: Hsla| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(label.clone())
                    .test_text(label.clone())
            };

            if entry.is_folder() {
                return row.child(
                    tree_row(&path, depth, &palette)
                        .child(folder_icon(&path, entry.is_expanded(), &palette))
                        .child(name(palette.text))
                        .when(focused_row, |row| row.child(focus_border(&palette)))
                        .id("folder-tip")
                        .tooltip(text_tooltip(display_text(&path))),
                );
            }

            let file = by_path.get(&*path);
            let viewed = file
                .zip(row_review.as_ref())
                .is_some_and(|(file, review)| is_viewed(review, file));
            let color = if viewed {
                palette.faint
            } else {
                file.map_or(palette.text, |file| file_color(file.status, &palette))
            };
            let renamed_from = file
                .filter(|file| file.status == FileStatus::Renamed)
                .map(|file| {
                    let old = &*file.old_path;
                    let base = old.rsplit_once('/').map_or(old, |(_, base)| base);
                    display_text(&format!("← {base}"))
                });
            let tip = file
                .filter(|file| file.status == FileStatus::Renamed)
                .map_or_else(
                    || display_text(&path),
                    |file| display_text(&format!("{path} ← {}", file.old_path)),
                );
            let jump_view = row_view.clone();
            let jump_path: Arc<str> = Arc::from(&*path);

            select_on_right_press(row, &tree_state, index)
                .on_click(move |_, _, cx| {
                    jump_view
                        .update(cx, |this, cx| this.jump(jump_path.clone(), cx))
                        .ok();
                })
                .child(
                    tree_row(&path, depth, &palette)
                        .id("file-tip")
                        .tooltip(text_tooltip(tip))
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
                                    .id(SharedString::from(format!("viewed-mark-{path}")))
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
            if entry.is_folder() {
                return popup;
            }
            let path: Arc<str> = Arc::from(&*entry.item().id);
            let viewed = menu_by_path
                .get(&*path)
                .is_some_and(|file| is_viewed(review, file));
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

            menu(popup)
                .item(mark)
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
                if let Some(path) = selected_file(&this.tree, window, cx) {
                    this.jump(path, cx);
                }
            }))
            .child(tree)
            .when(self.all_viewed, |root| {
                root.child(tree_note("Every file is viewed", &palette))
            })
            .test_support()
    }
}
