use std::path::{Path, PathBuf};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, PathPromptOptions,
    SharedString, Styled, Subscription, TestSupportExt as _, Window,
    base::TestTextExt as _,
    component::{
        Disableable as _, IconName, h_flex,
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use rever_core::{Account, AccountCheck, AccountError, AccountInput, Page, Secret, State, UiMsg};
use rever_ui::{Palette, icon_button, outline_button, setting_row, text_button};
use tracing::warn;

use super::{CONTROLS_GAP, FIELD_HEIGHT, NO_MATCH_PADDING, RADIUS, SettingsView};
use crate::targets::display_text;

const FIELD_WIDTH: f32 = 240.;
const FIELD_PADDING_X: f32 = 9.;
const CA_MAX_WIDTH: f32 = 240.;
const HEADING_SIZE: f32 = 14.;
const HEADING_MARGIN_TOP: f32 = 28.;
const HEADING_MARGIN_BOTTOM: f32 = 4.;
const ERROR_SIZE: f32 = 12.;
const ERROR_MARGIN_TOP: f32 = 16.;
const CONNECT_PADDING_Y: f32 = 16.;

pub(super) struct AccountsForm {
    url: Entity<InputState>,
    token: Entity<InputState>,
    ca: Option<PathBuf>,
    row_focus: Vec<(FocusHandle, Subscription)>,
}

impl AccountsForm {
    pub(super) fn new(
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) -> (AccountsForm, Vec<Subscription>) {
        let url = cx.new(|cx| InputState::new(window, cx));
        let token = cx.new(|cx| InputState::new(window, cx).masked(true));
        let subscriptions = vec![
            cx.subscribe_in(&url, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    connect(this, false, cx);
                }
            }),
            cx.subscribe_in(
                &token,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => connect(this, false, cx),
                    _ => {}
                },
            ),
        ];
        let form = AccountsForm {
            url,
            token,
            ca: None,
            row_focus: Vec::new(),
        };
        (form, subscriptions)
    }

    fn child_focus(&self, child: usize) -> &FocusHandle {
        &self.row_focus[child - 1].0
    }
}

impl SettingsView {
    pub(super) fn account_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let palette = *cx.global::<Palette>();
        let running = self.state.account_check.is_running();
        let accounts = &self.state.settings.accounts;
        let error = match &self.state.account_check {
            AccountCheck::Failed(None, error) => Some(error),
            _ => None,
        };
        let keyring = matches!(error, Some(AccountError::Keyring(_)));
        let has_token = !self.accounts.token.read(cx).value().is_empty();
        let mut rows = Vec::new();

        if accounts.is_empty() {
            rows.push(
                div()
                    .id("no-accounts")
                    .test_support()
                    .flex_none()
                    .py(px(NO_MATCH_PADDING))
                    .text_color(palette.faint)
                    .child(div().child("No accounts").test_text("No accounts"))
                    .into_any_element(),
            );
        }

        for (index, account) in accounts.iter().enumerate() {
            let test_url = account.url.clone();
            let remove_url = account.url.clone();
            let controls = h_flex()
                .gap(px(CONTROLS_GAP))
                .child(
                    text_button("test", "Test", cx)
                        .disabled(running)
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.core.send(UiMsg::TestAccount(test_url.clone()))
                        })),
                )
                .child(
                    text_button("remove", "Remove", cx)
                        .disabled(running)
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.core.send(UiMsg::RemoveAccount(remove_url.clone()))
                        })),
                );
            let label = display_text(
                account
                    .url
                    .strip_prefix("https://")
                    .unwrap_or(account.url.as_str()),
            );
            rows.push(
                setting_row(
                    SharedString::from(format!("account-{index}")),
                    label,
                    account_line(account, &self.state.account_check),
                    controls,
                    cx,
                )
                .track_focus(self.accounts.child_focus(index + 1))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .into_any_element(),
            );
        }

        let first_field = accounts.len().max(1) + 2;
        rows.push(
            div()
                .flex_none()
                .mt(px(HEADING_MARGIN_TOP))
                .mb(px(HEADING_MARGIN_BOTTOM))
                .text_size(px(HEADING_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Add an account")
                .into_any_element(),
        );
        rows.push(
            setting_row(
                "account-url",
                "URL",
                "The address of your GitLab, like gitlab.com.",
                field(&self.accounts.url, "url", "URL", running, palette),
                cx,
            )
            .track_focus(self.accounts.child_focus(first_field))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .into_any_element(),
        );
        rows.push(
            setting_row(
                "account-token",
                "Token",
                "A personal access token with the scope api.",
                field(&self.accounts.token, "token", "Token", running, palette),
                cx,
            )
            .track_focus(self.accounts.child_focus(first_field + 1))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .into_any_element(),
        );

        let ca = self.accounts.ca.as_deref();
        let ca_label = match ca {
            Some(path) => display_text(&file_name(path)),
            None => "Choose…".into(),
        };
        let choose = outline_button("choose-ca", ca_label, cx)
            .max_w(px(CA_MAX_WIDTH))
            .disabled(running)
            .when_some(ca, |button, path| {
                button.tooltip(display_text(&path.to_string_lossy()))
            })
            .on_click(cx.listener(|_, _, _, cx| choose_ca(cx)));
        let clear = ca.map(|_| {
            icon_button("clear-ca", IconName::Close, false, cx)
                .tooltip("Remove the certificate")
                .accessibility_label("Remove the certificate")
                .disabled(running)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.accounts.ca = None;
                    cx.notify();
                }))
        });
        rows.push(
            setting_row(
                "account-ca",
                "CA certificate",
                "For a server whose certificate this computer doesn't trust.",
                h_flex().gap(px(CONTROLS_GAP)).child(choose).children(clear),
                cx,
            )
            .track_focus(self.accounts.child_focus(first_field + 2))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .into_any_element(),
        );

        if let Some(error) = error {
            let text = if keyring {
                format!(
                    "{}. The token can go in a file that only your user can read",
                    error.text()
                )
            } else {
                error.text().to_string()
            };
            let text = display_text(&text);
            rows.push(
                div()
                    .id("account-error")
                    .test_support()
                    .flex_none()
                    .mt(px(ERROR_MARGIN_TOP))
                    .child(
                        div()
                            .text_size(px(ERROR_SIZE))
                            .text_color(palette.error)
                            .child(text.clone())
                            .test_text(text),
                    )
                    .into_any_element(),
            );
        }

        let keep = (keyring && has_token).then(|| {
            outline_button("keep", "Keep in a file", cx).on_click(cx.listener(
                |this, _, window, cx| {
                    this.accounts.token.focus_handle(cx).focus(window, cx);
                    connect(this, true, cx);
                },
            ))
        });
        let connect_label = if matches!(self.state.account_check, AccountCheck::Connecting) {
            "Connecting…"
        } else {
            "Connect"
        };
        let connect_at = connect_child(accounts.len(), error.is_some());
        rows.push(
            h_flex()
                .id("account-connect")
                .test_support()
                .flex_none()
                .justify_end()
                .gap(px(CONTROLS_GAP))
                .py(px(CONNECT_PADDING_Y))
                .children(keep)
                .child(
                    outline_button("connect", connect_label, cx)
                        .disabled(running)
                        .on_click(cx.listener(|this, _, _, cx| connect(this, false, cx))),
                )
                .track_focus(self.accounts.child_focus(connect_at))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .into_any_element(),
        );

        rows
    }

    pub(super) fn accounts_changed(
        &mut self,
        old: &State,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needed = self.state.settings.accounts.len().max(1) + 6;
        while self.accounts.row_focus.len() < needed {
            let child = self.accounts.row_focus.len() + 1;
            let focus = cx.focus_handle();
            let subscription = cx.on_focus_in(&focus, window, move |_, window, cx| {
                // a click focuses the row too: scrolling then would lose the click
                if window.last_input_was_keyboard() {
                    cx.defer_in(window, move |this, _, cx| {
                        this.scroll.scroll_to_item(child);
                        cx.notify();
                    });
                }
            });
            self.accounts.row_focus.push((focus, subscription));
        }

        if old.account_check != self.state.account_check {
            let accounts = self.state.settings.accounts.len();
            let visible = self.page == Page::Accounts && !self.listed(cx).0;
            match &self.state.account_check {
                AccountCheck::Connected(..) => {
                    for input in [&self.accounts.url, &self.accounts.token] {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    self.accounts.ca = None;
                }
                AccountCheck::Connecting if visible => {
                    self.scroll.scroll_to_item(connect_child(accounts, false));
                }
                AccountCheck::Failed(None, _) if visible => {
                    self.scroll.scroll_to_item(connect_child(accounts, true));
                }
                _ => {}
            }
        }
        cx.notify();
    }
}

fn field(
    input: &Entity<InputState>,
    id: &'static str,
    label: &'static str,
    readonly: bool,
    palette: Palette,
) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(FIELD_WIDTH))
        .h(px(FIELD_HEIGHT))
        .child(Styled::h(
            Input::new(input)
                .id(id)
                .aria_label(label)
                .readonly(readonly)
                .px(px(FIELD_PADDING_X))
                .py_0()
                .text_base()
                .rounded(px(RADIUS))
                .bg(palette.editor),
            px(FIELD_HEIGHT),
        ))
}

fn connect_child(accounts: usize, error: bool) -> usize {
    accounts.max(1) + 5 + usize::from(error)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn account_line(account: &Account, check: &AccountCheck) -> SharedString {
    let url = &account.url;
    if let AccountCheck::Failed(Some(failed), error) = check
        && failed == url
    {
        return display_text(&format!("GitLab · {}", error.text()));
    }

    let mut head = String::from("GitLab");
    let mut state = None;
    match check {
        AccountCheck::Connected(checked, [major, minor, patch])
        | AccountCheck::Tested(checked, [major, minor, patch])
            if checked == url =>
        {
            head = format!("GitLab {major}.{minor}.{patch}");
            state = Some("Connected");
        }
        AccountCheck::Testing(checked) if checked == url => state = Some("Testing…"),
        AccountCheck::Removing(checked) if checked == url => state = Some("Removing…"),
        _ => {}
    }

    let mut parts = vec![head];
    parts.extend(
        account
            .ca
            .as_deref()
            .map(|ca| format!("CA {}", file_name(ca))),
    );
    parts.extend(state.map(String::from));
    display_text(&parts.join(" · "))
}

fn connect(view: &SettingsView, keep_in_file: bool, cx: &App) {
    if view.state.account_check.is_running() {
        return;
    }
    let account = Account {
        url: view.accounts.url.read(cx).value().to_string(),
        ca: view.accounts.ca.clone(),
    };
    let token = Secret::new(view.accounts.token.read(cx).value().to_string());
    view.core.send(UiMsg::ConnectAccount(AccountInput {
        account,
        token,
        keep_in_file,
    }));
}

fn choose_ca(cx: &mut Context<SettingsView>) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |this, cx| {
        let Ok(result) = paths.await else {
            return;
        };
        this.update(cx, |this, cx| match result {
            Ok(Some(paths)) => {
                this.accounts.ca = paths.into_iter().next();
                cx.notify();
            }
            Ok(None) => {}
            Err(error) => warn!(error = ?error, "file picker failed"),
        })
        .ok();
    })
    .detach();
}
