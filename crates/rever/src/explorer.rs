use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, Focusable as _, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    base::{TestTextExt as _, actions::Confirm},
    component::{
        Icon, IconName,
        list::ListItem,
        tree::{Tree, TreeState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use rever_core::{FileStatus, Listing, Part, Review, UiMsg};
use rever_ui::{Palette, failed_state, menu, path_tree};

use crate::{
    changes::open_in_editor_item,
    sidebar::{
        ROW_HEIGHT, SidebarEvent, TREE_ICON_SIZE, TREE_PADDING_BOTTOM, TREE_PADDING_TOP,
        copy_path_item, file_color, focus_border, folder_icon, select_first_on_focus,
        select_on_right_press, selected_file, tree_row,
    },
    targets::{display_text, text_tooltip},
};

const NOTE_PADDING: f32 = 24.;

// drawn over an empty tree, which stays drawn so that it keeps the focus
pub fn tree_note(text: &'static str, palette: &Palette) -> impl IntoElement + use<> {
    div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .p(px(NOTE_PADDING))
        .text_center()
        .text_color(palette.muted)
        .child(div().child(text).test_text(text))
}

pub struct ExplorerView {
    pub(crate) tree: Entity<TreeState>,
    review: Option<Arc<Review>>,
    changed: Rc<HashMap<Arc<str>, FileStatus>>,
    active: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<SidebarEvent> for ExplorerView {}

fn ready(listing: &Listing) -> Option<&Arc<[Arc<str>]>> {
    match listing {
        Listing::Ready(paths) => Some(paths),
        _ => None,
    }
}

fn changed_colors(review: &Review) -> HashMap<Arc<str>, FileStatus> {
    let mut colors: HashMap<Arc<str>, FileStatus> = review
        .files
        .iter()
        .map(|file| (file.new_path.clone(), file.status))
        .collect();
    if review.part != Part::All {
        let entries = review
            .staging
            .staged
            .iter()
            .chain(&*review.staging.unstaged);
        for entry in entries {
            colors.entry(entry.path.clone()).or_insert(entry.status);
        }
    }
    colors
}

impl ExplorerView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        // a deactivated window blurs too, and the place in the tree has to survive that
        let focus_out = cx.on_focus_out(
            &tree.focus_handle(cx),
            window,
            |this: &mut Self, _, window, cx| {
                let highlighted = this
                    .tree
                    .read(cx)
                    .selected_item()
                    .map(|item| item.id.clone());
                // a jump blurs while the file it closes is still open in the state
                let jumped = highlighted.is_some() && highlighted == this.active;
                if window.is_window_active() && !jumped {
                    // a change made while the focus moves asks for no new frame
                    cx.defer_in(window, |this, _, cx| this.select_open(cx));
                }
            },
        );

        let focus_in = select_first_on_focus(&tree, window, cx);

        Self {
            tree,
            _subscriptions: [focus_out, focus_in],
            review: None,
            changed: Rc::default(),
            active: None,
        }
    }

    pub fn show(&mut self, review: &Arc<Review>, cx: &mut Context<Self>) {
        if self
            .review
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, review))
        {
            return;
        }

        let colors_changed = self.review.as_ref().is_none_or(|old| {
            !Arc::ptr_eq(&old.files, &review.files)
                || old.part != review.part
                || !Arc::ptr_eq(&old.staging, &review.staging)
        });
        let same_listing = match (
            self.review.as_ref().and_then(|old| ready(&old.listing)),
            ready(&review.listing),
        ) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        let opened = review.open_file.as_ref().is_some_and(|file| {
            self.review
                .as_ref()
                .and_then(|old| old.open_file.as_ref())
                .is_none_or(|old| old.path != file.path)
        });
        self.review = Some(review.clone());
        if colors_changed {
            self.changed = Rc::new(changed_colors(review));
        }
        if !same_listing {
            let items = match ready(&review.listing) {
                Some(paths) => path_tree(paths.iter().map(|path| &**path), false, |_| false),
                None => Vec::new(),
            };
            self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        }
        // a closed file keeps its row
        if opened || !same_listing {
            self.select_open(cx);
        }
        cx.notify();
    }

    pub fn set_active(&mut self, path: Option<SharedString>, cx: &mut Context<Self>) {
        self.active = path;
        // a jump reports its file before the open one has closed
        self.select(self.active.clone(), cx);
    }

    fn open(&mut self, path: Arc<str>, cx: &mut Context<Self>) {
        let Some(review) = &self.review else {
            return;
        };
        let event = if self.changed.contains_key(&path) {
            // the pane reports the file only once its diff is parsed
            self.active = Some(path.clone().into());
            if review.files.iter().any(|file| file.new_path == path) {
                SidebarEvent::Jump(path)
            } else {
                SidebarEvent::Show(Part::All, path)
            }
        } else {
            SidebarEvent::Send(UiMsg::OpenFile(review.review_id, path))
        };
        cx.emit(event);
    }

    fn select_open(&mut self, cx: &mut Context<Self>) {
        let open = self
            .review
            .as_ref()
            .and_then(|review| review.open_file.as_ref())
            .map(|file| SharedString::from(file.path.to_string()));
        self.select(open.or_else(|| self.active.clone()), cx);
    }

    fn select(&mut self, target: Option<SharedString>, cx: &mut Context<Self>) {
        let Some(target) = target else {
            return;
        };
        self.tree.update(cx, |tree, cx| {
            let index = tree.index_of(&target);
            tree.set_selected_index(index, cx);
            if let Some(index) = index {
                tree.scroll_to_item(index, ScrollStrategy::Nearest);
            }
        });
    }
}

impl Render for ExplorerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let root = div().id("explorer").key_context("Sidebar").size_full();
        let Some(review) = self.review.clone() else {
            return root.test_support();
        };

        if let Listing::Failed(error) = &review.listing {
            return root
                .child(failed_state(
                    "Couldn't list the files",
                    display_text(error),
                    cx,
                ))
                .test_support();
        }

        let view = cx.entity().downgrade();
        let changed = self.changed.clone();
        let menu_view = view.clone();
        let review_id = review.review_id;
        let tree_state = self.tree.clone();
        let tree_focus = self.tree.focus_handle(cx);

        let tree = Tree::new(&self.tree, move |index, entry, selected, window, _| {
            let item = entry.item();
            let path = item.id.clone();
            let label = display_text(&item.label);
            let row = ListItem::new(SharedString::from(format!("entry-{path}")))
                .aria_selected(selected)
                .h(px(ROW_HEIGHT))
                .py_0()
                .px_0()
                .accessibility_label(display_text(&path));
            let focused_row = selected && tree_focus.is_focused(window);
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
                    tree_row(&path, entry.depth(), &palette)
                        .child(folder_icon(&path, entry.is_expanded(), &palette))
                        .child(name(palette.text))
                        .when(focused_row, |row| row.child(focus_border(&palette)))
                        .id("folder-tip")
                        .tooltip(text_tooltip(display_text(&path))),
                );
            }

            let status = changed.get(&*path).copied();
            let color = status.map_or(palette.text, |status| file_color(status, &palette));
            let click_view = view.clone();
            let click_path: Arc<str> = Arc::from(&*path);

            select_on_right_press(row, &tree_state, index)
                .on_click(move |_, _, cx| {
                    click_view
                        .update(cx, |this, cx| this.open(click_path.clone(), cx))
                        .ok();
                })
                .child(
                    tree_row(&path, entry.depth(), &palette)
                        .id("file-tip")
                        .tooltip(text_tooltip(display_text(&path)))
                        .child(
                            Icon::new(IconName::File)
                                .size(px(TREE_ICON_SIZE))
                                .text_color(palette.faint),
                        )
                        .child(name(color))
                        .when(focused_row, |row| row.child(focus_border(&palette))),
                )
        })
        .pt(px(TREE_PADDING_TOP))
        .pb(px(TREE_PADDING_BOTTOM))
        .context_menu(move |_, entry, popup, _, _| {
            if entry.is_folder() {
                return popup;
            }
            let path: Arc<str> = Arc::from(&*entry.item().id);
            menu(popup)
                .item(open_in_editor_item(
                    menu_view.clone(),
                    review_id,
                    path.clone(),
                ))
                .item(copy_path_item(menu_view.clone(), path))
        });

        let no_files = ready(&review.listing).is_some_and(|paths| paths.is_empty());
        root.relative()
            .capture_action(cx.listener(|this, _: &Confirm, window, cx| {
                if let Some(path) = selected_file(&this.tree, window, cx) {
                    this.open(path, cx);
                }
            }))
            .child(tree)
            .when(no_files, |root| root.child(tree_note("No files", &palette)))
            .test_support()
    }
}
