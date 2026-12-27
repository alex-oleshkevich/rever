use std::rc::Rc;

use gpui_kit::{App, Global, KeyBinding, KeyBindingContextPredicate, base::actions::Confirm};
use rever_core::Binding;
use tracing::{info, warn};

const DEFAULT_KEYMAP: [(&str, &str, &str); 36] = [
    ("Workspace", "secondary-b", "rever::ToggleSidebar"),
    ("Workspace", "secondary-r", "rever::ToggleAssistant"),
    ("Workspace", "ctrl-`", "rever::ToggleTerminal"),
    ("Workspace", "secondary-k z", "rever::ToggleZen"),
    (
        "Workspace",
        "secondary-shift-p",
        "rever::OpenCommandPalette",
    ),
    ("Workspace && !Input", "?", "rever::ShowKeyboardShortcuts"),
    ("Command", "escape", "rever::ClosePalette"),
    ("Workspace", "secondary-,", "rever::OpenSettings"),
    ("Settings", "escape", "rever::CloseSettings"),
    ("Diff || Tree", "u", "rever::ToggleDiffMode"),
    ("Workspace", "secondary-p", "rever::GoToFile"),
    ("Diff || Tree", "v", "rever::MarkViewedAndNext"),
    ("Workspace", "escape", "rever::CloseFile"),
    ("Diff || Tree", "j", "rever::NextLine"),
    ("Diff || Tree", "k", "rever::PreviousLine"),
    ("Diff || Tree", "n", "rever::NextChange"),
    ("Diff || Tree", "p", "rever::PreviousChange"),
    ("Diff || Tree", "]", "rever::NextFile"),
    ("Diff || Tree", "[", "rever::PreviousFile"),
    ("Diff || Tree", "secondary-o", "rever::OpenInEditor"),
    ("Workspace", "secondary-shift-e", "rever::FocusSidebar"),
    ("Workspace", "secondary-shift-r", "rever::RefreshReview"),
    ("History", "space", "rever::ToggleCommit"),
    ("Diff || Tree", "c", "rever::Comment"),
    ("Diff || Tree", "s", "rever::SuggestChange"),
    ("Diff || Tree", "shift-n", "rever::NextThread"),
    ("Diff || Tree", "shift-p", "rever::PreviousThread"),
    ("Composer", "secondary-enter", "rever::AddComment"),
    ("Reply", "secondary-enter", "rever::AddComment"),
    ("Composer", "secondary-shift-enter", "rever::CommentNow"),
    ("Composer || Reply", "escape", "rever::CancelComment"),
    ("Diff || Tree", "shift-a", "rever::StageFile"),
    ("(Diff || Tree) && !Input", "alt-y", "rever::StageHunk"),
    (
        "(Diff || Tree) && !Input",
        "alt-shift-y",
        "rever::StageHunkAndPrevious",
    ),
    ("Workspace", "secondary-k c", "rever::WriteCommit"),
    ("CommitBox", "secondary-enter", "rever::Commit"),
];

struct ComponentBindings(Vec<KeyBinding>);

impl Global for ComponentBindings {}

pub fn init(cx: &mut App) {
    if !cx.has_global::<ComponentBindings>() {
        let mut bindings = cx
            .key_bindings()
            .borrow()
            .bindings()
            .cloned()
            .collect::<Vec<_>>();
        // the kit's tree handles `Confirm` but binds no key to it
        bindings.push(KeyBinding::new(
            "enter",
            Confirm { secondary: false },
            Some("Tree"),
        ));
        cx.set_global(ComponentBindings(bindings));
    }
}

pub fn bind(user: &[Binding], single_key_shortcuts: bool, cx: &mut App) -> Option<String> {
    let mut bindings = cx
        .try_global::<ComponentBindings>()
        .map(|component| component.0.clone())
        .unwrap_or_default();
    let mut rejected = None;

    let defaults = DEFAULT_KEYMAP
        .iter()
        .map(|&(context, keystrokes, action)| (context, keystrokes, action, false));
    let user_entries = user.iter().map(|binding| {
        (
            binding.context.as_str(),
            binding.keystrokes.as_str(),
            binding.action.as_str(),
            true,
        )
    });

    for (context, keystrokes, action, from_user) in defaults.chain(user_entries) {
        match load(context, keystrokes, action, single_key_shortcuts, cx) {
            Ok(Some(binding)) => bindings.push(binding),
            Ok(None) => {}
            Err(text) => {
                warn!(error = ?text, "keymap entry rejected");
                if from_user && rejected.is_none() {
                    rejected = Some(text);
                }
            }
        }
    }

    info!(
        bindings = bindings.len(),
        single_key_shortcuts, "keymap bound"
    );
    cx.clear_key_bindings();
    cx.bind_keys(bindings);

    rejected
}

fn load(
    context: &str,
    keystrokes: &str,
    action: &str,
    single_key_shortcuts: bool,
    cx: &App,
) -> Result<Option<KeyBinding>, String> {
    let invalid_context = || format!("keymap.toml: invalid context \"{context}\"");
    let invalid_keystroke = || format!("keymap.toml: invalid keystroke \"{keystrokes}\"");

    let predicate = KeyBindingContextPredicate::parse(context).map_err(|_| invalid_context())?;
    let action = cx
        .build_action(action, None)
        .map_err(|_| format!("keymap.toml: unknown action \"{action}\""))?;
    let binding = KeyBinding::load(
        keystrokes,
        action.boxed_clone(),
        Some(Rc::new(predicate)),
        false,
        None,
        cx,
    )
    .map_err(|_| invalid_keystroke())?;

    if !is_single_key(&binding) {
        return Ok(Some(binding));
    }
    if !single_key_shortcuts {
        return Ok(None);
    }

    let outside_inputs = KeyBindingContextPredicate::parse(&format!("({context}) && !Input"))
        .map_err(|_| invalid_context())?;
    KeyBinding::load(
        keystrokes,
        action,
        Some(Rc::new(outside_inputs)),
        false,
        None,
        cx,
    )
    .map(Some)
    .map_err(|_| invalid_keystroke())
}

fn is_single_key(binding: &KeyBinding) -> bool {
    binding.keystrokes().first().is_some_and(|keystroke| {
        let modifiers = keystroke.modifiers();
        !(modifiers.control || modifiers.alt || modifiers.platform || modifiers.function)
            && keystroke.key().chars().count() == 1
    })
}
