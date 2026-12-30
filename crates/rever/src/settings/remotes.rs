use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    base::TestTextExt as _,
    component::{
        Disableable as _, h_flex,
        input::{InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use rever_core::{Page, Project, RemoteCheck, Source, State, UiMsg, Work};
use rever_ui::{Palette, outline_button, setting_frame, text_button};

use super::{
    CONNECT_PADDING_Y, CONTROLS_GAP, NO_MATCH_PADDING, RowFocus, SettingsView, field, form_error,
    form_heading, grow_focus,
};
use crate::targets::{display_text, text_tooltip};

const DETAIL_SIZE: f32 = 12.;
const SUGGESTION_MAX_WIDTH: f32 = 240.;

pub(super) struct RemotesForm {
    host: Entity<InputState>,
    folder: Entity<InputState>,
    // what Add sent: its failure stands under the form
    added: Option<Source>,
    row_focus: RowFocus,
}

impl RemotesForm {
    pub(super) fn new(
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) -> (RemotesForm, Vec<Subscription>) {
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("devbox or me@devbox:2222"));
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder("~/work/api"));
        let subscriptions = [&host, &folder]
            .map(|input| {
                cx.subscribe_in(
                    input,
                    window,
                    |this, _, event: &InputEvent, _, cx| match event {
                        InputEvent::Change => cx.notify(),
                        InputEvent::PressEnter { .. } => add(this, cx),
                        _ => {}
                    },
                )
            })
            .into_iter()
            .collect();
        let form = RemotesForm {
            host,
            folder,
            added: None,
            row_focus: Vec::new(),
        };
        (form, subscriptions)
    }

    // None: not yet a host and a folder that ssh can be given
    fn typed(&self, cx: &Context<SettingsView>) -> Option<Source> {
        let host = self.host.read(cx).value();
        let folder = self.folder.read(cx).value();
        let (host, folder) = (host.trim(), folder.trim());
        // a slash would move the rest of the host into the folder
        if host.contains('/') || folder.is_empty() {
            return None;
        }

        let path = if folder.starts_with(['/', '~']) {
            folder.to_string()
        } else {
            format!("~/{folder}")
        };
        let source = Source::Ssh {
            host: host.into(),
            path: path.into(),
        };
        Source::from_address(&source.address())
    }

    fn child_focus(&self, child: usize) -> &FocusHandle {
        &self.row_focus[child - 1].0
    }
}

fn server_projects(state: &State) -> impl Iterator<Item = (&Project, &str)> {
    state
        .projects
        .iter()
        .filter_map(|project| match &project.source {
            Source::Ssh { host, .. } => Some((project, &**host)),
            Source::Local { .. } => None,
        })
}

impl SettingsView {
    // the page's children before the form: its title, then a row per remote or the empty text
    fn remote_count(&self) -> usize {
        server_projects(&self.state).count().max(1)
    }

    fn under_form(&self, source: &Source) -> bool {
        self.remotes.added.as_ref() == Some(source)
            || !server_projects(&self.state).any(|(project, _)| project.source == *source)
    }

    fn form_failure(&self) -> Option<SharedString> {
        match &self.state.remote_check {
            RemoteCheck::Failed(source, error) if self.under_form(source) => {
                Some(display_text(error))
            }
            _ => None,
        }
    }

    pub(super) fn focus_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remotes.host.focus_handle(cx).focus(window, cx);
        let add = self.remote_count() + 4 + usize::from(self.form_failure().is_some());
        self.scroll.scroll_to_item(add);
    }

    pub(super) fn remote_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let palette = *cx.global::<Palette>();
        let check = &self.state.remote_check;
        let running = matches!(check, RemoteCheck::Testing { .. });
        let mut rows = Vec::new();

        for (index, (project, host)) in server_projects(&self.state).enumerate() {
            let project_id = project.project_id;
            let kept = if self.state.active_project_id == Some(project_id) {
                Some("Open another project first")
            } else if matches!(project.work, Work::Running { .. }) {
                Some("Git is still working there")
            } else {
                None
            };
            let folder = project
                .name
                .strip_prefix(&format!("{host}:"))
                .unwrap_or(&project.name);
            let state = match check {
                RemoteCheck::Testing { source, .. } if *source == project.source => {
                    Some("Testing…")
                }
                RemoteCheck::Tested(source) if *source == project.source => Some("Connected"),
                _ => None,
            };
            let failure = match check {
                RemoteCheck::Failed(source, error)
                    if *source == project.source && !self.under_form(source) =>
                {
                    Some(display_text(error))
                }
                _ => None,
            };

            let text = v_flex()
                .child(cut_text(
                    "remote-host",
                    display_text(host),
                    div().text_base(),
                ))
                .child(cut_text(
                    "remote-folder",
                    display_text(folder),
                    div().text_size(px(DETAIL_SIZE)).text_color(palette.muted),
                ));
            let source = project.source.clone();
            let controls = h_flex()
                .gap(px(CONTROLS_GAP))
                .children(state.map(|state| {
                    div()
                        .id("remote-state")
                        .test_support()
                        .text_size(px(DETAIL_SIZE))
                        .text_color(palette.muted)
                        .child(div().child(state).test_text(state))
                }))
                .child(
                    text_button("test", "Test", cx)
                        .disabled(running)
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.remotes.added = None;
                            this.core.send(UiMsg::TestRemote(source.clone()))
                        })),
                )
                .child(
                    text_button("remove", "Remove", cx)
                        .disabled(kept.is_some())
                        .when_some(kept, |button, why| button.tooltip(why))
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.core.send(UiMsg::RemoveRemote(project_id))
                        })),
                );
            let id = SharedString::from(format!("remote-{index}"));
            rows.push(
                v_flex()
                    .flex_none()
                    .child(setting_frame(id, text, controls, cx))
                    .children(failure.map(|text| {
                        let id = SharedString::from(format!("remote-failure-{index}"));
                        form_error(id, text, palette)
                    }))
                    .track_focus(self.remotes.child_focus(index + 1))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .into_any_element(),
            );
        }

        if rows.is_empty() {
            rows.push(
                div()
                    .id("no-remotes")
                    .test_support()
                    .flex_none()
                    .py(px(NO_MATCH_PADDING))
                    .text_color(palette.faint)
                    .child(div().child("No remotes yet").test_text("No remotes yet"))
                    .into_any_element(),
            );
        }

        let count = self.remote_count();
        rows.push(form_heading("Add a remote"));
        let fields = [
            ("remote-host", "host", "Host", &self.remotes.host),
            ("remote-folder", "folder", "Folder", &self.remotes.folder),
        ];
        for (child, (row_id, field_id, label, input)) in (count + 2..).zip(fields) {
            let text = v_flex().child(div().text_base().child(label).test_text(label));
            rows.push(
                setting_frame(
                    row_id,
                    text,
                    field(input, field_id, label, running, palette),
                    cx,
                )
                .track_focus(self.remotes.child_focus(child))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .into_any_element(),
            );
        }

        let failure = self.form_failure();
        let add_child = count + 4 + usize::from(failure.is_some());
        rows.extend(failure.map(|text| form_error("remote-error", text, palette)));

        let add_label = if matches!(check, RemoteCheck::Testing { add: true, .. }) {
            "Connecting…"
        } else {
            "Add"
        };
        let unfinished = self.remotes.typed(cx).is_none();
        rows.push(
            h_flex()
                .id("remote-add")
                .test_support()
                .flex_none()
                .justify_end()
                .py(px(CONNECT_PADDING_Y))
                .child(
                    outline_button("add", add_label, cx)
                        .disabled(running || unfinished)
                        .on_click(cx.listener(|this, _, _, cx| add(this, cx))),
                )
                .track_focus(self.remotes.child_focus(add_child))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .into_any_element(),
        );

        if !self.state.ssh_hosts.is_empty() {
            let heading = "From your ssh config:";
            let buttons: Vec<_> = self
                .state
                .ssh_hosts
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    let label = display_text(name);
                    let name = name.to_string();
                    outline_button(("ssh-host", index), label.clone(), cx)
                        .max_w(px(SUGGESTION_MAX_WIDTH))
                        .tooltip(label)
                        .disabled(running)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let name = name.clone();
                            this.remotes
                                .host
                                .update(cx, |host, cx| host.set_value(name, window, cx));
                            this.remotes.folder.focus_handle(cx).focus(window, cx);
                            cx.notify();
                        }))
                })
                .collect();
            rows.push(
                h_flex()
                    .id("ssh-hosts")
                    .test_support()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap(px(CONTROLS_GAP))
                    .child(
                        div()
                            .text_size(px(DETAIL_SIZE))
                            .text_color(palette.muted)
                            .child(heading)
                            .test_text(heading),
                    )
                    .children(buttons)
                    .track_focus(self.remotes.child_focus(add_child + 1))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .into_any_element(),
            );
        }

        rows
    }

    pub(super) fn remotes_changed(
        &mut self,
        old: &State,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.remote_count();
        grow_focus(&mut self.remotes.row_focus, count + 6, window, cx);

        if old.remote_check != self.state.remote_check {
            let visible = self.page == Page::Remotes && !self.listed(cx).0;
            match &self.state.remote_check {
                RemoteCheck::Tested(_) if self.remotes.added.is_some() => {
                    for input in [&self.remotes.host, &self.remotes.folder] {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    self.remotes.added = None;
                }
                RemoteCheck::Testing { add: true, .. } if visible => {
                    self.scroll.scroll_to_item(count + 4);
                }
                RemoteCheck::Failed(..) if visible && self.form_failure().is_some() => {
                    self.scroll.scroll_to_item(count + 5);
                }
                _ => {}
            }
        }
        cx.notify();
    }
}

// one line, cut with an ellipsis; the tooltip has all of it
fn cut_text(id: &'static str, text: SharedString, style: Div) -> impl IntoElement {
    style
        .id(id)
        .min_w_0()
        .tooltip(text_tooltip(text.clone()))
        .test_support()
        .child(div().truncate().child(text.clone()).test_text(text))
}

fn add(view: &mut SettingsView, cx: &mut Context<SettingsView>) {
    if matches!(view.state.remote_check, RemoteCheck::Testing { .. }) {
        return;
    }
    let Some(source) = view.remotes.typed(cx) else {
        return;
    };
    view.remotes.added = Some(source.clone());
    view.core.send(UiMsg::AddRemote(source));
}
