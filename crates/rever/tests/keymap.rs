use gpui_kit::component::menu::ShowContextMenu;
use gpui_kit::{Action, App, TestAppContext};
use rever::keymap::bind;
use rever::review_pane::{
    AddComment, CancelComment, Comment, CommentNow, NextChange, NextFile, NextLine, NextThread,
    OpenInEditor, PreviousChange, PreviousFile, PreviousLine, PreviousThread, StageHunk,
    StageHunkAndPrevious, SuggestChange,
};
use rever::settings::{CloseSettings, OpenSettings};
use rever::workspace::{
    CloseFile, ClosePalette, Commit, FocusSidebar, GoToFile, MarkViewedAndNext, OpenCommandPalette,
    RefreshReview, ShowKeyboardShortcuts, StageFile, ToggleAssistant, ToggleCommit, ToggleDiffMode,
    ToggleSidebar, ToggleTerminal, ToggleZen, WriteCommit, bind_keys,
};
use rever_core::Binding;
use rever_ui::key_text;

fn binding(context: &str, keystrokes: &str, action: &str) -> Binding {
    Binding {
        context: context.into(),
        keystrokes: keystrokes.into(),
        action: action.into(),
    }
}

fn bound(action: &dyn Action, cx: &App) -> usize {
    cx.key_bindings()
        .borrow()
        .bindings_for_action(action)
        .count()
}

fn text(action: &dyn Action, cx: &App) -> Option<String> {
    key_text(action, cx).map(|text| text.to_string())
}

fn start(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
    });
}

// GIVEN gpui_kit is initialized
// WHEN bind_keys is called
// THEN each of ToggleSidebar, ToggleAssistant, ToggleTerminal, ToggleZen, OpenCommandPalette,
// ShowKeyboardShortcuts and ClosePalette has a key binding
// Superseded 2026-12-23 (E11): THEN each of the 28 default rows has a key binding
// Superseded 2026-12-24 (E25b): THEN each of the 33 default rows has a key binding
// Superseded 2026-12-24 (E15, step 2): THEN each of the 34 default rows has a key binding
// Superseded 2026-12-25 (E16, step 2): THEN each of the 35 default rows has a key binding
// Superseded 2026-12-27 (E17, step 1): THEN each of the 36 default rows has a key binding
#[gpui_kit::test]
fn defaults_bind_cleanly(cx: &mut TestAppContext) {
    start(cx);

    let defaults: [&dyn Action; 36] = [
        &ToggleSidebar,
        &ToggleAssistant,
        &ToggleTerminal,
        &ToggleZen,
        &OpenCommandPalette,
        &ShowKeyboardShortcuts,
        &ClosePalette,
        &OpenSettings,
        &CloseSettings,
        &ToggleDiffMode,
        &GoToFile,
        &MarkViewedAndNext,
        &CloseFile,
        &NextLine,
        &PreviousLine,
        &NextChange,
        &PreviousChange,
        &NextFile,
        &PreviousFile,
        &OpenInEditor,
        &FocusSidebar,
        &ToggleCommit,
        &Comment,
        &SuggestChange,
        &NextThread,
        &PreviousThread,
        &AddComment,
        &CancelComment,
        &CommentNow,
        &StageFile,
        &StageHunk,
        &StageHunkAndPrevious,
        &WriteCommit,
        &Commit,
        &RefreshReview,
        &AddComment,
    ];

    cx.update(|cx| {
        assert!(defaults.iter().all(|action| bound(*action, cx) > 0));
        assert_eq!(bound(&AddComment, cx), 2);
    });
}

// AC 82
// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind(&[], false, cx) is called
// THEN Comment, SuggestChange, NextThread and PreviousThread have no key binding
// AND AddComment and CancelComment still have one
#[gpui_kit::test]
fn single_keys_off_drops_the_diff_comment_keys(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        bind(&[], false, cx);

        assert_eq!(bound(&Comment, cx), 0);
        assert_eq!(bound(&SuggestChange, cx), 0);
        assert_eq!(bound(&NextThread, cx), 0);
        assert_eq!(bound(&PreviousThread, cx), 0);
        assert!(bound(&AddComment, cx) > 0);
        assert!(bound(&CancelComment, cx) > 0);
    });
}

// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind(&[], true, cx) is called twice
// THEN the number of key bindings is the same after both calls
// AND gpui_kit's ShowContextMenu still has a binding
#[gpui_kit::test]
fn rebinding_keeps_component_keys(cx: &mut TestAppContext) {
    start(cx);

    let first = cx.update(|cx| {
        bind(&[], true, cx);
        cx.key_bindings().borrow().bindings().len()
    });
    let second = cx.update(|cx| {
        bind(&[], true, cx);
        cx.key_bindings().borrow().bindings().len()
    });

    assert_eq!(first, second);
    cx.update(|cx| assert!(bound(&ShowContextMenu, cx) > 0));
}

// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind is called with the user entry ("Workspace", "ctrl-alt-b", "rever::ToggleSidebar")
// THEN it returns None
// AND key_text(&ToggleSidebar) is Some("Ctrl-Alt-B")
// Superseded 2026-12-23 (E27, Changed): key_text(&ToggleSidebar) is Some("Ctrl+Alt+B")
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn user_binding_wins(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        let user = [binding("Workspace", "ctrl-alt-b", "rever::ToggleSidebar")];

        assert_eq!(bind(&user, true, cx), None);
        assert_eq!(text(&ToggleSidebar, cx), Some("Ctrl+Alt+B".into()));
    });
}

// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind is called with the user entry ("Workspace", "ctrl-`", "zed::NoAction")
// THEN key_text(&ToggleTerminal) is None
#[gpui_kit::test]
fn no_action_unbinds_a_default(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        let user = [binding("Workspace", "ctrl-`", "zed::NoAction")];

        bind(&user, true, cx);

        assert_eq!(text(&ToggleTerminal, cx), None);
    });
}

// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind(&[], false, cx) is called
// THEN key_text(&ShowKeyboardShortcuts) is None
// AND key_text(&ClosePalette) is Some("Esc")
// WHEN bind(&[], true, cx) is called
// THEN key_text(&ShowKeyboardShortcuts) is Some("?")
#[gpui_kit::test]
fn single_keys_off_drops_question_mark(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        bind(&[], false, cx);

        assert_eq!(text(&ShowKeyboardShortcuts, cx), None);
        assert_eq!(text(&ClosePalette, cx), Some("Esc".into()));

        bind(&[], true, cx);

        assert_eq!(text(&ShowKeyboardShortcuts, cx), Some("?".into()));
    });
}

// GIVEN gpui_kit is initialized and bind_keys has run
// AND the user entry ("Workspace", "t", "rever::ToggleTerminal")
// WHEN bind is called with it and single_key_shortcuts false
// THEN key_text(&ToggleTerminal) is Some("Ctrl-`")
// WHEN bind is called with it and single_key_shortcuts true
// THEN key_text(&ToggleTerminal) is Some("t")
// Superseded 2026-12-23 (E27, Changed): key_text(&ToggleTerminal) is Some("Ctrl+`") and then Some("T")
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn single_keys_off_drops_user_single_keys(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        let user = [binding("Workspace", "t", "rever::ToggleTerminal")];

        bind(&user, false, cx);

        assert_eq!(text(&ToggleTerminal, cx), Some("Ctrl+`".into()));

        bind(&user, true, cx);

        assert_eq!(text(&ToggleTerminal, cx), Some("T".into()));
    });
}

// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind is called with ("Workspace", "ctrl-alt-n", "rever::Nope")
// AND ("Workspace", "ctrl-alt-t", "rever::ToggleTerminal")
// THEN it returns Some("keymap.toml: unknown action \"rever::Nope\"")
// AND key_text(&ToggleTerminal) is Some("Ctrl-Alt-T")
// Superseded 2026-12-23 (E27, Changed): key_text(&ToggleTerminal) is Some("Ctrl+Alt+T")
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn unknown_action_is_reported_and_skipped(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        let user = [
            binding("Workspace", "ctrl-alt-n", "rever::Nope"),
            binding("Workspace", "ctrl-alt-t", "rever::ToggleTerminal"),
        ];

        let notice = bind(&user, true, cx);

        assert_eq!(
            notice,
            Some("keymap.toml: unknown action \"rever::Nope\"".into())
        );
        assert_eq!(text(&ToggleTerminal, cx), Some("Ctrl+Alt+T".into()));
    });
}

// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind is called with ("Workspace", "ctrl-b-c", "rever::ToggleTerminal")
// THEN it returns Some("keymap.toml: invalid keystroke \"ctrl-b-c\"")
#[gpui_kit::test]
fn invalid_keystroke_is_reported(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        let user = [binding("Workspace", "ctrl-b-c", "rever::ToggleTerminal")];

        assert_eq!(
            bind(&user, true, cx),
            Some("keymap.toml: invalid keystroke \"ctrl-b-c\"".into())
        );
    });
}

// GIVEN gpui_kit is initialized and bind_keys has run
// WHEN bind is called with ("Workspace &&", "ctrl-alt-t", "rever::ToggleTerminal")
// THEN it returns Some("keymap.toml: invalid context \"Workspace &&\"")
#[gpui_kit::test]
fn invalid_context_is_reported(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        let user = [binding(
            "Workspace &&",
            "ctrl-alt-t",
            "rever::ToggleTerminal",
        )];

        assert_eq!(
            bind(&user, true, cx),
            Some("keymap.toml: invalid context \"Workspace &&\"".into())
        );
    });
}

// AC 42
// GIVEN gpui_kit is initialized
// WHEN bind_keys is called
// THEN each of NextLine, PreviousLine, NextChange, PreviousChange, NextFile, PreviousFile and
//   OpenInEditor has a key binding
// AND key_text of NextFile is "]", of PreviousFile "[", of OpenInEditor "Ctrl-O" (Linux)
// Superseded 2026-12-23 (E27, Changed): key_text of OpenInEditor is "Ctrl+O" (Linux)
#[gpui_kit::test]
fn navigation_keys_are_bound(cx: &mut TestAppContext) {
    start(cx);

    cx.update(|cx| {
        assert!(bound(&NextLine, cx) > 0);
        assert!(bound(&PreviousLine, cx) > 0);
        assert!(bound(&NextChange, cx) > 0);
        assert!(bound(&PreviousChange, cx) > 0);
        assert!(bound(&NextFile, cx) > 0);
        assert!(bound(&PreviousFile, cx) > 0);
        assert!(bound(&OpenInEditor, cx) > 0);
        assert_eq!(text(&NextFile, cx), Some("]".to_string()));
        assert_eq!(text(&PreviousFile, cx), Some("[".to_string()));
        #[cfg(target_os = "linux")]
        assert_eq!(text(&OpenInEditor, cx), Some("Ctrl+O".to_string()));
    });
}

// AC 41
// GIVEN gpui_kit is initialized, bind_keys has run, and an empty window is open
// WHEN Kbd::binding_for_action is called in TOOLTIP_CONTEXT for ToggleSidebar, ToggleAssistant,
//   ToggleTerminal, CloseFile, ToggleDiffMode and MarkViewedAndNext
// THEN each gives Some
// WHEN the user entry ("Workspace", "x", "rever::ToggleDiffMode") is bound
// THEN each still gives Some
// AND key_text(&ToggleDiffMode) is Some("X")
// Superseded 2026-12-23 (rever-diw): the tooltips ask key_text, so each check does too
#[gpui_kit::test]
fn tooltip_keys_follow_the_user_bindings(cx: &mut TestAppContext) {
    start(cx);
    let tooltip_actions: [&dyn Action; 6] = [
        &ToggleSidebar,
        &ToggleAssistant,
        &ToggleTerminal,
        &CloseFile,
        &ToggleDiffMode,
        &MarkViewedAndNext,
    ];

    cx.update(|cx| assert!(tooltip_actions.iter().all(|a| text(*a, cx).is_some())));

    cx.update(|cx| {
        let user = [binding("Workspace", "x", "rever::ToggleDiffMode")];

        bind(&user, true, cx);

        assert_eq!(text(&ToggleDiffMode, cx), Some("X".into()));
    });
    cx.update(|cx| assert!(tooltip_actions.iter().all(|a| text(*a, cx).is_some())));
}
