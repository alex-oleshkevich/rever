use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, ClipboardItem, Context, Div, ElementId,
    Entity, EntityId, EventEmitter, FocusHandle, Focusable as _, FontWeight, InputEvent as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset, ListState,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, WeakEntity, Window,
    base::TestTextExt as _,
    canvas,
    component::{
        ActiveTheme as _, IconName,
        diff::{
            Diff, DiffAnnotation, DiffDecoration, DiffEvent, DiffFile, DiffFileStatus,
            DiffGutterMarker, DiffInlineUnit, DiffLinePosition, DiffLineRange, DiffMode,
            DiffParseOptions, DiffSide, DiffState,
        },
        h_flex,
        input::{Copy, InputEvent, TextareaState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, list, point,
    prelude::FluentBuilder as _,
    px, relative, rems,
};
use rever_core::{
    Anchor, Change, DiffRefs, DiffView, Draft, DraftId, DraftInput, FileDiff, Files, Forge,
    ForgeWrite, Highlights, HunkAction, JobId, LineRef, LineSide, Load, Part, Post, PostState,
    Review, ReviewId, Settings, Spot, Stored, Target, UiMsg, is_viewed, starts_collapsed,
};
use rever_ui::{
    MENU_ROW_HEIGHT, Palette, disabled_option_row, failed_state, hint, icon_button, key_text,
    kit_rem, menu, menu_entry, option_row, outline_button, panel_head, rem_scope, segment_button,
    segment_group,
};
use tracing::{info, warn};

use crate::{
    comment_view::{
        CONTENT_MAX_WIDTH, ComposerButtons, KIT_PADDING, composer_block, draft_block, field_button,
        lost_line, open_field,
    },
    drafts::{
        HUNK_CONTEXT, Picked, Place, PlacedDraft, PlacedThread, can_comment, edited_note,
        in_thread, location, pick, pick_new, place_drafts, suggestion,
    },
    file_view::code_size,
    nav::{NavLine, is_stop, nav_lines},
    overview::{OverviewItem, overview_head, overview_items},
    sidebar::OVERVIEW,
    syntax::highlighter,
    targets::{display_text, text_tooltip},
    thread_view::{ThreadComposer, ThreadLook, thread_block},
    workspace::{MarkViewedAndNext, StageFile, ToggleDiffMode, ToggleWhitespace},
};

pub const SPLIT_MIN_WIDTH: f32 = 760.;
const HEADER_GAP: f32 = 8.;
const COUNT_TEXT_SIZE: f32 = 12.;
// where the kit's file headers start their names, in rems
const TOOLBAR_LEFT: f32 = 1.75;
const LINE_WIDTH: f32 = 1.;
// gpui's own limit for a press that became a drag
const DRAG_THRESHOLD: f64 = 2.;
const SCROLLBAR_WIDTH: f32 = 16.;
const OUTSIDE_WINDOW: f32 = -1.;
const CURSOR_BAR_WIDTH: f32 = 2.;
const HEADER_BAR_GAP: f32 = 3.;
// the kit lands a revealed line 1 px under the pinned header's lower border
const EDGE_SLACK: f32 = 1.5;
const HEADER_ROWS: usize = 2;
const MARGIN_ROWS: usize = 2;
const COMMENT_LINE_LIMIT: f32 = 2. / 3.;
// the kit's row height, which it keeps private
const ROW_HEIGHT_RATIO: f32 = 1.6;
const COMPOSER_MIN_ROWS: usize = 3;
const COMPOSER_MAX_ROWS: usize = 12;
const FIELD_MIN_ROWS: usize = 1;
const OVERVIEW_OVERDRAW: f32 = 200.;
const OVERVIEW_ROW_HINT: f32 = 90.;
const OVERVIEW_LEFT: f32 = 96.;
const OVERVIEW_RIGHT: f32 = 24.;
const OVERVIEW_TOP: f32 = 24.;
const OVERVIEW_BOTTOM: f32 = 28.;
const OVERVIEW_GAP: f32 = 16.;
const HEADING_GAP: f32 = 28.;
const HEADING_SIZE: f32 = 14.;
const OVERVIEW_LINE_HEIGHT: f32 = 1.55;
// the diff's own steps: rems for a line, a share of the viewport for a page
const OVERVIEW_LINE_SCROLL: f32 = 1.5;
const OVERVIEW_PAGE_SCROLL: f32 = 0.9;

gpui_kit::actions!(
    rever,
    [
        NextLine,
        PreviousLine,
        NextChange,
        PreviousChange,
        NextFile,
        PreviousFile,
        OpenInEditor,
        Comment,
        SuggestChange,
        AddComment,
        CancelComment,
        CommentNow,
        NextThread,
        PreviousThread,
        StageHunk,
        StageHunkAndPrevious
    ]
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cursor {
    Line(DiffLinePosition),
    File(SharedString),
}

impl Cursor {
    fn path(&self) -> &SharedString {
        match self {
            Self::Line(position) => position.path(),
            Self::File(path) => path,
        }
    }
}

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
    // the line the pointer last entered; the kit keeps the lines of a text selection to itself,
    // so a press and its release take them from here
    pointed: Option<DiffLinePosition>,
    pressing: Option<Press>,
    marked: Option<(DiffLinePosition, DiffLinePosition)>,
    ready: bool,
    viewed: Arc<BTreeSet<Arc<str>>>,
    viewed_map: Arc<BTreeMap<Arc<str>, Arc<str>>>,
    hide_viewed: bool,
    active: Option<SharedString>,
    top: Option<Top>,
    drawn: Rc<Drawn>,
    check: Option<Check>,
    // set by every move rever makes, and held until the user scrolls, clicks or types: a list
    // that clamps after a move draws one more header a frame later
    jumped: bool,
    pending: Option<Pending>,
    part: Part,
    working_tree: bool,
    load_id: JobId,
    loaded: bool,
    parsing: bool,
    shown: Option<JobId>,
    cursor: Option<Cursor>,
    nav: HashMap<SharedString, Arc<[NavLine]>>,
    paths: HashMap<SharedString, usize>,
    visible_rows: Rc<Cell<usize>>,
    workspace_focus: FocusHandle,
    drafts: Arc<[PlacedDraft]>,
    review: Option<Arc<Review>>,
    threads: Arc<[PlacedThread]>,
    posts: Arc<[(JobId, Post)]>,
    // resolved threads the user opened
    opened: HashSet<Arc<str>>,
    on_overview: bool,
    overview: ListState,
    overview_items: Vec<OverviewItem>,
    composer: Option<Composer>,
    writing: bool,
    away: FocusHandle,
    can_comment: bool,
    hunks: HashMap<SharedString, Arc<[NavLine]>>,
    stored: Stored,
    _parse: Option<Task<()>>,
    _diff_subscriptions: Vec<Subscription>,
    _keys: Subscription,
    highlights: Arc<Highlights>,
    palette: Palette,
    _palette: Subscription,
}

enum Pending {
    File {
        part: Part,
        path: SharedString,
    },
    // `ix` counts the file's changes: line numbers move when a hunk is staged
    Change {
        after: JobId,
        path: SharedString,
        ix: usize,
        earlier: Vec<SharedString>,
    },
}

struct Press {
    at: Point<Pixels>,
    from: DiffLinePosition,
    to: DiffLinePosition,
}

struct Composer {
    review_id: ReviewId,
    draft_id: Option<DraftId>,
    // a new reply or comment, decided when it opens: `draft_id` can go away later
    field: bool,
    anchor: Anchor,
    quote: Arc<str>,
    at: Option<DiffRefs>,
    place: Place,
    before: SharedString,
    text: Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    _subscriptions: Vec<Subscription>,
}

impl Composer {
    fn lost_its_line(&self) -> bool {
        matches!(self.anchor, Anchor::Line { .. }) && !matches!(self.place, Place::Line(_))
    }
}

struct Editing {
    anchor: Anchor,
    quote: Arc<str>,
    nowhere: bool,
    draft_id: Option<DraftId>,
    field: bool,
    text: Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
}

// what the blocks of threads, drafts and the composer are built from, for visible rows only
struct Blocks {
    review: Option<Arc<Review>>,
    opened: HashSet<Arc<str>>,
    drafts: Arc<[PlacedDraft]>,
    posts: Arc<[(JobId, Post)]>,
    editing: Option<Editing>,
}

impl Blocks {
    fn buttons(&self) -> ComposerButtons {
        let Some(editing) = &self.editing else {
            return ComposerButtons::Local;
        };
        if editing.field {
            return ComposerButtons::Field;
        }
        if matches!(editing.anchor, Anchor::Edit { .. }) {
            return ComposerButtons::Edit;
        }
        match self
            .review
            .as_deref()
            .map(|review| (review, &review.history))
        {
            Some((review, &Target::Mr { forge, .. })) => {
                let blocked = if review.target != review.history {
                    Some("Check all commits to comment now")
                } else {
                    editing.nowhere.then_some(match forge {
                        Forge::GitLab => "This line isn't in the merge request",
                        Forge::GitHub => "This line isn't in the pull request",
                    })
                };
                ComposerButtons::Mr { blocked }
            }
            _ => ComposerButtons::Local,
        }
    }

    fn running(&self) -> impl Iterator<Item = &ForgeWrite> {
        running(&self.posts)
    }

    fn posting(&self, draft: &Draft) -> bool {
        posting(&self.posts, draft)
    }

    fn look(&self, item: &PlacedThread, location: Option<SharedString>) -> ThreadLook {
        let thread_id = &item.thread.thread_id;
        let review = self.review.as_deref();
        let drafts = self
            .drafts
            .iter()
            .filter(|placed| in_thread(&item.thread, &placed.draft.anchor))
            .map(|placed| (placed.clone(), self.posting(&placed.draft)))
            .collect();
        let composer = self
            .editing
            .as_ref()
            .filter(|editing| in_thread(&item.thread, &editing.anchor))
            .map(|editing| ThreadComposer {
                note_id: edited_note(&editing.anchor),
                quote: editing.quote.clone(),
                draft_id: editing.draft_id,
                text: editing.text.clone(),
                scroll_in: editing.scroll_in.clone(),
                buttons: self.buttons(),
            });
        let resolving = self.running().any(
            |write| matches!(write, ForgeWrite::Resolve { thread_id: at, .. } if at == thread_id),
        );
        let deleting = self
            .running()
            .filter_map(|write| match write {
                ForgeWrite::Delete { note_id, .. } => Some(*note_id),
                _ => None,
            })
            .collect();
        ThreadLook {
            me: review.and_then(|review| review.threads.found.as_ref()?.me),
            project_url: review
                .and_then(|review| review.mr.as_ref())
                .map(|mr| mr.project_url.clone())
                .unwrap_or_default(),
            open: self.opened.contains(thread_id),
            location,
            drafts,
            composer,
            resolving,
            deleting,
        }
    }
}

fn running(posts: &[(JobId, Post)]) -> impl Iterator<Item = &ForgeWrite> {
    posts
        .iter()
        .filter(|(_, post)| post.state == PostState::Running)
        .map(|(_, post)| &post.write)
}

// draft ids change with every load, so a post knows its draft by place and text
fn posting(posts: &[(JobId, Post)], draft: &Draft) -> bool {
    running(posts).any(|write| write.carries(&draft.anchor, &draft.body))
}

#[derive(Clone, PartialEq)]
struct Top {
    path: SharedString,
    pinned: bool,
}

#[derive(Default)]
struct Drawn {
    top: Cell<Option<Top>>,
    header_bottom: Cell<Pixels>,
    // `header_bottom` as the last frame left it, for a press to read
    top_header_bottom: Cell<Pixels>,
    right: Cell<Pixels>,
    bar: Cell<Option<Bounds<Pixels>>>,
    bar_in_view: Cell<bool>,
    diff: Cell<Option<EntityId>>,
}

// a scroll is an estimate, so the next frame checks that the cursor is in view
#[derive(Clone, Copy, PartialEq)]
enum Check {
    Estimate,
    Centered,
    // a comment stands below its line, so the line has to leave room for it
    Comment,
}

pub enum PaneEvent {
    Active(Option<SharedString>),
    Say(&'static str),
    Discarded(&'static str, UiMsg),
    // with the load that was shown when the user chose it
    Change {
        change: Change,
        seen: Option<JobId>,
        back: bool,
    },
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
        // the global is set on every settings change, font sizes included
        let _palette = cx.observe_global::<Palette>(|pane, cx| {
            let palette = *cx.global::<Palette>();
            if palette != pane.palette {
                pane.palette = palette;
                let highlight = highlighter(pane.highlights.clone(), palette);
                pane.diff
                    .update(cx, |diff, cx| diff.set_syntax_highlighter(highlight, cx));
            }
        });
        // before dispatch: the key's own action may set `jumped` again
        let keys = cx.weak_entity();
        let _keys = cx.intercept_keystrokes(move |_, _, cx| {
            keys.update(cx, |pane, _| pane.jumped = false).ok();
        });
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
            pointed: None,
            pressing: None,
            marked: None,
            ready: false,
            viewed: Arc::default(),
            viewed_map: Arc::default(),
            hide_viewed: false,
            active: None,
            top: None,
            drawn: Rc::default(),
            check: None,
            jumped: false,
            pending: None,
            part: Part::All,
            working_tree: false,
            load_id: JobId(0),
            loaded: false,
            parsing: false,
            shown: None,
            cursor: None,
            nav: HashMap::new(),
            paths: HashMap::new(),
            visible_rows: Rc::default(),
            workspace_focus,
            drafts: Arc::from([]),
            review: None,
            threads: Arc::from([]),
            posts: Arc::from([]),
            opened: HashSet::new(),
            on_overview: false,
            overview: ListState::new(0, ListAlignment::Top, px(OVERVIEW_OVERDRAW)),
            overview_items: Vec::new(),
            composer: None,
            writing: false,
            away: cx.focus_handle(),
            can_comment: false,
            hunks: HashMap::new(),
            stored: Stored::Loading,
            _parse: None,
            _diff_subscriptions: Vec::new(),
            _keys,
            highlights: Arc::default(),
            palette: *cx.global::<Palette>(),
            _palette,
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

        // before the early return: the state file's answer arrives without new files
        let stored_changed = self.stored != review.stored;
        self.stored = review.stored;
        self.part = review.part;
        self.working_tree = review.target == Target::WorkingTree;
        self.load_id = review.load_id;
        self.loaded = review.load == Load::Ready;

        if !new_files {
            if stored_changed {
                self.refresh_can_comment(cx);
                cx.notify();
            }
            if viewed_changed || hide_changed {
                cx.notify();
                if self.ready {
                    self.collapse_viewed(&old_viewed, hide_turned_on, collapse_generated, cx);
                }
            }
            self.settle(cx);
            return;
        }

        let fresh = new_review || !self.ready || self.files.is_empty();
        // its anchor belongs to the review that is going away
        if new_review && let Some(message) = self.take_comment(cx) {
            cx.emit(message);
        }
        self.review_id = Some(review.review_id);
        self.files = review.files.clone();
        self.paths = self
            .files
            .iter()
            .enumerate()
            .map(|(ix, file)| (SharedString::from(&file.new_path), ix))
            .collect();
        self.nav.clear();
        self.hunks.clear();
        self.totals = self.files.iter().fold((0, 0), |(added, removed), file| {
            (
                added + u64::from(file.added),
                removed + u64::from(file.removed),
            )
        });
        if fresh {
            self.ready = false;
        }
        if new_review {
            self.cursor = None;
            self.pending = None;
            self.shown = None;
            self.highlights = Arc::default();
            self.new_diff(Vec::new(), Vec::new(), window, cx);
        } else {
            self.keep_composer(review.shown_version(), cx);
        }
        self.refresh_can_comment(cx);
        cx.notify();

        let files = review.files.clone();
        let review_id = review.review_id;
        self.parsing = true;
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
                    pane.replace(parsed, collapse_generated, window, cx);
                    pane.collapse_viewed(&old_viewed, false, collapse_generated, cx);
                }
                pane.ready = true;
                pane.parsing = false;
                pane.settle(cx);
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

    pub fn shown(&self) -> Option<JobId> {
        self.shown
    }

    pub fn jump_when(&mut self, part: Part, path: SharedString, _: &mut Context<Self>) {
        self.pending = Some(Pending::File { part, path });
    }

    pub fn stage_hunk(&mut self, back: bool, cx: &mut Context<Self>) {
        let change = self
            .cursor_line(cx)
            .and_then(|position| self.hunk_change(&position));
        cx.emit(match change {
            Some(change) => PaneEvent::Change {
                change,
                seen: self.shown,
                back,
            },
            None => PaneEvent::Say("No hunk here"),
        });
    }

    fn hunk_change(&mut self, position: &DiffLinePosition) -> Option<Change> {
        let &file_ix = self.paths.get(position.path())?;
        let lines = self.hunk_lines(position.path());
        let patch = &self.files[file_ix].patch;
        let Picked {
            anchor: Anchor::Line { path, start, .. },
            ..
        } = pick(&lines, patch, &line_range(position))?
        else {
            return None;
        };
        let action = if self.part == Part::Staged {
            HunkAction::Unstage
        } else {
            HunkAction::Stage
        };
        Some(Change::Hunk(action, path, start))
    }

    pub fn sent(&mut self, change: &Change, back: bool, cx: &App) {
        self.pending = match change {
            Change::Hunk(_, path, line) => self.change_of(path, *line, back, cx),
            _ => None,
        };
    }

    fn change_of(&mut self, path: &str, line: LineRef, back: bool, cx: &App) -> Option<Pending> {
        let path = SharedString::from(path.to_string());
        let side = match line.side {
            LineSide::Old => DiffSide::Original,
            LineSide::New => DiffSide::Modified,
        };
        let lines = self.hunk_lines(&path);
        let position = DiffLinePosition::new(path.clone(), side, line.line as usize);
        let at = line_of(&lines, &position)?;
        let start = lines[..=at]
            .iter()
            .rposition(|line| line.gap_before)
            .unwrap_or_default();
        let mut ix = changes(&lines).take_while(|&ix| ix < start).count();

        let mut earlier = Vec::new();

        // listed before the write: the hunk's file can leave the view, and its order with it
        if back && ix > 0 {
            ix -= 1;
        } else if back {
            earlier = self.change_files(cx);
            earlier.retain(|file| self.order(file) < self.order(&path));
        }

        Some(Pending::Change {
            after: self.load_id,
            path,
            ix,
            earlier,
        })
    }

    pub fn hunk_failed(&mut self, load_id: JobId) {
        self.pending.take_if(
            |pending| matches!(pending, Pending::Change { after, .. } if *after != load_id),
        );
    }

    // the staged hunk has left the view, so its number now names the next one
    fn go_to_change(
        &mut self,
        path: &SharedString,
        ix: usize,
        mut earlier: Vec<SharedString>,
        cx: &mut Context<Self>,
    ) {
        earlier.retain(|file| self.paths.contains_key(file));
        if let Some(position) = self.find(&earlier, None, false, is_stop, cx) {
            self.move_to(position, true, cx);
            return;
        }
        let Some(&file_ix) = self.paths.get(path) else {
            return;
        };
        let lines = self.hunk_lines(path);
        let target = changes(&lines)
            .nth(ix)
            .map(|at| lines[at].position.clone())
            .or_else(|| {
                let mut later = self.change_files(cx);
                later.retain(|path| self.order(path) > file_ix);
                self.find(&later, None, true, is_stop, cx)
            })
            .or_else(|| {
                changes(&lines)
                    .next_back()
                    .map(|at| lines[at].position.clone())
            });
        if let Some(position) = target {
            self.move_to(position, true, cx);
        }
    }

    fn cursor_line(&self, cx: &App) -> Option<DiffLinePosition> {
        match &self.cursor {
            Some(Cursor::Line(position))
                if !self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                Some(position.clone())
            }
            _ => None,
        }
    }

    // an equal reload never reaches `replace`, so both ends of `show` come here
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.parsing {
            return;
        }
        self.shown = Some(self.load_id);
        if !self.loaded {
            return;
        }
        let due = self.pending.take_if(|pending| match pending {
            Pending::File { part, .. } => *part == self.part,
            // the state that says git is running still has the hunk
            Pending::Change { after, .. } => *after != self.load_id,
        });
        match due {
            Some(Pending::File { path, .. }) => self.jump(&path, cx),
            Some(Pending::Change {
                path, ix, earlier, ..
            }) => self.go_to_change(&path, ix, earlier, cx),
            None => {}
        }
    }

    pub fn ask_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.asked = mode;
        self.apply_mode(cx);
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
        self.leave_overview(cx);
        if !self.ready {
            let path = SharedString::from(path.to_string());
            self.pending = Some(Pending::File {
                part: self.part,
                path,
            });
            return;
        }
        self.pending = None;
        let Some(review_id) = self.review_id else {
            return;
        };
        let Some(file) = self
            .files
            .iter()
            .find(|file| file.new_path.as_ref() == path)
            .cloned()
        else {
            cx.emit(PaneEvent::Say(if self.hide_whitespace {
                "Show whitespace changes to see this file"
            } else {
                "This file has no changes"
            }));
            return;
        };

        self.clear_selection(cx);
        if self.hide_viewed && self.viewed.contains(path) {
            self.hide_viewed = false;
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
        self.check = None;

        let path = SharedString::from(path.to_string());
        // a collapse before the next frame must not scroll back to the old top
        self.top = Some(Top {
            path: path.clone(),
            pinned: false,
        });
        self.active = Some(path.clone());
        self.jumped = true;
        self.cursor = Some(self.file_cursor(&path, cx));
        cx.emit(PaneEvent::Active(Some(path)));
        cx.notify();
    }

    // the cursor's file is the active one until a scroll brings another header to the top
    fn set_cursor(&mut self, position: DiffLinePosition, cx: &mut Context<Self>) {
        self.pending = None;
        let path = position.path().clone();
        self.cursor = Some(Cursor::Line(position));
        self.activate(path, cx);
        cx.notify();
    }

    fn activate(&mut self, path: SharedString, cx: &mut Context<Self>) {
        // keeps the header the next frame records from undoing this
        self.jumped = true;
        if self.active.as_ref() != Some(&path) {
            self.active = Some(path);
            cx.emit(PaneEvent::Active(self.shown_row()));
        }
    }

    pub fn mark_viewed_and_next(&mut self, highlighted: Option<Arc<str>>, cx: &mut Context<Self>) {
        // the active file isn't on screen
        if highlighted.is_none() && self.on_overview() {
            cx.emit(PaneEvent::Say("No file to mark as viewed"));
            return;
        }
        if !self.ready {
            return;
        }
        let Some(review_id) = self.review_id else {
            return;
        };
        let Some(target) = self.target(highlighted) else {
            return;
        };
        let Some(at) = self
            .files
            .iter()
            .position(|file| file.new_path.as_ref() == target.as_ref())
        else {
            cx.emit(PaneEvent::Say("This file has no changes"));
            return;
        };

        cx.emit(UiMsg::MarkViewed(
            review_id,
            Arc::from(target.as_ref()),
            true,
        ));
        self.set_collapsed(vec![target.clone()], true, cx);
        let len = self.files.len();
        let next = (1..len)
            .map(|step| &self.files[(at + step) % len].new_path)
            .find(|path| !self.viewed.contains(*path))
            .cloned();
        if let Some(next) = next {
            self.jump(&next, cx);
        }
    }

    pub(crate) fn target(&self, highlighted: Option<Arc<str>>) -> Option<SharedString> {
        highlighted
            .map(|path| SharedString::from(path.to_string()))
            .or_else(|| self.active.clone())
            .or_else(|| {
                self.files
                    .first()
                    .map(|file| SharedString::from(file.new_path.to_string()))
            })
    }

    pub fn cursor(&self) -> Option<&Cursor> {
        self.cursor.as_ref()
    }

    pub fn move_line(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.leave_overview(cx) || !self.ready {
            return;
        }
        let Some(cursor) = self.cursor.clone() else {
            self.move_change(true, cx);
            return;
        };

        let files = self.walkable(cx);
        let from = self.place(&cursor, cx);
        let shown = |lines: &[NavLine], ix: usize| lines[ix].shown;
        if let Some(position) = self.find(&files, Some(from), forward, shown, cx) {
            self.move_to(position, false, cx);
        }
    }

    pub fn move_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.leave_overview(cx) || !self.ready {
            return;
        }
        let files = self.change_files(cx);
        let from = self.cursor.clone().map(|cursor| self.place(&cursor, cx));
        let target = self
            .find(&files, from, forward, is_stop, cx)
            .or_else(|| self.find(&files, None, forward, is_stop, cx));
        if let Some(position) = target {
            self.move_to(position, true, cx);
        }
    }

    pub fn move_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let from = self.cursor.as_ref().map(Cursor::path);
        let from = from.or(self.active.as_ref()).cloned();
        self.move_file_from(from.as_ref(), forward, cx);
    }

    pub(crate) fn move_file_from(
        &mut self,
        from: Option<&SharedString>,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        if self.leave_overview(cx) || !self.ready {
            return;
        }
        let diff = self.diff.read(cx);
        let mut files = diff
            .files()
            .iter()
            .map(|file| file.path().clone())
            .collect::<Vec<_>>();
        files.dedup();
        if files.is_empty() {
            return;
        }
        let at = from
            .and_then(|from| files.iter().position(|path| path == from))
            .unwrap_or_default();
        let len = files.len();
        let Some(target) = (1..=len)
            .map(|step| &files[(at + if forward { step } else { len - step }) % len])
            .find(|path| !(self.hide_viewed && self.viewed.contains(&***path)))
            .cloned()
        else {
            return;
        };

        self.jump(&target, cx);
        if let Some(Cursor::Line(position)) = self.cursor.clone()
            && let Some(target) = self.locate(&position, cx)
        {
            self.reveal(target, false, cx);
            self.check = Some(Check::Estimate);
        }
    }

    pub fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        if self.on_overview() {
            cx.emit(PaneEvent::Say("No file to open"));
            return;
        }
        if !self.ready {
            return;
        }
        match self.cursor.clone() {
            Some(Cursor::Line(position))
                if !self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                let selected = self.selected_range(cx);
                let first = selected.and_then(|range| self.selection_start(&range, &position, cx));
                self.open_line(&first.unwrap_or(position), cx)
            }
            Some(cursor) => self.open_file(cursor.path(), cx),
            None => {
                if let Some(position) = self.diff.read(cx).top_visible_line(DiffSide::Modified) {
                    self.open_line(&position, cx);
                }
            }
        }
    }

    fn open_line(&mut self, position: &DiffLinePosition, cx: &mut Context<Self>) {
        let line = match self.locate(position, cx) {
            Some((_, line)) => self.lines(position.path(), cx)[line].new_line,
            None => position.line() as u32,
        };
        self.open_at(position.path(), line, cx);
    }

    fn open_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.open_at(path, 1, cx);
    }

    fn open_at(&self, path: &str, line: u32, cx: &mut Context<Self>) {
        if let (Some(review_id), Some(&ix)) = (self.review_id, self.paths.get(path)) {
            let path = self.files[ix].new_path.clone();
            cx.emit(UiMsg::OpenInEditor(review_id, path, line));
        }
    }

    pub fn show_drafts(&mut self, drafts: Arc<[PlacedDraft]>, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.drafts, &drafts) {
            self.close_settled(&drafts, cx);
            self.drafts = drafts;
            cx.notify();
        }
    }

    // the draft of a failed post can turn up on GitLab after all
    fn close_settled(&mut self, drafts: &[PlacedDraft], cx: &App) {
        let Some(composer) = &self.composer else {
            return;
        };
        let Some(draft_id) = composer.draft_id else {
            return;
        };
        let kept = drafts.iter().any(|placed| {
            placed.draft.draft_id == draft_id
                || (placed.draft.anchor == composer.anchor
                    && *placed.draft.body == *composer.before)
        });
        if self.stored != Stored::Loaded || self.placed(draft_id).is_none() || kept {
            return;
        }

        // text typed since then is a comment of its own, and stays
        if composer.text.read(cx).value().trim() == &*composer.before {
            self.composer = None;
        } else if let Some(composer) = &mut self.composer {
            composer.draft_id = None;
        }
    }

    pub fn show_posts(
        &mut self,
        posts: Vec<(JobId, Post)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *self.posts == *posts {
            return;
        }
        let old = std::mem::replace(&mut self.posts, posts.into());
        cx.notify();

        let failed = |post: &Post| post.state == PostState::Failed;
        for (job_id, post) in self.posts.clone().iter() {
            // a failure can come again before its dismissal is through
            if !failed(post) || old.iter().any(|(id, old)| id == job_id && failed(old)) {
                continue;
            }
            if let ForgeWrite::Comment { draft, .. } = &post.write {
                self.bring_back(draft, window, cx);
            }
            cx.emit(UiMsg::DismissPost(*job_id));
        }
    }

    // the text of a failed post goes back into the composer; the focus stays where it is
    fn bring_back(&mut self, sent: &Draft, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review_id) = self.review_id.filter(|_| self.stored == Stored::Loaded) else {
            return;
        };
        if self.composer.is_some() {
            return;
        }
        let Some(placed) = self
            .drafts
            .iter()
            .find(|placed| {
                placed.draft.anchor == sent.anchor
                    && placed.draft.body == sent.body
                    && placed.place != Place::Gone
            })
            .cloned()
        else {
            return;
        };

        let draft_id = Some(placed.draft.draft_id);
        self.put(review_id, draft_id, placed.draft, placed.place, window, cx);
        if let Some(composer) = &self.composer {
            // nor does the view jump to it
            composer.scroll_in.set(false);
        }
        self.writing = false;
        self.register_rows(cx);
    }

    pub fn show_threads(
        &mut self,
        review: &Arc<Review>,
        threads: Arc<[PlacedThread]>,
        cx: &mut Context<Self>,
    ) {
        let was = self.on_overview();
        let old = self.review.replace(review.clone());
        let same_history = old
            .as_ref()
            .is_some_and(|old| old.history == review.history);
        // an MR opens on its Overview, a narrowed diff is asked for to be seen
        self.on_overview = match &old {
            // a refresh changes the target of the review in place
            Some(old) if same_history => {
                self.on_overview
                    && (old.target == review.target || old.review_id == review.review_id)
            }
            _ => matches!(review.history, Target::Mr { .. }),
        };

        let items = match review.mr {
            Some(_) => overview_items(review, &threads),
            None => Vec::new(),
        };
        let listed = self.overview_items != items;
        // only a thread or note that was listed: an edited draft of one dropped earlier stays open
        let has = |threads: &[PlacedThread], anchor: &Anchor| {
            threads.iter().any(|item| in_thread(&item.thread, anchor))
        };
        let in_diff = |threads: &[PlacedThread], anchor: &Anchor| {
            threads
                .iter()
                .any(|item| item.place != Place::Gone && in_thread(&item.thread, anchor))
        };
        let dropped = same_history
            && self.composer.as_ref().is_some_and(|composer| {
                let anchor = &composer.anchor;
                has(&self.threads, anchor) && !has(&threads, anchor)
                    || !self.on_overview()
                        && in_diff(&self.threads, anchor)
                        && !in_diff(&threads, anchor)
            });
        let changed = was != self.on_overview()
            || !Arc::ptr_eq(&self.threads, &threads)
            || listed
            || old.is_none_or(|old| old.mr != review.mr);
        if !same_history {
            self.overview.reset(items.len());
        } else if listed {
            splice_items(&self.overview, &self.overview_items, &items);
        }
        let row_of = |pane: &Self| {
            let composer = pane.composer.as_ref().filter(|_| pane.on_overview());
            composer.and_then(|composer| pane.composer_row(composer))
        };
        let had_row = row_of(self).is_some();
        self.threads = threads;
        self.overview_items = items;
        let row_lost = had_row && row_of(self).is_none();
        if (dropped || row_lost)
            && let Some(message) = self.take_comment(cx)
        {
            cx.emit(message);
            cx.emit(PaneEvent::Say("Comment kept as a draft"));
        }
        if listed || !same_history {
            self.register_rows(cx);
        }

        if was != self.on_overview() || (self.on_overview() && !same_history) {
            cx.emit(PaneEvent::Active(self.shown_row()));
        }
        if changed {
            cx.notify();
        }
    }

    pub fn on_overview(&self) -> bool {
        self.on_overview
            && self
                .review
                .as_ref()
                .is_some_and(|review| review.mr.is_some())
    }

    pub fn open_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_overview(cx);
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub fn go_to_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        let Some(place) = self
            .threads
            .iter()
            .find(|item| *item.thread.thread_id == *thread_id)
            .map(|item| item.place.clone())
        else {
            return;
        };
        if place != Place::Gone {
            self.scroll_to(&place, cx);
            return;
        }

        self.show_overview(cx);
        let row = self
            .overview_items
            .iter()
            .position(|item| matches!(item, OverviewItem::Thread(shown) if **shown == *thread_id));
        if let Some(item_ix) = row {
            self.scroll_to_row(item_ix);
        }
    }

    pub(crate) fn toggle_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if !self.opened.remove(thread_id) {
            self.opened.insert(Arc::from(thread_id));
        }
        cx.notify();
    }

    // the list draws a focused row that is scrolled away only if it has the row's focus handle
    fn register_rows(&self, cx: &App) {
        if let Some(composer) = &self.composer
            && let Some(row) = self.composer_row(composer)
        {
            let handle = composer.text.read(cx).focus_handle(cx);
            let top = self.overview.logical_scroll_top();
            self.overview.splice_focusable(row..row + 1, [Some(handle)]);
            // a splice moves the view to the start of the row it replaces
            if top.item_ix == row {
                self.overview.scroll_to(top);
            }
        }
        // for the scrollbar, until a row is measured
        let _ = self
            .overview
            .clone()
            .with_uniform_item_height(px(OVERVIEW_ROW_HINT));
    }

    fn composer_row(&self, composer: &Composer) -> Option<usize> {
        self.overview_items.iter().position(|item| match item {
            OverviewItem::Thread(thread_id) => self.threads.iter().any(|item| {
                item.thread.thread_id == *thread_id && in_thread(&item.thread, &composer.anchor)
            }),
            OverviewItem::Draft(draft_id) => composer.draft_id == Some(*draft_id),
            OverviewItem::Field => {
                composer.anchor == Anchor::General && composer.draft_id.is_none()
            }
            OverviewItem::Head | OverviewItem::Failed(_) | OverviewItem::Heading(_) => false,
        })
    }

    fn composer_drawn(&self) -> bool {
        self.composer.as_ref().is_some_and(|composer| {
            let on_overview = match &composer.place {
                Place::Overview => true,
                Place::Thread(_) => !self.threads.iter().any(|item| {
                    in_thread(&item.thread, &composer.anchor) && item.place != Place::Gone
                }),
                Place::Line(_) | Place::File(_) | Place::Gone => false,
            };
            on_overview == self.on_overview()
        })
    }

    fn scroll_to_row(&self, item_ix: usize) {
        // revealing needs the heights of the rows above, which the list may not have yet
        self.overview.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
    }

    fn blocks(&self) -> Blocks {
        Blocks {
            review: self.review.clone(),
            opened: self.opened.clone(),
            drafts: self.drafts.clone(),
            posts: self.posts.clone(),
            editing: self.composer.as_ref().map(|composer| Editing {
                anchor: composer.anchor.clone(),
                quote: composer.quote.clone(),
                // its number belongs to another diff, unless the draft has its own version
                nowhere: composer.lost_its_line() && composer.at.is_none(),
                draft_id: composer.draft_id,
                field: composer.field,
                text: composer.text.clone(),
                scroll_in: composer.scroll_in.clone(),
            }),
        }
    }

    fn show_overview(&mut self, cx: &mut Context<Self>) {
        self.on_overview = true;
        cx.emit(PaneEvent::Active(self.shown_row()));
        cx.notify();
    }

    // `true` when the Overview was on screen
    fn leave_overview(&mut self, cx: &mut Context<Self>) -> bool {
        let shown = self.on_overview();
        self.on_overview = false;
        if shown {
            // the diff may not have been drawn yet, so its cursor may be out of view
            self.check = Some(Check::Estimate);
            cx.emit(PaneEvent::Active(self.active.clone()));
            cx.notify();
        }
        shown
    }

    // the row of Changes for what is on screen
    fn shown_row(&self) -> Option<SharedString> {
        if self.on_overview() {
            Some(SharedString::from(OVERVIEW))
        } else {
            self.active.clone()
        }
    }

    pub fn composer_text(&self) -> Option<&Entity<TextareaState>> {
        self.composer.as_ref().map(|composer| &composer.text)
    }

    pub fn composer_edits(&self) -> bool {
        self.composer
            .as_ref()
            .is_some_and(|composer| edited_note(&composer.anchor).is_some())
    }

    pub fn take_comment(&mut self, cx: &mut Context<Self>) -> Option<UiMsg> {
        let (review_id, input, changed) = self.close_composer(cx)?;
        changed.then_some(UiMsg::SaveDraft(review_id, input))
    }

    fn close_composer(&mut self, cx: &mut Context<Self>) -> Option<(ReviewId, DraftInput, bool)> {
        let composer = self.composer.take()?;
        cx.notify();

        let text = composer.text.read(cx).value();
        let body = text.trim();
        if body.is_empty() {
            return None;
        }
        let changed = body != &*composer.before;
        let input = DraftInput {
            draft_id: composer.draft_id,
            anchor: composer.anchor,
            quote: composer.quote,
            body: Arc::from(body),
            at: composer.at,
        };
        Some((composer.review_id, input, changed))
    }

    pub(crate) fn comment_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.blocks().buttons() {
            ComposerButtons::Local => return,
            ComposerButtons::Mr {
                blocked: Some(reason),
            } => {
                cx.emit(PaneEvent::Say(reason));
                return;
            }
            ComposerButtons::Mr { blocked: None }
            | ComposerButtons::Field
            | ComposerButtons::Edit => {}
        }
        let outdated = self
            .composer
            .as_ref()
            .and_then(|composer| self.placed(composer.draft_id?))
            .is_some_and(|placed| placed.draft.outdated);
        if let Some((review_id, input, changed)) = self.close_composer(cx) {
            let unchanged_edit =
                !changed && input.draft_id.is_none() && edited_note(&input.anchor).is_some();
            if !unchanged_edit {
                cx.emit(UiMsg::PostNow(review_id, input));
            }
            if outdated {
                cx.emit(PaneEvent::Say("Outdated comments go to the Overview"));
            }
        }
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn reply(&mut self, thread_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let thread_id: Arc<str> = Arc::from(thread_id);
        let draft = blank(Anchor::Reply {
            thread_id: thread_id.clone(),
        });
        self.open(None, draft, Place::Thread(thread_id), window, cx);
    }

    pub(crate) fn edit_note(
        &mut self,
        thread_id: &str,
        note_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(quote) = self
            .threads
            .iter()
            .find(|item| *item.thread.thread_id == *thread_id)
            .and_then(|item| {
                item.thread
                    .notes
                    .iter()
                    .find(|note| note.note_id == note_id)
            })
            .map(|note| note.body.clone())
        else {
            return;
        };
        let thread_id: Arc<str> = Arc::from(thread_id);
        let draft = Draft {
            body: Arc::from(quote.replace('\r', "").trim()),
            quote,
            ..blank(Anchor::Edit {
                thread_id: thread_id.clone(),
                note_id,
            })
        };
        self.open(None, draft, Place::Thread(thread_id), window, cx);
    }

    pub(crate) fn delete_note(
        &mut self,
        thread_id: &str,
        note_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(review_id) = self.review_id {
            cx.emit(UiMsg::DeleteNote(review_id, Arc::from(thread_id), note_id));
        }
        // its button goes away, and the focus with it
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn comment_on_mr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(None, blank(Anchor::General), Place::Overview, window, cx);
    }

    pub(crate) fn resolve(&mut self, thread_id: &str, on: bool, cx: &mut Context<Self>) {
        // a thread that gets resolved is one row again
        if on {
            self.opened.remove(thread_id);
        }
        if let Some(review_id) = self.review_id {
            cx.emit(UiMsg::Resolve(review_id, Arc::from(thread_id), on));
        }
        cx.notify();
    }

    pub fn comment(&mut self, suggest: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.on_overview() {
            cx.emit(PaneEvent::Say("No line to comment on"));
            return;
        }
        if !self.ready {
            return;
        }
        let range = match (self.selected_range(cx), self.cursor.clone()) {
            (Some(range), _) => range,
            (None, Some(Cursor::Line(position)))
                if !self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                line_range(&position)
            }
            (None, Some(cursor)) => {
                if suggest {
                    cx.emit(PaneEvent::Say("Suggestions go on new or unchanged lines"));
                } else {
                    let path = cursor.path().clone();
                    self.diff
                        .update(cx, |diff, cx| diff.scroll_to_file(&path, cx));
                    self.comment_file(&path, window, cx);
                }
                return;
            }
            (None, None) => {
                cx.emit(PaneEvent::Say("No line to comment on"));
                return;
            }
        };

        let end = DiffLinePosition::new(range.path().clone(), range.end_side(), range.end());
        if let Some(target) = self.locate(&end, cx) {
            self.reveal(target, false, cx);
        }
        self.comment_on(&range, suggest, window, cx);
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.composer {
            // a composer of the other view isn't drawn, and keys would go nowhere
            Some(composer) if self.writing && self.composer_drawn() => {
                composer.text.read(cx).focus_handle(cx).focus(window, cx);
            }
            _ => self.diff.read(cx).focus_handle(cx).focus(window, cx),
        }
    }

    pub fn focus_away(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // the Overview's list keeps a focused row drawn by itself
        let away = self.writing && self.composer_drawn() && !self.on_overview();
        if away {
            self.away.focus(window, cx);
        }
        away
    }

    pub fn move_thread(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        // from the Overview the walk starts at either end
        let cursor = self.cursor.clone().filter(|_| !self.on_overview());
        let from = cursor.map(|cursor| self.place(&cursor, cx));
        let mut drawn = self
            .drafts
            .iter()
            .map(|draft| (draft.order, &draft.place))
            .chain(
                self.threads
                    .iter()
                    .filter(|item| {
                        item.thread.is_open()
                            || self
                                .drafts
                                .iter()
                                .any(|draft| in_thread(&item.thread, &draft.draft.anchor))
                    })
                    .map(|item| (item.order, &item.place)),
            )
            // a reply goes with its thread
            .filter(|(_, place)| matches!(place, Place::Line(_) | Place::File(_)))
            .collect::<Vec<_>>();
        drawn.sort_by_key(|&(order, _)| order);
        let target = if forward {
            drawn
                .iter()
                .find(|&&(order, _)| from.is_none_or(|from| order > from))
                .or_else(|| drawn.first())
        } else {
            drawn
                .iter()
                .rfind(|&&(order, _)| from.is_none_or(|from| order < from))
                .or_else(|| drawn.last())
        };

        match target.map(|&(_, place)| place.clone()) {
            Some(place) => self.scroll_to(&place, cx),
            None => cx.emit(PaneEvent::Say("No comments in this diff")),
        }
    }

    pub fn go_to_draft(&mut self, draft_id: DraftId, cx: &mut Context<Self>) {
        let row = self
            .overview_items
            .iter()
            .position(|item| *item == OverviewItem::Draft(draft_id));
        if let Some(row) = row {
            self.show_overview(cx);
            self.scroll_to_row(row);
        } else if let Some(place) = self.placed(draft_id).map(|placed| placed.place.clone()) {
            self.scroll_to(&place, cx);
        }
    }

    pub(crate) fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // an edit has no review to wait in
        if matches!(self.blocks().buttons(), ComposerButtons::Edit) {
            return self.comment_now(window, cx);
        }
        if let Some(message) = self.take_comment(cx) {
            cx.emit(message);
        }
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn cancel_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(message) = self.take_comment(cx) {
            cx.emit(PaneEvent::Discarded("Comment discarded", message));
        }
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn edit_draft(
        &mut self,
        draft_id: DraftId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(placed) = self.placed(draft_id).cloned() {
            self.open(Some(draft_id), placed.draft, placed.place, window, cx);
        }
    }

    pub(crate) fn delete_draft(
        &mut self,
        draft_id: DraftId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(review_id), Some(placed)) = (self.review_id, self.placed(draft_id)) else {
            return;
        };
        let undo = placed.draft.clone();

        cx.emit(UiMsg::DeleteDraft(review_id, draft_id));
        cx.emit(PaneEvent::Discarded(
            "Draft deleted",
            UiMsg::RestoreDraft(review_id, undo),
        ));
        self.diff.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn posting(&self, draft: &Draft) -> bool {
        posting(&self.posts, draft)
    }

    fn placed(&self, draft_id: DraftId) -> Option<&PlacedDraft> {
        self.drafts
            .iter()
            .find(|placed| placed.draft.draft_id == draft_id)
    }

    fn comment_on(
        &mut self,
        range: &DiffLineRange,
        suggest: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // the screen still has the old diff, `self.files` already has the new lines
        if self.parsing {
            cx.emit(PaneEvent::Say("Wait for git to finish"));
            return;
        }
        let Some(&ix) = self.paths.get(range.path()) else {
            return;
        };
        let lines = self.hunk_lines(range.path());
        let patch = &self.files[ix].patch;
        let picked = if suggest {
            pick_new(&lines, patch, range)
        } else {
            pick(&lines, patch, range)
        };
        let Some(picked) = picked else {
            cx.emit(PaneEvent::Say(
                if suggest && pick(&lines, patch, range).is_some() {
                    "Suggestions go on new or unchanged lines"
                } else {
                    "Comments go on changed lines and the 3 lines around them"
                },
            ));
            return;
        };

        let block = suggest.then(|| suggestion(&picked.quote));
        let draft = Draft {
            quote: picked.quote.into(),
            at: self.review.as_deref().and_then(Review::shown_version),
            ..blank(picked.anchor)
        };
        self.open(None, draft, Place::Line(picked.end), window, cx);

        if let (Some(block), Some(composer)) = (block, &self.composer) {
            composer.text.update(cx, |text, cx| {
                let end = text.value().len();
                text.set_selected_range(end..end, cx);
                let gap = if end == 0 { "" } else { "\n\n" };
                text.insert(format!("{gap}{block}"), window, cx);
            });
        }
    }

    fn comment_file(&mut self, path: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&ix) = self.paths.get(path) else {
            return;
        };
        let draft = Draft {
            at: self.review.as_deref().and_then(Review::shown_version),
            ..blank(Anchor::File {
                path: self.files[ix].new_path.clone(),
            })
        };
        self.open(None, draft, Place::File(path.clone()), window, cx);
    }

    // `draft.body` is the text the composer starts with
    fn open(
        &mut self,
        draft_id: Option<DraftId>,
        draft: Draft,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review_id) = self.review_id.filter(|_| self.stored == Stored::Loaded) else {
            return;
        };
        if let Some(composer) = &self.composer
            && composer.anchor == draft.anchor
            && composer.quote == draft.quote
            // a field opens a new comment, not the draft being edited
            && (composer.draft_id == draft_id || (draft_id.is_none() && !is_field(&draft.anchor)))
        {
            composer.scroll_in.set(true);
            composer.text.read(cx).focus_handle(cx).focus(window, cx);
            self.writing = true;
            cx.notify();
            return;
        }
        if let Some(message) = self.take_comment(cx) {
            cx.emit(message);
        }

        self.put(review_id, draft_id, draft, place, window, cx);
        if let Some(composer) = &self.composer {
            composer.text.read(cx).focus_handle(cx).focus(window, cx);
        }
        // `on_focus` alone misses this: its subscription starts after this update
        self.writing = true;
        self.register_rows(cx);
    }

    fn put(
        &mut self,
        review_id: ReviewId,
        draft_id: Option<DraftId>,
        draft: Draft,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = SharedString::from(&draft.body);
        // an edit, and the text of a failed post, never send on `Enter`
        let field = draft_id.is_none() && is_field(&draft.anchor);
        let placeholder = match &draft.anchor {
            Anchor::General => "Comment",
            _ => "Reply",
        };
        let text = cx.new(|cx| {
            let text = TextareaState::new(window, cx);
            let text = if field {
                text.auto_grow(FIELD_MIN_ROWS, COMPOSER_MAX_ROWS)
                    .submit_on_enter(true)
                    .placeholder(placeholder)
            } else {
                text.auto_grow(COMPOSER_MIN_ROWS, COMPOSER_MAX_ROWS)
            };
            text.default_value(before.clone())
        });
        text.update(cx, |text, cx| {
            let end = text.value().len();
            text.set_selected_range(end..end, cx);
        });
        let scroll_in = Rc::new(Cell::new(true));
        let changed = scroll_in.clone();
        let handle = text.read(cx).focus_handle(cx);
        let subscriptions = vec![
            // the pane is cached, so typing is drawn only if the pane is told
            cx.observe(&text, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &text,
                window,
                move |pane, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => changed.set(true),
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    } if field => pane.comment_now(window, cx),
                    _ => {}
                },
            ),
            cx.on_focus(&handle, window, |pane, _, _| pane.writing = true),
        ];
        self.composer = Some(Composer {
            review_id,
            draft_id,
            field,
            anchor: draft.anchor,
            quote: draft.quote,
            at: draft.at,
            place,
            before,
            text,
            scroll_in,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn keep_composer(&mut self, version: Option<DiffRefs>, cx: &mut Context<Self>) {
        let Some(composer) = &self.composer else {
            return;
        };
        // an outdated draft is placed by another rule, so its edit asks with the draft itself
        let draft = match composer.draft_id.and_then(|draft_id| self.placed(draft_id)) {
            Some(placed) => placed.draft.clone(),
            None => Draft {
                quote: composer.quote.clone(),
                ..blank(composer.anchor.clone())
            },
        };
        let place = place_drafts(&self.files, &[draft])[0].place.clone();
        if place == composer.place {
            return;
        }
        let follows = place != Place::Gone && composer.at.is_some() && composer.at != version;
        let was_drawn = self.composer_drawn();
        if follows && let Some(composer) = &mut self.composer {
            composer.place = place;
            // an open box that isn't drawn loses the focus, and typed letters become shortcuts
            if self.composer_drawn() || !was_drawn {
                return;
            }
        }
        if let Some(message) = self.take_comment(cx) {
            cx.emit(message);
            cx.emit(PaneEvent::Say("Comment kept as a draft"));
        }
    }

    fn scroll_to(&mut self, place: &Place, cx: &mut Context<Self>) {
        let path = match place {
            Place::Line(position) => position.path(),
            Place::File(path) => path,
            Place::Thread(thread_id) => return self.go_to_thread(thread_id, cx),
            Place::Overview => return self.show_overview(cx),
            Place::Gone => return,
        };
        self.jump(path, cx);
        if !self.ready {
            return;
        }
        match place {
            Place::Line(position) => {
                self.move_to(position.clone(), true, cx);
                self.check = self.check.map(|_| Check::Comment);
            }
            _ => self.cursor = Some(Cursor::File(path.clone())),
        }
    }

    // `away` has the keys while the composer is scrolled out of the frame
    fn away_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = &self.composer else {
            return;
        };
        let text = composer.text.clone();
        let scroll_in = composer.scroll_in.clone();
        let place = composer.place.clone();

        let modifiers = event.keystroke.modifiers;
        if let Some(typed) = event.keystroke.key_char.clone()
            && !modifiers.control
            && !modifiers.platform
            && !typed.chars().any(char::is_control)
        {
            text.update(cx, |text, cx| text.insert(typed, window, cx));
        }
        self.scroll_to(&place, cx);
        scroll_in.set(true);
        text.read(cx).focus_handle(cx).focus(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn hunk_lines(&mut self, path: &SharedString) -> Arc<[NavLine]> {
        if let Some(lines) = self.hunks.get(path) {
            return lines.clone();
        }
        let lines: Arc<[NavLine]> = self
            .paths
            .get(path)
            .map(|&ix| nav_lines(path, &self.files[ix].patch, Some(HUNK_CONTEXT), 0))
            .unwrap_or_default()
            .into();
        self.hunks.insert(path.clone(), lines.clone());
        lines
    }

    fn hover(&mut self, position: Option<DiffLinePosition>, cx: &mut Context<Self>) {
        self.hovered = position;
        self.refresh_can_comment(cx);
    }

    // the kit offers "+" on every line, so its handler is set only while this is true
    fn refresh_can_comment(&mut self, cx: &mut Context<Self>) {
        let can = self.stored == Stored::Loaded
            && self
                .hovered
                .clone()
                .is_some_and(|at| can_comment(&self.hunk_lines(at.path()), &at));
        if can != self.can_comment {
            self.can_comment = can;
            cx.notify();
        }
    }

    fn pickable(&mut self, range: &DiffLineRange) -> (bool, bool) {
        let Some(&ix) = self
            .paths
            .get(range.path())
            .filter(|_| self.stored == Stored::Loaded)
        else {
            return (false, false);
        };
        let lines = self.hunk_lines(range.path());
        let patch = &self.files[ix].patch;
        (
            pick(&lines, patch, range).is_some(),
            pick_new(&lines, patch, range).is_some(),
        )
    }

    // the kit's line selection, else the lines of its text selection
    fn selected_range(&self, cx: &App) -> Option<DiffLineRange> {
        let diff = self.diff.read(cx);
        if let Some(range) = diff.selected_lines() {
            return Some(range);
        }
        let (from, to) = self.marked.as_ref()?;
        if diff.selected_text(cx).is_empty() {
            return None;
        }

        let from = if from.path() == to.path() { from } else { to };
        let range = DiffLineRange::new(to.path().clone(), from.side(), from.line(), to.line());
        Some(range.with_end_side(to.side()))
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.marked = None;
        self.diff
            .update(cx, |diff, cx| diff.set_selected_lines(None, cx));
    }

    fn press(&mut self, at: Point<Pixels>) {
        // the pinned header and the scrollbar leave the line under them hovered
        let on_header = at.y < self.drawn.top_header_bottom.get();
        let on_scrollbar = at.x >= self.drawn.right.get() - px(SCROLLBAR_WIDTH);
        let line = self.pointed.clone().filter(|_| !on_header && !on_scrollbar);
        self.pressing = line.map(|line| Press {
            at,
            from: line.clone(),
            to: line,
        });
    }

    fn release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(press) = self.pressing.take() else {
            return;
        };
        // a press on a header or a button leaves the text selection be
        let selects = self.hovered.is_some()
            || event.click_count > 1
            || (event.position - press.at).magnitude() > DRAG_THRESHOLD;
        if !selects {
            return;
        }

        let anchor = self.marked.take().filter(|_| event.modifiers.shift);
        let from = anchor.map_or(press.from, |(from, _)| from);
        self.marked = Some((from, press.to.clone()));

        let diff = self.diff.read(cx);
        // a double click or a drag outside the lines leaves `pointed` stale
        if diff.selected_lines().is_none()
            && (self.hovered.is_some() || !diff.selected_text(cx).is_empty())
        {
            self.set_cursor(press.to, cx);
        }
    }

    pub fn stop_writing(&mut self) {
        self.writing = false;
    }

    fn lines(&mut self, path: &SharedString, cx: &App) -> Arc<[NavLine]> {
        if let Some(lines) = self.nav.get(path) {
            return lines.clone();
        }
        let context = self.context_setting.map(usize::from);
        let min_collapsed = self.diff.read(cx).min_collapsed_lines();
        let lines: Arc<[NavLine]> = self
            .paths
            .get(path)
            .map(|&ix| nav_lines(path, &self.files[ix].patch, context, min_collapsed))
            .unwrap_or_default()
            .into();
        self.nav.insert(path.clone(), lines.clone());
        lines
    }

    // the selection's first line, when the selection holds `position`
    fn selection_start(
        &mut self,
        range: &DiffLineRange,
        position: &DiffLinePosition,
        cx: &App,
    ) -> Option<DiffLinePosition> {
        let one_side = range.side() == range.end_side();
        if position.path() != range.path() || (one_side && position.side() != range.side()) {
            return None;
        }
        let lines = self.lines(range.path(), cx);
        let index = |side, line| {
            line_of(
                &lines,
                &DiffLinePosition::new(range.path().clone(), side, line),
            )
        };
        let start = index(range.side(), range.start())?;
        let end = index(range.end_side(), range.end())?;
        let at = line_of(&lines, position)?;
        let first = start.min(end);
        (first..=start.max(end))
            .contains(&at)
            .then(|| lines[first].position.clone())
    }

    fn walkable(&self, cx: &App) -> Vec<SharedString> {
        let diff = self.diff.read(cx);
        let mut files = diff
            .files()
            .iter()
            .map(|file| file.path())
            .filter(|path| !diff.is_file_collapsed(path))
            .cloned()
            .collect::<Vec<_>>();
        files.dedup();
        files
    }

    fn change_files(&self, cx: &App) -> Vec<SharedString> {
        let mut files = self.walkable(cx);
        files.retain(|path| {
            self.paths
                .get(path)
                .is_none_or(|&ix| !self.files[ix].generated)
        });
        files
    }

    fn locate(&mut self, position: &DiffLinePosition, cx: &App) -> Option<(usize, usize)> {
        let file = self
            .walkable(cx)
            .iter()
            .position(|path| path == position.path())?;
        let line = line_of(&self.lines(position.path(), cx), position)?;
        Some((file, line))
    }

    fn place(&mut self, cursor: &Cursor, cx: &App) -> (usize, Option<usize>) {
        let line = match cursor {
            Cursor::Line(position) => self.locate(position, cx).map(|(_, line)| line),
            Cursor::File(_) => None,
        };
        (self.order(cursor.path()), line)
    }

    fn order(&self, path: &SharedString) -> usize {
        self.paths.get(path).copied().unwrap_or_default()
    }

    fn find(
        &mut self,
        files: &[SharedString],
        from: Option<(usize, Option<usize>)>,
        forward: bool,
        wanted: fn(&[NavLine], usize) -> bool,
        cx: &App,
    ) -> Option<DiffLinePosition> {
        let search = |path: &SharedString| {
            let order = self.order(path);
            if from.is_some_and(|(from, _)| if forward { order < from } else { order > from }) {
                return None;
            }
            let lines = self.lines(path, cx);
            let mut range = 0..lines.len();
            if let Some((_, line)) = from.filter(|&(from, _)| from == order) {
                if forward {
                    range.start = line.map_or(0, |line| line + 1);
                } else {
                    range.end = line.unwrap_or_default();
                }
            }
            let found = if forward {
                range.find(|&ix| wanted(&lines, ix))
            } else {
                range.rev().find(|&ix| wanted(&lines, ix))
            };
            found.map(|ix| lines[ix].position.clone())
        };

        if forward {
            files.iter().find_map(search)
        } else {
            files.iter().rev().find_map(search)
        }
    }

    fn file_cursor(&mut self, path: &SharedString, cx: &App) -> Cursor {
        let lines = self.lines(path, cx);
        (0..lines.len())
            .find(|&ix| is_stop(&lines, ix))
            .or_else(|| lines.iter().position(|line| line.shown))
            .map_or_else(
                || Cursor::File(path.clone()),
                |ix| Cursor::Line(lines[ix].position.clone()),
            )
    }

    fn first_stop(&mut self, cx: &App) -> Option<Cursor> {
        let files = self.change_files(cx);
        self.find(&files, None, true, is_stop, cx).map(Cursor::Line)
    }

    fn keep_cursor(&mut self, cx: &App) {
        let diff = self.diff.read(cx);
        let kept = match &self.cursor {
            Some(Cursor::Line(position)) => diff.has_line(position),
            Some(Cursor::File(path)) => diff.files().iter().any(|file| file.path() == path),
            None => false,
        };
        if kept {
            return;
        }

        let path = self.cursor.as_ref().map(Cursor::path);
        let path = path.filter(|&path| self.paths.contains_key(path)).cloned();
        self.cursor = match path {
            Some(path) => Some(self.file_cursor(&path, cx)),
            None => self.first_stop(cx),
        };
    }

    fn move_to(&mut self, position: DiffLinePosition, center: bool, cx: &mut Context<Self>) {
        self.leave_overview(cx);
        self.set_cursor(position.clone(), cx);
        self.clear_selection(cx);
        if let Some(target) = self.locate(&position, cx) {
            self.reveal(target, center, cx);
            self.check = Some(Check::Estimate);
        }
    }

    fn checked(&mut self, step: Check, in_view: bool, cx: &mut Context<Self>) {
        if self.check != Some(step) {
            return;
        }
        self.check = None;
        if in_view {
            return;
        }
        let Some(Cursor::Line(position)) = self.cursor.clone() else {
            return;
        };
        // `scroll_to_line` would reopen a collapsed file, which `locate` leaves out
        let Some(target) = self.locate(&position, cx) else {
            return;
        };

        self.jumped = true;
        match step {
            Check::Estimate => {
                self.reveal(target, true, cx);
                self.check = Some(Check::Centered);
            }
            Check::Centered | Check::Comment => self
                .diff
                .update(cx, |diff, cx| diff.scroll_to_line(position, cx)),
        }
    }

    // an estimate: folds the user opened are the kit's own
    fn reveal(&mut self, target: (usize, usize), center: bool, cx: &mut Context<Self>) {
        let files = self.walkable(cx);
        let target = self.row_of(&files, target, cx);
        let visible_rows = self.visible_rows.get();
        let usable = visible_rows
            .saturating_sub(HEADER_ROWS + MARGIN_ROWS)
            .max(1);
        let mut top = None;
        let mut above = if center { usable / 2 } else { usable - 1 };
        if visible_rows == 0 {
            above = 0;
        } else if !center {
            let position = self.top_line(None, cx);
            top = position
                .and_then(|position| self.locate(&position, cx))
                .map(|top| self.row_of(&files, top, cx));
            if top.is_some_and(|top| top > target) {
                above = 0;
            }
        }

        let pinned = self.top.as_ref().is_some_and(|top| top.pinned);
        let (mut file, mut line) = target;
        let mut lines = self.row_lines(&files[file], cx);
        let target_position = lines[line].position.clone();
        // the top line is under a pinned header, so the walk to it is that much longer
        let slack = if pinned { HEADER_ROWS } else { 0 };
        let mut landing = None;
        let mut rows = 0;
        let position = loop {
            // the top line may be in an opened fold, which the walk steps over
            if top.is_some_and(|top| top <= target && (file, line) <= top) {
                // a pinned header lies over the first rows
                if pinned && rows < HEADER_ROWS {
                    break target_position;
                }
                return;
            }
            let previous = lines[..line]
                .iter()
                .rposition(|line| line.shown)
                .map(|previous| (file, lines.clone(), previous))
                .or_else(|| {
                    (0..file).rev().find_map(|previous_file| {
                        let lines = self.row_lines(&files[previous_file], cx);
                        let previous = lines.iter().rposition(|line| line.shown)?;
                        Some((previous_file, lines, previous))
                    })
                });
            let Some((previous_file, previous_lines, previous)) = previous else {
                break landing.unwrap_or_else(|| lines[line].position.clone());
            };
            // the kit draws a collapsed file in between as a header of its own
            let headers = self
                .order(&files[file])
                .saturating_sub(self.order(&files[previous_file]));
            rows += 1 + usize::from(lines[line].gap_before) + HEADER_ROWS * headers;
            if rows > above {
                let landing = landing.get_or_insert_with(|| lines[line].position.clone());
                if rows > above + slack {
                    break landing.clone();
                }
            }
            (file, lines, line) = (previous_file, previous_lines, previous);
        };

        // a file's first line brings its header and hunk heading along
        let first = self
            .lines(position.path(), cx)
            .iter()
            .find(|line| line.shown)
            .is_some_and(|line| line.position == position);
        self.diff.update(cx, |diff, cx| {
            if first {
                diff.scroll_to_file(position.path(), cx);
            } else {
                diff.scroll_to_line(position, cx);
            }
        });
    }

    // the line that stands for the row `at` is drawn on
    fn row_of(&mut self, files: &[SharedString], at: (usize, usize), cx: &App) -> (usize, usize) {
        if self.mode() != DiffMode::Split {
            return at;
        }
        let (file, line) = at;
        (file, row_heads(&self.lines(&files[file], cx))[line])
    }

    // `lines` with one shown line for each row of the view
    fn row_lines(&mut self, path: &SharedString, cx: &App) -> Arc<[NavLine]> {
        let lines = self.lines(path, cx);
        if self.mode() != DiffMode::Split {
            return lines;
        }
        let heads = row_heads(&lines);
        lines
            .iter()
            .enumerate()
            .map(|(ix, line)| NavLine {
                shown: line.shown && heads[ix] == ix,
                ..line.clone()
            })
            .collect()
    }

    // `top_visible_line` answers for one side, and inside a changed run one side's answer is far off
    fn top_line(&mut self, path: Option<&SharedString>, cx: &App) -> Option<DiffLinePosition> {
        let diff = self.diff.read(cx);
        let [modified, original] = [DiffSide::Modified, DiffSide::Original].map(|side| {
            diff.top_visible_line(side)
                .filter(|line| path.is_none_or(|path| line.path() == path))
        });

        match (modified, original) {
            (Some(modified), Some(original)) => {
                // a file's place in the review, then the line in it
                let mut place = |position: &DiffLinePosition| {
                    let order = self.paths.get(position.path()).copied()?;
                    let line = line_of(&self.lines(position.path(), cx), position)?;
                    Some((order, line))
                };
                let (Some(modified_at), Some(original_at)) = (place(&modified), place(&original))
                else {
                    return Some(modified);
                };
                let ((_, first_line), first, later) = if modified_at <= original_at {
                    (modified_at, modified, original)
                } else {
                    (original_at, original, modified)
                };
                let run_goes_on = self
                    .lines(first.path(), cx)
                    .get(first_line + 1)
                    .is_some_and(|line| line.changed && line.position.side() == first.side());
                Some(if run_goes_on { first } else { later })
            }
            (modified, original) => modified.or(original),
        }
    }

    fn set_viewed(&mut self, path: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(review_id) = self.review_id {
            cx.emit(UiMsg::MarkViewed(review_id, Arc::from(path), on));
        }
        if on {
            self.set_collapsed(vec![SharedString::from(path)], true, cx);
        }
    }

    // the kit's `set_file_collapsed` emits no event, so the header click does the follow-up itself
    fn toggle_file(&mut self, path: &SharedString, cx: &mut Context<Self>) {
        let collapsed = self.diff.read(cx).is_file_collapsed(path);
        self.set_collapsed(vec![path.clone()], !collapsed, cx);
        if collapsed {
            self.file_expanded(path, cx);
        }
    }

    fn file_expanded(&mut self, path: &SharedString, cx: &mut Context<Self>) {
        if self.hide_viewed && self.viewed.contains(&**path) {
            self.set_collapsed(vec![path.clone()], true, cx);
            return;
        }
        let (Some(review_id), Some(file)) = (
            self.review_id,
            self.files
                .iter()
                .find(|file| file.new_path.as_ref() == path.as_ref()),
        ) else {
            return;
        };
        if !file.full_context {
            cx.emit(UiMsg::ExpandFile(review_id, file.new_path.clone()));
        }
    }

    fn set_collapsed(
        &mut self,
        mut paths: Vec<SharedString>,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) {
        let top = self.top.clone();
        self.diff.update(cx, |diff, cx| {
            paths.retain(|path| diff.is_file_collapsed(path) != collapsed);
            if paths.is_empty() {
                return;
            }
            diff.set_files_collapsed(paths, collapsed, cx);
            self.jumped |= collapsed;
            keep_header(diff, top, cx);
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
            } else if was && !now && !starts_collapsed(file, collapse_generated) {
                if let Some(review_id) = self.review_id
                    && !file.full_context
                {
                    cx.emit(UiMsg::ExpandFile(review_id, file.new_path.clone()));
                }
                expand.push(path);
            }
        }

        if !collapse.is_empty() {
            self.set_collapsed(collapse, true, cx);
        }
        if !expand.is_empty() {
            self.set_collapsed(expand, false, cx);
        }
    }

    fn read_top(&mut self, top: Top, cx: &mut Context<Self>) {
        let moved = self.top.as_ref().is_none_or(|old| old.path != top.path);
        let path = top.path.clone();
        self.top = Some(top);
        if self.jumped || !moved {
            return;
        }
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
            self.nav.clear();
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
            let top = self.top.clone();
            self.diff.update(cx, |diff, cx| {
                diff.set_mode(mode, cx);
                keep_header(diff, top, cx);
            });
            if self.drawn.bar_in_view.get() {
                self.check = Some(Check::Estimate);
            }
        }
        // the kit's notify after a resize is lost: gpui drops a notify made while drawing
        cx.notify();
    }

    fn watch_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._diff_subscriptions = vec![
            cx.subscribe_in(
                &self.diff,
                window,
                |pane, _, event: &DiffEvent, _, cx| match event {
                    DiffEvent::FileExpanded(path) => pane.file_expanded(path, cx),
                    // the kit re-anchors a collapse on a line, which puts a header at the top out of view
                    DiffEvent::FileCollapsed(_) => {
                        if let Some(top) = pane.top.as_ref().filter(|top| !top.pinned) {
                            pane.diff
                                .update(cx, |diff, cx| diff.scroll_to_file(&top.path, cx));
                        }
                    }
                    DiffEvent::Scrolled => {
                        pane.check = None;
                        pane.jumped = false;
                    }
                    DiffEvent::SelectionEnded(range) => {
                        let position = DiffLinePosition::new(
                            range.path().clone(),
                            range.end_side(),
                            range.end(),
                        );
                        pane.set_cursor(position, cx);
                    }
                    _ => {}
                },
            ),
            cx.observe(&self.diff, |_, _, cx| cx.notify()),
            cx.on_focus(
                &self.diff.read(cx).focus_handle(cx),
                window,
                |pane, _, _| pane.writing = false,
            ),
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
        let idle = window
            .focused(cx)
            .is_none_or(|focused| focused == self.workspace_focus);
        self.top = None;
        self.active = None;
        self.jumped = false;

        let collapsed = files
            .iter()
            .filter(|file| {
                starts_collapsed(file, collapse_generated) || self.viewed.contains(&file.new_path)
            })
            .map(|file| SharedString::from(file.new_path.to_string()))
            .collect();
        self.new_diff(parsed, collapsed, window, cx);

        if idle && !files.is_empty() {
            self.diff.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.keep_cursor(cx);
        if let Some(path) = self.cursor.as_ref().map(Cursor::path).cloned() {
            self.activate(path, cx);
        }
    }

    fn replace(
        &mut self,
        parsed: Vec<DiffFile>,
        collapse_generated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let top = self.top.clone();
        let anchor = top
            .as_ref()
            .filter(|top| top.pinned)
            .and_then(|top| self.top_line(Some(&top.path), cx));
        let old = self.diff.read(cx);
        let mut order = old
            .files()
            .iter()
            .map(|file| file.path().clone())
            .collect::<Vec<_>>();
        order.dedup();
        let before = order.iter().collect::<BTreeSet<_>>();
        // a file that comes back with a view switch collapses as on the first load
        let collapsed = self
            .files
            .iter()
            .map(|file| (SharedString::from(file.new_path.to_string()), file))
            .filter(|(path, file)| {
                if before.contains(path) {
                    old.is_file_collapsed(path)
                } else {
                    starts_collapsed(file, collapse_generated)
                        || self.viewed.contains(&file.new_path)
                }
            })
            .map(|(path, _)| path)
            .collect();
        // gpui drops the old diff only after this update, so both would be in memory
        self.diff.update(cx, |diff, cx| diff.set_files([], cx));
        self.new_diff(parsed, collapsed, window, cx);
        let gone = self.cursor.as_ref().map(Cursor::path);
        if let Some(gone) = gone.filter(|&path| !self.paths.contains_key(path)).cloned()
            && let Some(next) = self.successor(&order, &gone)
        {
            self.cursor = Some(self.file_cursor(&next, cx));
        }
        self.keep_cursor(cx);
        if let Some(active) = self.active.clone()
            && !self.paths.contains_key(&active)
            && let Some(next) = self.successor(&order, &active)
        {
            self.activate(next, cx);
        }

        let Some(path) = top.and_then(|top| self.successor(&order, &top.path)) else {
            return;
        };
        self.jumped = true;
        self.diff.update(cx, |diff, cx| {
            match anchor.filter(|anchor| diff.has_line(anchor)) {
                Some(anchor) => diff.scroll_to_line(anchor, cx),
                None => diff.scroll_to_file(&path, cx),
            }
        });
    }

    fn successor(&self, order: &[SharedString], path: &SharedString) -> Option<SharedString> {
        if self.paths.contains_key(path) {
            return Some(path.clone());
        }
        let at = order.iter().position(|old| old == path)?;
        order[at + 1..]
            .iter()
            .chain(order[..at].iter().rev())
            .find(|&old| self.paths.contains_key(old))
            .cloned()
    }

    // a reload needs a new state too: once painted, `scroll_to_line` lands a pinned header lower
    fn new_diff(
        &mut self,
        parsed: Vec<DiffFile>,
        collapsed: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check = None;
        let focused = self.diff.read(cx).focus_handle(cx).is_focused(window);
        let mode = self.mode();
        let context = self.context_setting.map(usize::from);
        self.diff = cx.new(|cx| {
            DiffState::new([], cx)
                .with_mode(mode)
                .with_context_lines(context)
                .with_inline_unit(Some(DiffInlineUnit::Word))
                .with_syntax_highlighter(highlighter(self.highlights.clone(), self.palette))
        });
        self.watch_diff(window, cx);

        let first = self.files.first();
        self.diff.update(cx, |diff, cx| {
            diff.set_files(parsed, cx);
            diff.set_files_collapsed(collapsed, true, cx);
            // the collapse re-anchors on a line, which can leave the first header above the view
            if let Some(file) = first {
                diff.scroll_to_file(&file.new_path, cx);
            }
        });

        if focused {
            self.diff.read(cx).focus_handle(cx).focus(window, cx);
        }
    }
}

impl Render for ReviewPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.on_overview() {
            return self.overview_view(cx);
        }
        let palette = *cx.global::<Palette>();
        let mono = cx.theme().mono_font_family.clone();
        let mode = self.mode();
        let pane = cx.entity().downgrade();
        let viewed = self.viewed.clone();
        let header_pane = pane.clone();
        let header_drawn = self.drawn.clone();
        let bar_drawn = self.drawn.clone();

        let count = |text: String, color| {
            div()
                .text_size(px(COUNT_TEXT_SIZE))
                .font_family(mono.clone())
                .text_color(color)
                .child(text.clone())
                .test_text(text)
        };
        let diff_focus = self.diff.read(cx).focus_handle(cx);
        let segment = |id: &'static str, label: &'static str, shows: DiffMode| {
            let pressed = mode == shows;
            let diff_focus = diff_focus.clone();
            segment_button(id, label, pressed, cx).on_click(move |_, window, cx| {
                diff_focus.focus(window, cx);
                if !pressed {
                    window.dispatch_action(Box::new(ToggleDiffMode), cx);
                }
            })
        };
        let unified = segment("unified", "Unified", DiffMode::Unified).tooltip(hint(
            "Unified",
            &ToggleDiffMode,
            cx,
        ));
        let split = segment("split", "Split", DiffMode::Split);
        let split = if self.asked == DiffMode::Split && mode == DiffMode::Unified {
            split.tooltip("Split needs a wider pane")
        } else {
            split.tooltip(hint("Split", &ToggleDiffMode, cx))
        };
        let toolbar = panel_head(cx)
            .pl(kit_rem(cx) * TOOLBAR_LEFT)
            .child(count(format!("+{}", self.totals.0), palette.add))
            .child(count(format!("−{}", self.totals.1), palette.error))
            .child(div().flex_1())
            .child(segment_group("diff-mode", vec![unified, split], cx));

        let hover_pane = pane.clone();
        let add_pane = self.can_comment.then(|| pane.clone());
        let editing = self
            .composer
            .as_ref()
            .and_then(|composer| composer.draft_id);
        let annotations = self
            .threads
            .iter()
            .filter_map(|item| annotation(thread_key(item), &item.place))
            .chain(
                self.drafts
                    .iter()
                    .filter(|placed| editing != Some(placed.draft.draft_id))
                    .filter_map(|placed| {
                        annotation(("draft", placed.draft.draft_id.0), &placed.place)
                    }),
            )
            .chain(
                self.composer
                    .as_ref()
                    .and_then(|composer| annotation("composer", &composer.place)),
            )
            .collect::<Vec<_>>();
        let block_pane = pane.clone();
        let threads = self.threads.clone();
        let blocks = self.blocks();
        let away = self.composer.as_ref().map(|composer| {
            div()
                .absolute()
                .size_0()
                // "Input" keeps the bindings for outside inputs away from typed characters
                .key_context(if composer.field {
                    "Reply Input"
                } else {
                    "Composer Input"
                })
                .track_focus(&self.away)
                .on_key_down(cx.listener(Self::away_key))
        });
        let menu_pane = pane.clone();
        let press_pane = pane.clone();
        let release_pane = pane.clone();
        let release_out_pane = pane.clone();
        let click_pane = pane.clone();
        let cursor = match &self.cursor {
            Some(Cursor::Line(position)) => Some(position.clone()),
            _ => None,
        };
        let decoration = cursor.as_ref().map(|position| {
            let line = position.line();
            DiffDecoration::new(DiffLineRange::new(
                position.path().clone(),
                position.side(),
                line,
                line,
            ))
            .with_background(palette.cursor)
        });
        let file_cursor = match &self.cursor {
            Some(Cursor::File(path)) => Some(path.clone()),
            Some(Cursor::Line(position))
                if self.diff.read(cx).is_file_collapsed(position.path()) =>
            {
                Some(position.path().clone())
            }
            _ => None,
        };
        // the marker lane is part of the kit's layout: without a marker every row is laid out again
        let marker_at = cursor.unwrap_or_else(|| DiffLinePosition::new("", DiffSide::Modified, 1));
        let diff = Diff::new(&self.diff)
            .bg(palette.editor)
            .border_0()
            .render_header(move |file, _, cx| {
                let is_viewed = viewed.contains(&**file.path());
                let on_file = file_cursor.as_ref() == Some(file.path());
                let drawn = header_drawn.clone();
                header(
                    file,
                    is_viewed,
                    on_file,
                    palette,
                    header_pane.clone(),
                    drawn,
                    cx,
                )
            })
            .on_line_hover(move |position, _, cx| {
                let Some(position) = position.cloned() else {
                    hover_pane.update(cx, |pane, cx| pane.hover(None, cx)).ok();
                    return;
                };
                // at once for the menu of a right click, and again after the old line's `None`,
                // which on a move down comes later
                hover_pane
                    .update(cx, |pane, _| {
                        pane.hovered = Some(position.clone());
                        pane.pointed = Some(position.clone());
                        if let Some(press) = &mut pane.pressing {
                            press.to = position.clone();
                        }
                    })
                    .ok();
                let pane = hover_pane.clone();
                cx.defer(move |cx| {
                    pane.update(cx, |pane, cx| pane.hover(Some(position), cx))
                        .ok();
                });
            })
            .when_some(add_pane, |diff, add_pane| {
                diff.on_add_annotation(move |range, window, cx| {
                    add_pane
                        .update(cx, |pane, cx| pane.comment_on(range, false, window, cx))
                        .ok();
                })
            })
            .annotations(annotations)
            .render_annotation(move |annotation, _, cx| {
                if let Some(editing) = &blocks.editing
                    && *annotation.id() == ElementId::from("composer")
                {
                    let scroll_in = editing.scroll_in.clone();
                    let pane = block_pane.clone();
                    return composer_block(&editing.text, scroll_in, blocks.buttons(), pane, cx);
                }
                if let Some(item) = threads
                    .iter()
                    .find(|item| *annotation.id() == ElementId::from(thread_key(item)))
                {
                    let lost = match &item.thread.spot {
                        Spot::Diff(anchor) => lost_line(anchor, &item.place),
                        _ => None,
                    };
                    let look = blocks.look(item, lost);
                    return thread_block(item, &look, block_pane.clone(), cx);
                }
                blocks
                    .drafts
                    .iter()
                    .find(|placed| {
                        *annotation.id() == ElementId::from(("draft", placed.draft.draft_id.0))
                    })
                    .map_or_else(
                        || div().into_any_element(),
                        |placed| {
                            let posting = blocks.posting(&placed.draft);
                            draft_block(placed, posting, block_pane.clone(), cx)
                        },
                    )
            })
            .decorations(decoration)
            .gutter_markers([DiffGutterMarker::new("cursor", marker_at)])
            .render_gutter_marker(move |_, _, _| {
                let drawn = bar_drawn.clone();
                let record = canvas(
                    move |bounds, _, _| drawn.bar.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .size_full();
                h_flex().size_full().child(
                    cursor_bar(palette)
                        .h_full()
                        .child(record)
                        .id("cursor-bar")
                        .test_support(),
                )
            })
            .on_line_click(move |position, _, _, cx| {
                click_pane
                    .update(cx, |pane, cx| pane.set_cursor(position.clone(), cx))
                    .ok();
            });

        let width = self.width.clone();
        let diff_id = self.diff.entity_id();
        let drawn = self.drawn.clone();
        let recorded = self.top.clone();
        let check = self.check.map(|step| (step, self.cursor.clone()));
        let visible_rows = self.visible_rows.clone();
        let measure = canvas(
            move |bounds, window, cx| {
                let row_height = code_size(cx) * ROW_HEIGHT_RATIO;
                visible_rows.set((bounds.size.height / row_height).floor() as usize);
                let resized = width.replace(bounds.size.width) != bounds.size.width;
                // a new diff learns the pane's width while it is painted, so it is laid out twice
                if drawn.diff.replace(Some(diff_id)) != Some(diff_id) || resized {
                    let pane = pane.clone();
                    window.defer(cx, move |_, cx| {
                        pane.update(cx, |pane, cx| pane.apply_mode(cx)).ok();
                    });
                }
                // prepainted after the diff, so `drawn` holds this frame's header and bar
                let header_bottom = drawn.header_bottom.take();
                drawn.top_header_bottom.set(header_bottom);
                drawn.right.set(bounds.right());
                let bar = drawn.bar.take();
                let in_view = bar.is_some_and(|bar| {
                    bar.top() >= header_bottom - px(EDGE_SLACK)
                        && bar.bottom() <= bounds.bottom() + px(EDGE_SLACK)
                });
                drawn.bar_in_view.set(in_view);
                if let Some(top) = drawn.top.take()
                    && recorded.as_ref() != Some(&top)
                {
                    let pane = pane.clone();
                    window.defer(cx, move |_, cx| {
                        pane.update(cx, |pane, cx| pane.read_top(top, cx)).ok();
                    });
                }
                if let Some((step, cursor)) = check {
                    let lowest = bounds.top() + bounds.size.height * COMMENT_LINE_LIMIT;
                    let in_view = in_view
                        && (step != Check::Comment
                            || bar.is_some_and(|bar| bar.bottom() <= lowest));
                    let pane = pane.clone();
                    window.defer(cx, move |_, cx| {
                        pane.update(cx, |pane, cx| {
                            // a key may have moved the cursor since this frame was drawn
                            if pane.cursor == cursor {
                                pane.checked(step, in_view, cx);
                            }
                        })
                        .ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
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
            .mt(px(-LINE_WIDTH))
            .child(rem_scope(kit_rem(cx), diff))
            .child(measure)
            .children(away)
            // the toolbar's line, drawn over the diff so a pinned header's top border can't double it
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(LINE_WIDTH))
                    .bg(palette.line),
            )
            .capture_any_mouse_down(move |event, window, cx| {
                let right = event.button == MouseButton::Right;
                press_pane
                    .update(cx, |pane, _| {
                        pane.check = None;
                        pane.jumped = false;
                        if right {
                            pane.hovered = None;
                        }
                        if event.button == MouseButton::Left {
                            pane.press(event.position);
                        }
                    })
                    .ok();
                if !right {
                    return;
                }
                let (at, modifiers) = (event.position, event.modifiers);
                // after a key gpui reports no hover until the mouse moves, so it leaves and returns
                window.defer(cx, move |window, cx| {
                    let outside = point(px(OUTSIDE_WINDOW), px(OUTSIDE_WINDOW));
                    for position in [outside, at] {
                        let moved = MouseMoveEvent {
                            position,
                            pressed_button: None,
                            modifiers,
                        };
                        window.dispatch_event(moved.to_platform_input(), cx);
                    }
                });
            })
            .capture_any_mouse_up(move |event, _, cx| {
                if event.button == MouseButton::Left {
                    release_pane
                        .update(cx, |pane, cx| pane.release(event, cx))
                        .ok();
                }
            })
            .on_mouse_up_out(MouseButton::Left, move |event, _, cx| {
                release_out_pane
                    .update(cx, |pane, cx| pane.release(event, cx))
                    .ok();
            })
            .test_support()
            .context_menu(move |popup, window, cx| {
                let line = menu_pane
                    .update(cx, |pane, cx| {
                        if !window.last_input_was_keyboard() {
                            return pane.hovered.clone();
                        }
                        pane.cursor_line(cx)
                    })
                    .ok()
                    .flatten();
                let lines = state.read(cx).selected_lines();
                let selected = menu_pane
                    .update(cx, |pane, cx| pane.selected_range(cx))
                    .ok()
                    .flatten();
                let first = line
                    .as_ref()
                    .zip(selected.as_ref())
                    .and_then(|(line, range)| {
                        menu_pane
                            .update(cx, |pane, cx| pane.selection_start(range, line, cx))
                            .ok()
                            .flatten()
                    });
                // read while the menu is built: the click on it clears the selection
                let range = match (&first, &selected) {
                    (Some(_), Some(selected)) => Some(selected.clone()),
                    _ => line.as_ref().map(line_range),
                };
                let (can_pick, can_suggest) = range
                    .as_ref()
                    .and_then(|range| menu_pane.update(cx, |pane, _| pane.pickable(range)).ok())
                    .unwrap_or_default();
                // the hunk of the line under the pointer, whatever else is selected
                let hunk = menu_pane
                    .update(cx, |pane, _| {
                        pane.working_tree.then(|| {
                            let change = line.as_ref().and_then(|line| pane.hunk_change(line));
                            (pane.part, pane.shown(), change)
                        })
                    })
                    .ok()
                    .flatten();
                let copied = state.update(cx, |diff, cx| {
                    if let Some(position) = line.as_ref()
                        && first.is_none()
                        && (lines.is_some() || diff.selected_text(cx).is_empty())
                    {
                        diff.set_selected_lines(Some(line_range(position)), cx);
                    }
                    diff.selected_text(cx)
                });
                let line = first.or(line);
                let popup = menu(popup).action_context(state.read(cx).focus_handle(cx));
                let disabled = copied.is_empty();
                // the click on the menu clears the diff's selection before an action could read it
                let copy = PopupMenuItem::element(move |_, cx| {
                    menu_row("Copy", key_text(&Copy, cx), disabled, cx)
                })
                .accessibility_label("Copy")
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                });
                let no_line = line.is_none();
                let open_pane = menu_pane.clone();
                let open = PopupMenuItem::element(move |_, cx| {
                    menu_row("Open in editor", key_text(&OpenInEditor, cx), no_line, cx)
                })
                .accessibility_label("Open in editor")
                .disabled(no_line)
                .on_click(move |_, _, cx| {
                    if let Some(position) = &line {
                        open_pane
                            .update(cx, |pane, cx| pane.open_line(position, cx))
                            .ok();
                    }
                });
                let comment_pane = menu_pane.clone();
                let comment_range = range.clone();
                let comment = PopupMenuItem::element(move |_, cx| {
                    menu_row("Comment", key_text(&Comment, cx), !can_pick, cx)
                })
                .accessibility_label("Comment")
                .disabled(!can_pick)
                .on_click(move |_, window, cx| {
                    if let Some(range) = &comment_range {
                        comment_pane
                            .update(cx, |pane, cx| pane.comment_on(range, false, window, cx))
                            .ok();
                    }
                });
                let suggest_pane = menu_pane.clone();
                let suggest = PopupMenuItem::element(move |_, cx| {
                    let key = key_text(&SuggestChange, cx);
                    menu_row("Suggest change", key, !can_suggest, cx)
                })
                .accessibility_label("Suggest change")
                .disabled(!can_suggest)
                .on_click(move |_, window, cx| {
                    if let Some(range) = &range {
                        suggest_pane
                            .update(cx, |pane, cx| pane.comment_on(range, true, window, cx))
                            .ok();
                    }
                });
                let stage_hunk = hunk.map(|(part, seen, change)| {
                    let label = if part == Part::Staged {
                        "Unstage hunk"
                    } else {
                        "Stage hunk"
                    };
                    let no_hunk = change.is_none();
                    let hunk_pane = menu_pane.clone();
                    PopupMenuItem::element(move |_, cx| {
                        menu_row(label, key_text(&StageHunk, cx), no_hunk, cx)
                    })
                    .accessibility_label(label)
                    .disabled(no_hunk)
                    .on_click(move |_, _, cx| {
                        if let Some(change) = &change {
                            hunk_pane
                                .update(cx, |_, cx| {
                                    cx.emit(PaneEvent::Change {
                                        change: change.clone(),
                                        seen,
                                        back: false,
                                    })
                                })
                                .ok();
                        }
                    })
                });
                let mut popup = popup.item(comment).item(suggest);
                if let Some(stage_hunk) = stage_hunk {
                    popup = popup.item(stage_hunk);
                }
                let popup = popup.separator().item(copy).item(open).separator();
                menu_entry(popup, whitespace_label, Box::new(ToggleWhitespace))
            });

        v_flex()
            .id("review-pane")
            .size_full()
            .on_action(cx.listener(|pane, _: &AddComment, window, cx| pane.add_comment(window, cx)))
            .on_action(
                cx.listener(|pane, _: &CancelComment, window, cx| pane.cancel_comment(window, cx)),
            )
            .on_action(cx.listener(|pane, _: &CommentNow, window, cx| pane.comment_now(window, cx)))
            .child(toolbar)
            .child(body)
            .test_support()
            .into_any_element()
    }
}

impl ReviewPane {
    fn overview_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = *cx.global::<Palette>();
        let rows = list(
            self.overview.clone(),
            cx.processor(|pane, ix, _, cx| pane.overview_row(ix, cx)),
        )
        .size_full();

        div()
            .id("review-pane")
            // only one of this and the diff is drawn, so they share the focus
            .key_context("Diff")
            .track_focus(&self.diff.read(cx).focus_handle(cx))
            // the kit's scroll actions are private; unhandled, their keys arrive here
            .on_key_down(cx.listener(Self::scroll_overview))
            .on_action(cx.listener(|pane, _: &AddComment, window, cx| pane.add_comment(window, cx)))
            .on_action(
                cx.listener(|pane, _: &CancelComment, window, cx| pane.cancel_comment(window, cx)),
            )
            .on_action(cx.listener(|pane, _: &CommentNow, window, cx| pane.comment_now(window, cx)))
            .relative()
            .size_full()
            .bg(palette.editor)
            .text_base()
            .text_color(palette.text)
            .line_height(relative(OVERVIEW_LINE_HEIGHT))
            .child(rows)
            .vertical_scrollbar(&self.overview)
            .test_support()
            .into_any_element()
    }

    fn scroll_overview(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typing = self
            .composer
            .as_ref()
            .is_some_and(|composer| composer.text.read(cx).focus_handle(cx).is_focused(window));
        if event.keystroke.modifiers.modified() || typing {
            return;
        }
        let line = window.rem_size() * OVERVIEW_LINE_SCROLL;
        let page = self.overview.viewport_bounds().size.height * OVERVIEW_PAGE_SCROLL;
        match event.keystroke.key.as_str() {
            "up" => self.overview.scroll_by(-line),
            "down" => self.overview.scroll_by(line),
            "pageup" => self.overview.scroll_by(-page),
            "pagedown" => self.overview.scroll_by(page),
            "home" => self.overview.scroll_to(ListOffset::default()),
            "end" => self.overview.scroll_to_end(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn overview_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let (Some(review), Some(item)) = (&self.review, self.overview_items.get(ix)) else {
            return div().into_any_element();
        };
        let palette = *cx.global::<Palette>();

        let blocks = self.blocks();

        let (top, content) = match item {
            OverviewItem::Head => (
                OVERVIEW_TOP,
                review.mr.as_deref().map(|mr| overview_head(mr, cx)),
            ),
            OverviewItem::Failed(error) => {
                let review_id = review.review_id;
                let retry = outline_button("retry-threads", "Retry", cx).on_click(cx.listener(
                    move |pane, _, window, cx| {
                        // the button goes away with the failure, and the focus with it
                        pane.diff.read(cx).focus_handle(cx).focus(window, cx);
                        cx.emit(UiMsg::LoadThreads(review_id));
                    },
                ));
                let failed = failed_state("Couldn't load the comments", display_text(error), cx)
                    .h_auto()
                    .max_w(px(CONTENT_MAX_WIDTH))
                    .child(retry);
                (OVERVIEW_GAP, Some(failed.into_any_element()))
            }
            &OverviewItem::Heading(text) => {
                let heading = div()
                    .text_size(px(HEADING_SIZE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text)
                    .test_text(text);
                (HEADING_GAP, Some(heading.into_any_element()))
            }
            OverviewItem::Thread(thread_id) => {
                let thread = self
                    .threads
                    .iter()
                    .find(|item| item.thread.thread_id == *thread_id);
                let block = thread.map(|item| {
                    let at = match &item.thread.spot {
                        Spot::General => None,
                        Spot::Diff(anchor) | Spot::Outdated(anchor) => {
                            Some(display_text(&location(anchor)))
                        }
                    };
                    let look = blocks.look(item, at);
                    let pane = cx.entity().downgrade();
                    overview_block(thread_block(item, &look, pane, cx), palette)
                });
                (OVERVIEW_GAP, block)
            }
            &OverviewItem::Draft(draft_id) => {
                let pane = cx.entity().downgrade();
                let editing = blocks
                    .editing
                    .as_ref()
                    .filter(|editing| editing.draft_id == Some(draft_id));
                let block = match editing {
                    Some(editing) => {
                        let scroll_in = editing.scroll_in.clone();
                        let composer =
                            composer_block(&editing.text, scroll_in, blocks.buttons(), pane, cx);
                        Some(overview_block(composer, palette))
                    }
                    None => self.placed(draft_id).map(|placed| {
                        let posting = blocks.posting(&placed.draft);
                        overview_block(draft_block(placed, posting, pane, cx), palette)
                    }),
                };
                (OVERVIEW_GAP, block)
            }
            OverviewItem::Field => {
                let name = match review.history {
                    Target::Mr {
                        forge: Forge::GitHub,
                        ..
                    } => "Comment on the pull request",
                    _ => "Comment on the merge request",
                };
                let editing = blocks.editing.as_ref().filter(|editing| {
                    editing.anchor == Anchor::General && editing.draft_id.is_none()
                });
                let field = match editing {
                    Some(editing) => {
                        let scroll_in = editing.scroll_in.clone();
                        if editing.field {
                            overview_field(open_field(&editing.text, scroll_in, name, cx))
                        } else {
                            let pane = cx.entity().downgrade();
                            let buttons = blocks.buttons();
                            let composer =
                                composer_block(&editing.text, scroll_in, buttons, pane, cx);
                            overview_block(composer, palette)
                        }
                    }
                    None => overview_field(
                        field_button("comment-field", "Comment", name, cx)
                            .on_click(
                                cx.listener(|pane, _, window, cx| pane.comment_on_mr(window, cx)),
                            )
                            .test_support()
                            .into_any_element(),
                    ),
                };
                (OVERVIEW_GAP, Some(field))
            }
        };

        div()
            .w_full()
            .pt(px(top))
            .pl(px(OVERVIEW_LEFT))
            .pr(px(OVERVIEW_RIGHT))
            .when(ix + 1 == self.overview_items.len(), |row| {
                row.pb(px(OVERVIEW_BOTTOM))
            })
            .children(content)
            .into_any_element()
    }
}

fn annotation(id: impl Into<ElementId>, place: &Place) -> Option<DiffAnnotation> {
    match place {
        Place::Line(position) => Some(DiffAnnotation::line(id, position.clone())),
        Place::File(path) => Some(DiffAnnotation::file(id, path.clone())),
        // drawn inside their thread, or on the Overview
        Place::Gone | Place::Thread(_) | Place::Overview => None,
    }
}

fn thread_key(item: &PlacedThread) -> (&'static str, u64) {
    ("thread", item.thread.notes[0].note_id)
}

fn is_field(anchor: &Anchor) -> bool {
    matches!(anchor, Anchor::Reply { .. } | Anchor::General)
}

fn blank(anchor: Anchor) -> Draft {
    Draft {
        draft_id: DraftId::default(),
        anchor,
        quote: Arc::from(""),
        body: Arc::from(""),
        sent: None,
        at: None,
        outdated: false,
    }
}

fn overview_block(content: AnyElement, palette: Palette) -> AnyElement {
    div()
        .max_w(px(CONTENT_MAX_WIDTH))
        // the block pulls itself out of the padding the diff gives an annotation
        .p(rems(KIT_PADDING))
        .border_t_1()
        .border_b_1()
        .border_color(palette.line)
        .child(content)
        .into_any_element()
}

fn overview_field(field: AnyElement) -> AnyElement {
    div()
        .max_w(px(CONTENT_MAX_WIDTH))
        .child(field)
        .into_any_element()
}

// `reset` would scroll to the top whenever a comment arrives
fn splice_items(list: &ListState, old: &[OverviewItem], new: &[OverviewItem]) {
    let front = old
        .iter()
        .zip(new)
        .take_while(|(old, new)| old == new)
        .count();
    let back = old[front..]
        .iter()
        .rev()
        .zip(new[front..].iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    list.splice(front..old.len() - back, new.len() - front - back);
}

fn line_range(position: &DiffLinePosition) -> DiffLineRange {
    DiffLineRange::new(
        position.path().clone(),
        position.side(),
        position.line(),
        position.line(),
    )
}

pub(crate) fn menu_row(
    label: &'static str,
    keys: Option<SharedString>,
    disabled: bool,
    cx: &App,
) -> Div {
    let row = if disabled {
        disabled_option_row(label, keys, cx)
    } else {
        option_row(label, keys, cx)
    };
    row.h(px(MENU_ROW_HEIGHT))
}

fn cursor_bar(palette: Palette) -> Div {
    div().w(px(CURSOR_BAR_WIDTH)).bg(palette.accent)
}

// the kit re-anchors on a line, which puts a header at the top out of view
fn keep_header(diff: &mut DiffState, top: Option<Top>, cx: &mut Context<DiffState>) {
    if let Some(top) = top
        && (!top.pinned || diff.is_file_collapsed(&top.path))
    {
        diff.scroll_to_file(&top.path, cx);
    }
}

fn header(
    file: &DiffFile,
    viewed: bool,
    on_file: bool,
    palette: Palette,
    pane: WeakEntity<ReviewPane>,
    drawn: Rc<Drawn>,
    cx: &App,
) -> AnyElement {
    let file_path = file.path().clone();
    let path: &str = &file_path;
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut dir = dir.to_string();
    let mut tip = path.to_string();
    if file.status() == DiffFileStatus::Renamed
        && let Some(original) = file.original_path()
    {
        dir = format!("{dir} ← {original}");
        tip = format!("{path} ← {original}");
    }
    let tip = display_text(&tip);
    let text_size = cx.theme().font_size;

    let (name, dir) = (display_text(name), display_text(&dir));

    let (icon, label) = if viewed {
        (IconName::Check, "Viewed")
    } else {
        (IconName::Eye, "Mark as viewed")
    };
    let top_path = file_path.clone();
    let at_top = canvas(
        move |bounds, window, cx| {
            let clip = window.content_mask().bounds;
            // the kit pads its header bar, and clips only the pinned copy to the bar
            let padding = kit_rem(cx) / 2.;
            if bounds.top() > clip.top() + padding {
                return;
            }
            let pinned_copy = clip.size.height <= bounds.size.height + padding * 2.;
            // the list draws a header row, before the pinned copy, only while part of it shows
            let row_shows = drawn.top.take()
                == Some(Top {
                    path: top_path.clone(),
                    pinned: false,
                });
            drawn.top.set(Some(Top {
                path: top_path,
                pinned: pinned_copy && !row_shows,
            }));
            // the kit's header bar ends half of `padding` below its content
            drawn.header_bottom.set(bounds.bottom() + padding / 2.);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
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
    .tooltip(hint(label, &MarkViewedAndNext, cx))
    .when(viewed, |button| button.text_color(palette.add))
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        toggle_pane
            .update(cx, |pane, cx| pane.set_viewed(&toggle_path, !viewed, cx))
            .ok();
    });

    let row_label = if viewed {
        "Mark as not viewed"
    } else {
        "Mark as viewed"
    };
    let click_pane = pane.clone();
    let click_path = file_path.clone();
    let row = h_flex()
        .id(SharedString::from(format!("header-{file_path}")))
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(HEADER_GAP))
        .child(
            div()
                .id("name-tip")
                .tooltip(text_tooltip(tip.clone()))
                .relative()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(text_size)
                        .text_color(palette.text)
                        .child(name.clone())
                        .test_text(name),
                )
                .when(on_file, |this| {
                    this.child(
                        cursor_bar(palette)
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(-(CURSOR_BAR_WIDTH + HEADER_BAR_GAP)))
                            .id("cursor-bar")
                            .test_support(),
                    )
                }),
        )
        // basis 0: the folder gets only the space the name leaves
        .child(
            div()
                .id("dir-tip")
                .tooltip(text_tooltip(tip))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text_size)
                .text_color(palette.faint)
                .child(dir.clone())
                .test_text(dir),
        )
        .child(toggle)
        .child(at_top)
        // the kit's pinned header lets a press through to the line numbers under it
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |event, window, cx| {
            // the pinned copy lies over its row, which would toggle the file back
            cx.stop_propagation();
            if let ClickEvent::Mouse(click) = event
                && (click.up.position - click.down.position).magnitude() > DRAG_THRESHOLD
            {
                return;
            }
            click_pane
                .update(cx, |pane, cx| {
                    pane.diff.read(cx).focus_handle(cx).focus(window, cx);
                    pane.toggle_file(&click_path, cx);
                })
                .ok();
        })
        .test_support()
        .context_menu(move |popup, _, cx| {
            let loaded = pane
                .read_with(cx, |pane, _| pane.stored == Stored::Loaded)
                .unwrap_or_default();
            let comment_pane = pane.clone();
            let comment_path = file_path.clone();
            let comment =
                PopupMenuItem::element(move |_, cx| menu_row("Comment on file", None, !loaded, cx))
                    .accessibility_label("Comment on file")
                    .disabled(!loaded)
                    .on_click(move |_, window, cx| {
                        comment_pane
                            .update(cx, |pane, cx| pane.comment_file(&comment_path, window, cx))
                            .ok();
                    });

            let mark_pane = pane.clone();
            let mark_path = file_path.clone();
            let mark = PopupMenuItem::element(move |_, cx| {
                option_row(row_label, key_text(&MarkViewedAndNext, cx), cx).h(px(MENU_ROW_HEIGHT))
            })
            .accessibility_label(row_label)
            .on_click(move |_, _, cx| {
                mark_pane
                    .update(cx, |pane, cx| pane.set_viewed(&mark_path, !viewed, cx))
                    .ok();
            });

            let open_pane = pane.clone();
            let open_path = file_path.clone();
            let open = PopupMenuItem::element(move |_, cx| {
                option_row("Open in editor", key_text(&OpenInEditor, cx), cx).h(px(MENU_ROW_HEIGHT))
            })
            .accessibility_label("Open in editor")
            .on_click(move |_, _, cx| {
                open_pane
                    .update(cx, |pane, cx| pane.open_file(&open_path, cx))
                    .ok();
            });

            let copy_pane = pane.clone();
            let copy_path = file_path.clone();
            let copy = PopupMenuItem::element(move |_, cx| {
                option_row("Copy path", None, cx).h(px(MENU_ROW_HEIGHT))
            })
            .accessibility_label("Copy path")
            .on_click(move |_, _, cx| {
                let text = display_text(&copy_path).to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                copy_pane
                    .update(cx, |_, cx| cx.emit(PaneEvent::Say("Path copied")))
                    .ok();
            });

            let part = pane
                .read_with(cx, |pane, _| {
                    pane.working_tree.then(|| (pane.part, pane.shown()))
                })
                .ok()
                .flatten();
            let stage = part.map(|(part, seen)| {
                let files = Files::One(Arc::from(&*file_path));
                let (label, change) = if part == Part::Staged {
                    ("Unstage file", Change::Unstage(files))
                } else {
                    ("Stage file", Change::Stage(files))
                };
                let stage_pane = pane.clone();
                PopupMenuItem::element(move |_, cx| {
                    option_row(label, key_text(&StageFile, cx), cx).h(px(MENU_ROW_HEIGHT))
                })
                .accessibility_label(label)
                .on_click(move |_, _, cx| {
                    stage_pane
                        .update(cx, |_, cx| {
                            cx.emit(PaneEvent::Change {
                                change: change.clone(),
                                seen,
                                back: false,
                            })
                        })
                        .ok();
                })
            });

            let mut popup = menu(popup).item(comment).item(mark);
            if let Some(stage) = stage {
                popup = popup.item(stage);
            }
            popup.separator().item(open).item(copy)
        });

    // the UI font's rem, for the context menu built in here
    rem_scope(text_size, row).into_any_element()
}

fn changes(lines: &[NavLine]) -> impl DoubleEndedIterator<Item = usize> {
    (0..lines.len()).filter(|&ix| is_stop(lines, ix))
}

// split view puts the nth added line of a changed run beside the nth removed one
fn row_heads(lines: &[NavLine]) -> Vec<usize> {
    let mut heads = Vec::with_capacity(lines.len());
    for run in lines.chunk_by(|a, b| {
        a.changed
            && b.changed
            && (a.position.side() == DiffSide::Original || b.position.side() == DiffSide::Modified)
    }) {
        let start = heads.len();
        let removed = run
            .iter()
            .take_while(|line| line.position.side() == DiffSide::Original)
            .count();
        heads.extend((0..run.len()).map(|ix| {
            let beside = (removed..2 * removed).contains(&ix);
            start + if beside { ix - removed } else { ix }
        }));
    }
    heads
}

// split mode puts an unchanged line's old number on its left cell
fn line_of(lines: &[NavLine], position: &DiffLinePosition) -> Option<usize> {
    lines
        .iter()
        .position(|line| line.position == *position)
        .or_else(|| {
            let old_line = (position.side() == DiffSide::Original).then(|| position.line())?;
            lines
                .iter()
                .position(|line| line.old_line == Some(old_line as u32))
        })
}

fn parse(files: &[Arc<FileDiff>]) -> Vec<DiffFile> {
    files
        .iter()
        .flat_map(
            |file| match DiffFile::parse_with(&file.patch, DiffParseOptions::new()) {
                Ok(parsed) if file.new_path.ends_with(".patch") => parsed
                    .into_iter()
                    .map(|file| file.with_language("diff"))
                    .collect(),
                Ok(parsed) => parsed,
                Err(error) => {
                    warn!(path = %file.new_path, error = %error, "patch parse failed");
                    Vec::new()
                }
            },
        )
        .collect()
}
