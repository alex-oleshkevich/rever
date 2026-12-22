use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window,
    base::TestTextExt as _,
    component::{
        Icon, IconName, Sizable as _, h_flex,
        list::ListItem,
        tree::{Tree, TreeState},
        v_flex,
    },
    div, px,
};
use rever_core::{FileStatus, Listing, Review, UiMsg};
use rever_ui::{Palette, error_detail, menu, path_tree};

use crate::sidebar::{
    INDENT_BASE, INDENT_STEP, ROW_HEIGHT, SidebarEvent, copy_path_item, file_color,
};

const ROW_GAP: f32 = 6.;
const FAILED_GAP: f32 = 4.;
const FAILED_PADDING: f32 = 12.;

pub struct ExplorerView {
    tree: Entity<TreeState>,
    review: Option<Arc<Review>>,
    changed: Rc<HashMap<Arc<str>, FileStatus>>,
    active: Option<SharedString>,
}

impl EventEmitter<SidebarEvent> for ExplorerView {}

fn ready(listing: &Listing) -> Option<&Arc<[Arc<str>]>> {
    match listing {
        Listing::Ready(paths) => Some(paths),
        _ => None,
    }
}

impl ExplorerView {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            tree: cx.new(|cx| TreeState::new(cx)),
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

        let files_changed = self
            .review
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(&old.files, &review.files));
        let same_listing = match (
            self.review.as_ref().and_then(|old| ready(&old.listing)),
            ready(&review.listing),
        ) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        self.review = Some(review.clone());
        if files_changed {
            self.changed = Rc::new(
                review
                    .files
                    .iter()
                    .map(|file| (file.new_path.clone(), file.status))
                    .collect(),
            );
        }
        if !same_listing {
            let items = match ready(&review.listing) {
                Some(paths) => path_tree(paths.iter().map(|path| &**path), false, |_| false),
                None => Vec::new(),
            };
            self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        }
        self.select_open(cx);
        cx.notify();
    }

    pub fn set_active(&mut self, path: Option<SharedString>, cx: &mut Context<Self>) {
        self.active = path;
        self.select_open(cx);
    }

    fn select_open(&mut self, cx: &mut Context<Self>) {
        let open = self
            .review
            .as_ref()
            .and_then(|review| review.open_file.as_ref())
            .map(|file| SharedString::from(file.path.to_string()));
        let Some(target) = open.or_else(|| self.active.clone()) else {
            return;
        };
        self.tree.update(cx, |tree, cx| {
            if let Some(index) = tree.index_of(&target) {
                tree.set_selected_index(Some(index), cx);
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
            let title = "Couldn't list the files";
            return root
                .child(
                    v_flex()
                        .gap(px(FAILED_GAP))
                        .p(px(FAILED_PADDING))
                        .child(div().text_color(palette.text).child(title).test_text(title))
                        .child(error_detail(error.to_string(), cx).test_text(error.to_string())),
                )
                .test_support();
        }

        let view = cx.entity().downgrade();
        let changed = self.changed.clone();
        let review_id = review.review_id;
        let menu_view = view.clone();

        let tree = Tree::new(&self.tree, move |_, entry, selected, _, _| {
            let item = entry.item();
            let path = item.id.clone();
            let label = item.label.clone();
            let row = ListItem::new(SharedString::from(format!("entry-{path}")))
                .aria_selected(selected)
                .h(px(ROW_HEIGHT))
                .py_0()
                .pl(px(INDENT_BASE + entry.depth() as f32 * INDENT_STEP))
                .pr(px(INDENT_BASE))
                .accessibility_label(path.clone());
            let name = |color: Hsla| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(label.clone())
                    .test_text(label.clone())
            };

            if entry.is_folder() {
                let chevron = if entry.is_expanded() {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                return row.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(ROW_GAP))
                        .child(Icon::new(chevron).small().text_color(palette.faint))
                        .child(
                            Icon::new(IconName::Folder)
                                .small()
                                .text_color(palette.muted),
                        )
                        .child(name(palette.text)),
                );
            }

            let status = changed.get(&*path).copied();
            let color = status.map_or(palette.text, |status| file_color(status, &palette));
            let click_view = view.clone();
            let click_path: Arc<str> = Arc::from(&*path);

            row.on_click(move |_, _, cx| {
                let event = if status.is_some() {
                    SidebarEvent::Jump(click_path.clone())
                } else {
                    SidebarEvent::Send(UiMsg::OpenFile(review_id, click_path.clone()))
                };
                click_view.update(cx, |_, cx| cx.emit(event)).ok();
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .child(Icon::new(IconName::File).small().text_color(palette.muted))
                    .child(name(color)),
            )
        })
        .context_menu(move |_, entry, popup, _, _| {
            if entry.is_folder() {
                return popup;
            }
            let path: Arc<str> = Arc::from(&*entry.item().id);
            menu(popup).item(copy_path_item(menu_view.clone(), path))
        });

        root.child(tree).test_support()
    }
}
