# E2 app shell: gpui-kit 0.13 API findings

Researched 2026-12-07 against the sources in `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/`. Short names below stand for these crates:

| Short | Crate |
|---|---|
| `gpui` | `gpui-pre-0.3.16/src` (core: `platform.rs`, `window.rs`) |
| `linux` | `gpui-pre-linux-0.3.16/src/linux` |
| `comp` | `gpui-component-0.13.0/src` |
| `base` | `gpui-base-0.13.0/src` |
| `assets` | `gpui-kit-assets-0.13.0` |
| `kit` | `gpui-kit-0.13.0/src/lib.rs` |

Sketches marked "sketch" are written from the signatures, not copied. Sketches marked "from tests" or "from docs" are lifted from the crate itself. The gpui-kit crate ships one example only (`examples/data_table_workflows.rs`), and none of the components below has a story. The crates' own `#[cfg(test)]` modules are the nearest thing to examples.

## 1. Client-side decorations and the custom title bar

### What exists

`comp/title_bar.rs` provides `TitleBar` (`pub use title_bar::*`, `comp/lib.rs:123`), re-exported as `gpui_kit::component::TitleBar`.

| Item | Where | Signature or behavior |
|---|---|---|
| `TitleBar` | `title_bar.rs:47` | `RenderOnce`, `Styled`, `ParentElement`. Children go into the draggable `#bar` region between the start and end window controls. |
| `TitleBar::new()` | `:56` | Window controls on by default. |
| `.window_controls(bool)` | `:72` | `false` removes the min/max/close buttons on Windows and Linux. macOS is unaffected. |
| `.on_close_window(Fn(&ClickEvent,&mut Window,&mut App))` | `:114` | Linux only. Default is `window.remove_window()` (`:301`). |
| `TitleBar::title_bar_options() -> TitlebarOptions` | `:78` | `title: None, appears_transparent: true, traffic_light_position: Some((9,9))`. |
| `TitleBar::window_options() -> WindowOptions` | `:100` | `titlebar: Some(title_bar_options()), app_owns_titlebar_drag: true, ..Default::default()`. |
| `pub const TITLE_BAR_HEIGHT` | `:20` | `px(34.)`. Each control button is exactly this wide (`:269`). |

What `TitleBar` does by itself (`RenderOnce` at `:430`):

- **Drag to move.** Mouse-down on the bar sets `should_move` unless a child already called `window.prevent_default()`. The first mouse-move with the left button held calls `window.start_window_move()` (`:497-553`). A `Button` prevents default, so clicking one never starts a move. The bar's own `Button`s therefore work. A custom clickable `div` inside the bar must call `window.prevent_default()` on mouse-down itself, as `WindowControl` does at `:293`.
- **Double-click to maximize.** Linux: `window.zoom_window()` (`:510`). macOS: `titlebar_double_click()` (`:513`). Windows: the `#bar` region carries `window_control_area(WindowControlArea::Drag)` (`:572`), so the OS maps it to HTCAPTION. gpui dispatches the resulting non-client clicks as normal mouse events (`gpui-pre-windows/src/events.rs:119-128`), so `Button`s inside the bar still receive clicks.
- **Window controls.** `WindowControls` (`:351`) draws minimize, maximize/restore and close.
  - Linux: real `on_click` handlers (`:292-307`).
  - Windows: `.window_control_area(Min|Max|Close)` (`:288`). The OS handles the click through `WM_NCHITTEST` (`gpui-pre-windows/src/events.rs:978-1000`).
  - Icons are `IconName::WindowMinimize|Restore|Maximize|Close`, all in the default `Assets`.
  - The close button hover uses `theme.danger`, `danger_foreground` and `danger_active` (`:225-247`). The other buttons use `secondary_hover`/`secondary_active`.
  - The set and order of buttons on Linux comes from `cx.button_layout()` (the desktop's setting) via `window_button_layout` (`:140`), filtered by `window.window_controls()` (`:129`). Controls may therefore land on the left, and a tiling compositor may offer neither minimize nor maximize.
  - Controls render only when `window.window_decorations()` is `Decorations::Client` (`:366-368`). Under server-side decorations the bar draws without them.
- **Right-click** on the bar opens the compositor window menu (`:587`, Linux, client-decorated only).
- **Background** is a vertical gradient mixing `theme.title_bar` 55% and `theme.background` 45% (`default_title_bar_background`, `:25`), with `title_bar_border` underneath. `.bg(...)` on the `TitleBar` replaces it, because `refine_style(&self.style)` runs after the default (`:499`). Likewise `.h(px(38.))` overrides the 34 px height.

`Root` supplies the frame (`base::Root`, `base/root.rs:134`; `comp/root.rs:904-912` is the `decorate` hook):

- It wraps the whole window in `window_border().child(surface)`.
- The border draws a 20 px transparent shadow inset on Linux (`comp/window_border.rs:11-12`, `SHADOW_SIZE`). It draws a 1 px `theme.window_border` frame, and resize hit zones at 4 px (`:241-260`, `start_window_resize`).
- It calls `window.set_client_inset(20px)` and `set_client_corner_radii` (`:195-198`).
- This only applies when `Decorations::Client`. Under `Decorations::Server` it renders a bare `div` (`:158-169`).
- So rever draws no frame, shadow or resize handles of its own.
- Public helpers: `window_corner_radii(&Window,&App) -> Corners<Pixels>` (`window_border.rs:28`) and `window_paddings`.
- The corner radius comes from `theme.window_radius`, default 0 (square). Any element with a background that touches a window corner must round it itself, for example a bottom status bar `.rounded_bl(radii.bottom_left).rounded_br(radii.bottom_right)`. The doc comment at `:19-27` says so. `TitleBar` already does it.

### `gpui_kit::open_window` and `Root`

`kit/lib.rs:149-171`. It calls `cx.open_window(options, ...)`, builds your view, and wraps it in `cx.new(|cx| base::Root::new(view, window, cx))`. It returns `Task<Result<(AnyWindowHandle, Entity<V>)>>` where the entity is your view, not the Root. Detach it with `.detach_and_log_err(cx)`.

`Root::render` (`base/root.rs:292-330`) is a `relative().size_full()` div with `key_context("Root")`. Its children are the text-selection layer, your view, and the overlay plugins (dialogs, sheets, notifications, tooltips). The plugin `style` hook (`comp/root.rs:884-902`) paints `theme.tokens.background`, `theme.foreground` and the theme font family on the Root surface. It also calls `window.set_rem_size(theme.font_size)` on every render (`comp/root.rs:879`).

Interaction with a custom title bar:

- Your view is a plain child of Root, not a flex child. It must be `.size_full().flex().flex_col()`. Put `TitleBar` first, then the body with `.flex_1().min_h_0()`, then the status bar.
- Do not add a second `Root`. Dialogs, popovers and tooltips only work because Root exists.
- Do not draw an outer border. `WindowBorder` already did.

### `WindowOptions` fields that matter

`gpui/platform.rs:2779-2864` (struct), `:2970` (`Default`).

| Field | Default | Note |
|---|---|---|
| `titlebar: Option<TitlebarOptions>` | `Some(default)` | `TitlebarOptions { title: Option<SharedString>, appears_transparent: bool, traffic_light_position }` (`:3003`, not `non_exhaustive`). `appears_transparent` is honored on Windows (`gpui-pre-windows/src/window.rs:486-491`, `hide_title_bar`) and macOS only. Linux ignores it and uses `window_decorations`. `title` is applied on Wayland at creation (`linux/wayland/window.rs:593`). |
| `window_decorations: Option<WindowDecorations>` | `None` | `enum WindowDecorations { Server, Client }` (`:871`). `None` means Server: `window.rs:1970` does `request_decorations(window_decorations.unwrap_or(WindowDecorations::Server))`. |
| `app_id: Option<String>` | `None` | Wayland `set_app_id` at creation (`linux/wayland/window.rs:597`). X11 sets WM_CLASS (`linux/x11/window.rs:1627`). |
| `window_min_size: Option<Size<Pixels>>` | `None` | Wayland `toplevel.set_min_size` (`linux/wayland/window.rs:286`). Windows applies it through `WM_GETMINMAXINFO`. |
| `window_bounds: Option<WindowBounds>` | `None` | `WindowBounds::{Windowed(Bounds), Maximized(Bounds), Fullscreen(Bounds)}`. Wayland ignores the origin. |
| `app_owns_titlebar_drag` | `false` | macOS only. `TitleBar::window_options()` sets it. |
| `is_resizable`, `is_minimizable`, `is_movable` | `true` | |
| `window_background` | `Opaque` | Client decorations make the surface transparent anyway (`linux/wayland/window.rs:645-648`, `is_transparent`). |
| `icon` | `None` | X11 only. |

**Important gap.** `TitleBar::window_options()` does not set `window_decorations`. On Wayland:

- With `None`, gpui asks for server-side decorations. On compositors that implement `xdg-decoration` (KDE, niri, sway and others) you get the compositor's title bar plus rever's bar, and no controls from `TitleBar` (`:366`).
- On compositors without `xdg-decoration` (GNOME/mutter), gpui falls back to Client by itself (`linux/wayland/window.rs:2224-2229`).
- Always set `Some(WindowDecorations::Client)` explicitly.
- The compositor can still flip the mode later (`handle_toplevel_decoration_event`, `linux/wayland/window.rs:1198-1224`). `TitleBar` and `WindowBorder` then adapt on the next frame. The result is a double bar that you cannot prevent.

Sketch:

```rust
use gpui_kit::{Bounds, WindowBounds, WindowDecorations, WindowOptions, px, size};
use gpui_kit::component::TitleBar;

let options = WindowOptions {
    app_id: Some("dev.rever.rever".into()),
    window_decorations: Some(WindowDecorations::Client),
    window_min_size: Some(size(px(960.), px(600.))),
    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx))),
    titlebar: Some(gpui_kit::TitlebarOptions {
        title: Some("rever".into()),
        ..TitleBar::title_bar_options()
    }),
    ..TitleBar::window_options()
};
gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(window, cx)))
    .detach_and_log_err(cx);
```

Body of the view (from the test at `comp/title_bar.rs:648-660`, extended):

```rust
v_flex().size_full()
    .child(
        TitleBar::new()
            .h(px(38.))
            .bg(cx.theme().title_bar)
            .child(h_flex().gap_1().child(project_picker).child(target_picker))
            .child(h_flex().gap_1().child(submit).child(settings_button)),
    )
    .child(body.flex_1().min_h_0())
    .child(status_bar)
```

To get the mockup's 44 x 38 controls (`.winctl button`), use `TitleBar::window_controls(false)` and draw your own buttons. Then you own:

- the Linux handlers: `window.minimize_window()` (`gpui/window.rs:7610`), `window.zoom_window()` (`:3616`), `window.remove_window()` (`:2972`);
- on Windows, `.window_control_area(WindowControlArea::Min|Max|Close)`;
- the `window.button_layout` ordering.

That is more code than the built-in controls. The built-ins are 34 px wide and not configurable (`TITLE_BAR_HEIGHT` is also their width). A decision is needed: accept 34 px, or own the buttons.

Persisting window size: `cx.observe_window_bounds(window, ...)` (`gpui/app/context.rs:397`) and `window.window_bounds()` give a `WindowBounds` to store and replay through `window_bounds` above.

## 2. `app_id`

- Set it with `WindowOptions::app_id: Some(String)` (`gpui/platform.rs:2847`). It can also be changed later through the platform window's `set_app_id` (`linux/wayland/window.rs:1935`). That method is not exposed on `Window` (grep of `gpui/window.rs` finds no `set_app_id`), so set it in the options.
- Confirmed at `linux/wayland/window.rs:1893-1914`:
  - `fn activate(&self)` requests an xdg-activation token only when `(&state.globals.activation, state.app_id.clone())` are both `Some`.
  - Without an `app_id`, `window.activate_window()` (`gpui/window.rs:7600`) silently does nothing on Wayland.
  - The token is created with `token.set_app_id(app_id)`.
- On Wayland the compositor uses `app_id` to match a `.desktop` file for the icon, taskbar grouping and window rules. It should equal the desktop file's basename, for example `dev.rever.rever` for `dev.rever.rever.desktop`. The `app_id` itself is a naming decision for the packaging step.
- `cx.set_app_identity(identifier, name)` (`gpui/app.rs:2219`) is a separate process-wide identity. Per the doc comment it is used for the Windows AppUserModelID and notification attribution. The Linux backends do not implement it (no hit in `gpui-pre-linux`). Call it early on Windows and macOS builds.

## 3. Resizable panels

`comp/resizable.rs` re-exports the Base implementation and gives it this design system's divider (a 3 px pill, `:25-30`, `resize_handle_appearance()` at `:51`). The 0.13 names are the same as before.

| Item | Where | Signature |
|---|---|---|
| `h_resizable(id)` | `comp/resizable.rs:29` | `-> ResizablePanelGroup`, horizontal. |
| `v_resizable(id)` | `:34` | Vertical. |
| `resizable_panel()` | re-export, `base/resizable/mod.rs:27` | `-> ResizablePanel`. |
| `ResizablePanelGroup` | `base/resizable/panel.rs:28` | `.with_state(&Entity<ResizableState>)` (`:64`), `.child(impl Into<ResizablePanel>)` (`:80`), `.children(...)` (`:86`), `.size(Pixels)` (`:98`, the cross-axis size), `.on_resize(Fn(&Entity<ResizableState>,&mut Window,&mut App))` (`:108`). |
| `ResizablePanel` | `:244` | `.size(impl Into<Pixels>)` initial size (`:283`), `.size_range(impl Into<Range<Pixels>>)` (`:291`), `.fixed()` (`:303`), `.visible(bool)` (`:277`). Also `Styled` and `ParentElement`. |
| `ResizableState` | `base/resizable/mod.rs:33` | `.sizes() -> &Vec<Pixels>` (`:56`), `.is_resizing()` (`:83`), `.resize_panel(ix, size, window, cx)` (`:96`), `.insert_panel`, `.remove_panel`, `.reset_panel`, `.container_size()`, `Default`. |
| `ResizablePanelEvent::Resized` | `panel.rs:14` | `impl EventEmitter<ResizablePanelEvent> for ResizableState` (`mod.rs:580`). |
| `PANEL_MIN_SIZE` | `mod.rs:12` | `px(100.)`, the default `size_range.start`. |

Semantics:

- **Initial sizes.** `resizable_panel().size(px(270.))` is the starting size, used until a drag records a preference (`panel.rs:344-358`). Panels without `.size` flex to fill. With no `.size_range`, the range is `100px..Pixels::MAX`, so set smaller or larger limits explicitly.
- **Keep widths on window resize.** `.fixed()` (needs `.size`) keeps the panel's size when the container grows or shrinks. Others share the difference. At least one panel should not be fixed.
- **Collapse.** `.visible(false)` on the panel. It keeps its slot and preferred size but takes no space (`mod.rs:233-285`, `sync_panel_visibility`). Showing it again restores the preferred size. The group must keep the same number of children across renders, since state is indexed by position. A hidden panel returns an empty `div` (`panel.rs:322-324`).
- **State ownership.** Without `.with_state`, the group keeps its own state keyed by the group id (`window.use_keyed_state`, `panel.rs:135-137`). To read sizes back, create `cx.new(|_| ResizableState::default())` once and pass it with `.with_state(&state)`. The tests do this (`mod.rs:810-834` "caller-state", `:857-880`).
- **Reading back after a drag.** There are two hooks, both fired when a drag ends (`panel.rs:481-490` and `:529-537`) and by `resize_panel`:
  - `.on_resize(|state, window, cx| ...)` on the group, or
  - `cx.subscribe(&state, |this, state, _: &ResizablePanelEvent, cx| ...)` in the view's constructor.
  - Then `state.read(cx).sizes()`.
- **Persistence trap.** While any panel is hidden, `sizes()` reports the siblings' stretched sizes. The crate's `layout_sizes()` (`mod.rs:70`), which returns the preferred sizes, is `pub(crate)` and not reachable. So save only the sizes of visible panels, and ignore the `Resized` event while a panel is hidden. Alternatively save only the panel you just dragged.
- **Restore.** Feed the saved values back into `.size(px(saved))` on a fresh state. They are preferences, clamped to `size_range` and the container.
- **Layout caveats** (`panel.rs:225-243`). Do not set `.flex_basis`, `.absolute()` or `.overflow_hidden()` on a panel. The handle is an absolutely positioned child at `-4px` of every panel after the first, so `overflow_hidden` clips it. Put clipping on an inner div. `.flex_none()` was the old way to hold a width. `.fixed()` is the 0.13 way.
- **Nesting.** `impl From<ResizablePanelGroup> for ResizablePanel` (`panel.rs:126`) lets a `v_resizable` group sit directly inside an `h_resizable` panel.

Sketch for left / (diff over terminal) / right:

```rust
h_resizable("shell")
    .with_state(&self.h_state)
    .child(resizable_panel().size(px(270.)).size_range(px(180.)..px(480.)).fixed().visible(self.files_open).child(left))
    .child(
        resizable_panel().child(
            v_resizable("center")
                .with_state(&self.v_state)
                .child(resizable_panel().child(diff))
                .child(resizable_panel().size(px(240.)).size_range(px(96.)..px(720.)).fixed().visible(self.term_open).child(terminal)),
        ),
    )
    .child(resizable_panel().size(px(360.)).size_range(px(280.)..px(640.)).fixed().visible(self.assistant_open).child(assistant))
```

In the vertical group the panel that gets `.fixed()` is the terminal, which is last. `ResizableState::resize_panel` (`mod.rs:96-120`) handles a last panel by resizing its previous sibling. `ResizablePanelGroup` is `size_full()`, so it needs a parent with a definite size (`flex_1().min_h_0()`).

Alternatives not recommended for E2: `comp/dock/` (`DockArea`, tabbed docking) is far heavier. `comp/sidebar/` (`Sidebar`, `SidebarToggleButton`) is a navigation sidebar with its own collapse width, not a resizable pane.

## 4. Theme

### How `cx.theme()` gets its values

- `ActiveTheme::theme(&self) -> &Theme` is implemented for `App` (`comp/theme/mod.rs:42-52`). It reads the global `Theme` (`Theme::global`, `:259`, `cx.global::<Theme>()`). `Context<T>` and `Window` deref to `App`.
- `gpui_kit::init` runs `theme::init` (`mod.rs:36-43`). That loads the embedded default light and dark `ThemeConfig`s from `theme/default-theme.json` (shadcn neutral palette) and calls `Theme::change(ThemeMode::Light, None, cx)`. So after `init` the theme is Light, and rever must apply its own theme right after `init`.
- `Theme` (`mod.rs:162`, `#[non_exhaustive]`, `Deref<Target = ThemeColor>`) holds:
  - `colors: ThemeColor` (`Copy`, ~130 `Hsla` fields);
  - `tokens: ThemeTokens` (the same colors as renderable backgrounds, gradients allowed);
  - `highlight_theme: Arc<HighlightTheme>`;
  - `light_theme` and `dark_theme`: `Rc<ThemeConfig>`;
  - `mode: ThemeMode`;
  - `font_family: SharedString` (`:181`, default `.SystemUIFont`);
  - `font_size: Pixels` (`:183`, default 16);
  - `mono_font_family` (`:196`, default `Menlo`, `Consolas` or `DejaVu Sans Mono`, swapped for an installed alternative at `Theme::change` unless set explicitly);
  - `mono_font_size` (`:198`, default 13);
  - `radius`, `radius_lg`, `window_radius`, `shadow: bool`, `focus_ring: bool`, `scrollbar_mode`, and `list`, `sheet`, `motion` settings.
- **`font_size` is also the window rem size.** `comp/root.rs:879` runs `window.set_rem_size(cx.theme().font_size)` on every Root render. Components size paddings, gaps and text in rems. Setting `font_size = px(14.)` (the mockup's `--ui-size`) therefore scales the whole UI by 14/16, not just the text. That is a good fit for a user-facing "UI font size" setting, but the mockup's pixel spacing should be checked against it.
- The mono font is not applied automatically. Code views must set `.font_family(cx.theme().mono_font_family.clone())` and `.text_size(cx.theme().mono_font_size)` themselves.

### Fields rever needs

All are `pub: Hsla` on `ThemeColor` (`comp/theme/theme_color.rs`, line in parentheses):

| Purpose | Fields |
|---|---|
| Window and text | `background` (69), `foreground` (167), `border` (71), `muted` (199), `muted_foreground` (201), `accent` (63), `accent_foreground` (65), `selection` (233), `caret` (133), `ring` (217), `overlay` (315), `window_border` (321, Linux only). |
| Bars | `title_bar` (299), `title_bar_border` (301), `status_bar` (303), `status_bar_border` (305). |
| Sidebar | `sidebar`, `sidebar_foreground`, `sidebar_border`, `sidebar_accent`, `sidebar_accent_foreground`, `sidebar_primary`, `sidebar_primary_foreground` (235-247). |
| Lists, trees, tables | `list` (185), `list_active` (187), `list_active_border` (189), `list_even` (191), `list_head` (193), `list_hover` (195), `list_highlight_foreground` (197), `table*` (279-297). |
| Tabs | `tab`, `tab_active`, `tab_active_foreground`, `tab_bar`, `tab_bar_segmented`, `tab_foreground` (267-277). |
| Popovers | `popover` (203), `popover_foreground` (205). |
| Accent and state | `primary*` (207-213), `secondary*`, `success*`, `danger*`, `warning*`, `info*`, plus per-variant `button_*`. |
| Misc | `scrollbar*`, `skeleton`, `link*`, `drop_target`, `drag_border`, `input`. |

There is no diff, syntax-add/remove, draft or word-highlight token. The mockup's `--add-bg`, `--del-bg`, `--add-word`, `--draft-bg`, `--cur` and similar are app-owned. Keep them in a rever global (a `ReviewPalette`) switched in the same function that applies the theme. Syntax colors go in `Theme::highlight_theme` (`HighlightTheme { name, appearance, style }`, `comp/highlighter/registry.rs:498`). The earlier E0 diff research owns that.

### Building and switching at runtime

Colors can come from our own tokens in three ways:

1. **Assign `Hsla` directly** (recommended). `ThemeColor` is `Copy` and its fields are public. `comp/theme/color.rs` exports `oklch(lightness, chroma, hue_degrees) -> Hsla` (`:149`), `hsl(h,s,l)`, and the `Colorize` trait (`opacity`, `lighten`, `darken`, `mix`, `mix_oklab`). The mockup is written in oklch, so its tokens map one to one.
2. **Theme JSON or `ThemeConfig`.** `ThemeConfig` (`schema.rs:40`) takes color strings keyed like `"background"`, `"title_bar.background"`, `"status_bar.border"` and `"list.hover.background"`. Strings are hex (`#rrggbb[aa]`) or Tailwind names (`neutral-100`, `red-500/50`), parsed by `try_parse_color` (`color.rs:695`). There is no `oklch(...)` parsing, so you would pre-convert to hex. Unset keys fall back to `ThemeColor::light()` or `dark()`. Load with `ThemeRegistry::global_mut(cx).load_themes_from_str(json)` (`registry.rs:178`, skips names that already exist) or `Theme::update(cx, |t| t.apply_config(&Rc::new(config)))` (`schema.rs:1087`). `ThemeRegistry::watch_dir` (`registry.rs:112`) hot-reloads a themes directory.
3. **Semantic tokens.** `Theme::apply_semantic_config_str` (`mod.rs:~700`) takes `{ "tokens": { "colors": { "surface": ... }, "radius": ..., "typography": ... } }`. It covers a smaller palette only.

Switching (sketch):

```rust
use gpui_kit::component::{Theme, ThemeColor, ThemeMode, oklch};

fn apply(mode: ThemeMode, ui_px: f32, code_px: f32, cx: &mut gpui_kit::App) {
    Theme::change(mode, None, cx);
    let mut colors = *if mode.is_dark() { ThemeColor::dark() } else { ThemeColor::light() };
    colors.background = oklch(0.205, 0.008, 255.);
    colors.title_bar = oklch(0.225, 0.008, 255.);
    colors.status_bar = oklch(0.225, 0.008, 255.);
    colors.border = oklch(0.33, 0.01, 255.);
    colors.foreground = oklch(0.92, 0.006, 255.);
    Theme::update(cx, |theme| {
        theme.colors = colors;
        theme.font_size = px(ui_px);
        theme.mono_font_size = px(code_px);
        theme.mono_font_family = "JetBrains Mono".into();
        theme.window_radius = px(8.);
    });
    cx.set_global(ReviewPalette::for_mode(mode));
}
```

Rules that follow from the source:

- Use `Theme::update(cx, |t| ...)` (`mod.rs:308`). It reconciles `colors` with `tokens`, rebuilds the Base projection used by scrollbars and resize handles (`sync_base`, `:502`), and calls `cx.refresh_windows()`, so every view re-renders. `Theme::global_mut` edits skip all of that (doc at `:261-270`).
- `Theme::change(mode, None, cx)` reloads the registered `ThemeConfig` for the mode, which discards earlier edits to `colors`. Changing `mode` and editing colors in one closure does not work (doc at `:296-300`). Call `change`, then `update`, or register a `ThemeConfig` so `change` itself produces your colors.
- Do not call `Theme::sync_system_appearance`, or if you do (follow-system setting), re-apply your colors afterwards. It calls `Theme::change`. Use `window.appearance()` (`:385-398` explains why).
- `Theme.mode` is the dark/light switch. `ThemeMode::{Light, Dark}`, `is_dark()`.
- Fonts: changing `font_family` or `mono_font_family` triggers a probe of installed fonts (`mod.rs:343-358`), skipped for an explicitly set family. A named family that is not installed is used as-is, and the `mono_font.rs` header warns that GPUI panics when it lays out text in a missing family. Embed a font with `Application::with_assets` and `cx.text_system().add_fonts(...)`, or check availability before naming one.
- Scrollbar mode defaults from the OS (`Theme::sync_scrollbar_appearance`, `mod.rs:67`, invoked in `init`).

## 5. Key chords and contexts

- GPUI supports multi-keystroke bindings. Separate keystrokes with a space: `KeyBinding::new("ctrl-k z", ToggleZen, Some("Shell"))` (`gpui/keymap/binding.rs:35`, documented at `gpui/key_dispatch.rs:46-50` with `"cmd-k left"`; the keymap tests at `gpui/keymap.rs:986-988` use `"ctrl-k a"`).
- Signature: `KeyBinding::new<A: Action>(keystrokes: &'static str, action: A, context: Option<&str>) -> KeyBinding`. It panics on a bad keystroke or context string. For strings that come from a user's settings, use `KeyBinding::load(keystrokes: &str, action: Box<dyn Action>, context_predicate: Option<Rc<KeyBindingContextPredicate>>, use_key_equivalents: bool, action_input: Option<SharedString>, cx: &App) -> Result<KeyBinding, InvalidKeystrokeError>` (`binding.rs:51`). `KeyBindingContextPredicate::parse(&str) -> Result<_>` is at `keymap/context.rs:247`.
- Register with `cx.bind_keys([...])` (`gpui/app.rs:2995`), and `cx.clear_key_bindings()` (`:3001`) before re-binding after a settings change.
- Actions: `gpui_kit::actions!(shell, [ToggleFiles, ToggleTerminal])` (`kit/lib.rs:68`, which resolves the derive through the kit). Handle them with `.on_action(cx.listener(|this, _: &ToggleFiles, window, cx| ...))`.
- Contexts: `div().key_context("Shell")` on the element that wraps what the binding is valid for. The Root already carries `"Root"` (`base/root.rs:12`). Predicates use `&&`, `||`, `!`, `==`, `!=`, and `A > B` for descendants (`keymap/context.rs:225-246`). A binding fires only if the focused element is inside the keyed element, so the keyed element must track focus (`.track_focus(&handle)`) or contain the focused child. The components set their own contexts (`"Input mode=editor"`, `"Diff"`, `"List"`, `"TextView"`, `"Questionnaire"`, `"SettingsHost"`).
- Pending chords: the pending prefix flushes after 1 s (`gpui/window.rs:1667`, `PENDING_INPUT_TIMEOUT`). To show "Ctrl-K ..." in the status bar, use `window.pending_input_keystrokes() -> Option<&[Keystroke]>` (`:7394`), `window.has_pending_keystrokes()` (`:7287`) and `cx.observe_pending_input(...)` (`gpui/app/context.rs:503`). A stray keystroke that does not complete the chord falls through as normal input, which can type into a focused field.
- To show a binding in UI, use `Button::tooltip_with_action("Files panel", &ToggleFiles, Some("Shell"))` (`comp/button/button.rs:447`), or `Kbd` (`comp/kbd.rs`, `Kbd::new(Keystroke)`, `Kbd::label`).

## 6. Status bar, panel headers, icon buttons, tooltips, icons

| Need | Piece | Notes |
|---|---|---|
| Status bar | `comp/status_bar.rs` `StatusBar::new().left(el).right(el).child(el)` | `gpui_kit::component::status_bar::StatusBar`. `RenderOnce`, `Styled`. Draws `border_t` in `status_bar_border`, `bg(tokens.status_bar)`, `text_xs`, muted text, `py_1 px_2 gap_2` (`:107-135`). Three regions: left, center, right. Override with style calls such as `.h(px(28.))`, which are applied after the defaults (`refine_style`). Does not round bottom corners. |
| Panel header | no component. Plain `h_flex()` with `.h(px(36.)).px_2().border_b_1().border_color(cx.theme().border)` | `TabBar` (`comp/tab/tab_bar.rs`) fits the Explorer/Changes/History header. |
| Header tabs | `tab::{TabBar, Tab}`: `TabBar::new(id).underline()/pill()/segmented().selected_index(i).on_click(Fn(&usize,&mut Window,&mut App)).child(Tab::new().label("Explorer"))` | `selected_index` `:178`, `on_click` `:192`. Variants `pill`, `outline`, `segmented`, `underline`, `folder`. |
| Toolbar | `toolbar::{Toolbar, ToolbarGroup}` (`comp/toolbar.rs:54,168`) | Roving-focus group of `Sizable` children. Optional for the diff toolbar. |
| Icon button | `Button::new(id).ghost().small().icon(IconName::PanelLeft).tooltip("Files panel")` | `comp/button/button.rs`: `icon` `:418`, `tooltip` `:424`, `tooltip_placement` `:433`, `tooltip_show_delay` `:441`, `tooltip_with_action` `:447`, `toggled(bool)` `:546` for the pressed state, `accessibility_label` `:412`, `on_click(Fn(&ClickEvent,&mut Window,&mut App))` `:476`, `dropdown_caret(bool)` `:535`, `loading(bool)` `:464`. With no `.label`, the button is in icon-button mode. Variants through `ButtonVariants`: `primary`, `secondary`, `danger`, `ghost`, `link`, `text`, plus `.outline()`. Sizes: `.xsmall()` `.small()` `.medium()` `.large()`. |
| Tooltip on a non-button | GPUI native `div().id(..).tooltip(|window, cx| Tooltip::new("text").build(window, cx))` (`gpui/elements/div.rs:1728`; `comp/tooltip.rs:49,87`) | The managed tooltip helper (`ManagedTooltipExt`, `tooltip.rs:317`) is `pub(crate)`. Tooltips need `Root` for their overlay. |
| Dropdown pickers | `Button` + `dropdown_caret(true)` with `Popover::new(id).trigger(..).content(|..|..)` (`comp/popover.rs:140,203,267`), or `menu::{PopupMenu, DropdownMenu}` / `DropdownButton`; searchable: `Select`, `Combobox` | |
| Separator | `comp/separator.rs`: `Separator::vertical()/horizontal()` (`:28,40`) | |

Icons:

- `gpui_kit::component::IconName` is the legacy enum of the 101 default icons (`comp/icon.rs:18`). `gpui_kit::assets::IconName` is the full Lucide 1.43.0 catalog of 1,830 icons (`assets/src/icon.rs`, generated by `assets/build.rs`). The catalog list is the files in `~/.cargo/registry/src/*/gpui-kit-assets-0.13.0/assets/icons/*.svg`, or `gpui_kit::assets::IconName::ALL`. A variant name is the file stem in PascalCase with `-` splitting words (`panel-left` becomes `PanelLeft`, `columns-2` becomes `Columns2`; `build.rs:25-45`).
- `Icon::new(impl IconNamed)` accepts either enum. `Button::icon(...)` accepts either.
- **`Assets` embeds only the 101 default icons** (`assets/default-icons.txt`). `with_assets(gpui_kit::assets::Assets)` is what `main.rs` does today. Any other icon renders blank. Two options (from `assets/README.md` and `assets/src/lib.rs:56-86`):
  - the `icon_assets!` macro, composed with `Assets` as in `assets/examples/extra_assets.rs` (roughly 2 KiB per extra icon by the README's measurement); or
  - `gpui_kit::assets::AllAssets` (+1.02 MiB).
- Present in the default set and useful for the mockup: `PanelLeft`, `PanelRight`, `PanelBottom`, `SquareTerminal`, `Settings`, `Settings2`, `ChevronDown`, `ChevronRight`, `ChevronsUpDown`, `Folder`, `FolderOpen`, `File`, `FileText`, `Eye`, `EyeOff`, `Check`, `Plus`, `Minus`, `Close`, `ArrowUp`, `Undo2`, `Search`, `Copy`, `Bot`, `Menu`, `Ellipsis`, `CircleAlert`, `TriangleAlert`, `Info`, `Loader`, `LoaderCircle`, `WindowMinimize|Maximize|Restore|Close`.
- Missing from the default set but in the catalog (need `icon_assets!`): `X`, `Columns2` (split diff), `Rows2` (unified), `List`, `MessageSquare`, `MessageSquarePlus`, `GitPullRequest`, `GitBranch`, `GitCommitHorizontal`.

## 7. Empty states

`comp/empty.rs` (`gpui_kit::component::empty::{Empty, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle, EmptyDescription, EmptyContent}`). It is purely presentational, with a dashed border and `rounded xl`:

- `Empty::new()` (`:23`) is a flex-1, centered column. Slots: `.header(EmptyHeader)` (`:33`), `.content(EmptyContent)` (`:39`), plus plain `.child`ren.
- `EmptyHeader::new()` (`:98`): `.media(EmptyMedia)`, `.title(EmptyTitle)`, `.description(EmptyDescription)`. Max width 24 rem.
- `EmptyMedia::new().with_variant(EmptyMediaVariant::Icon)` (`:175,184`) gives a muted rounded 2 rem frame for an icon.
- `EmptyContent` holds the actions (buttons).
- Usage, from the module test (`:480-500`) and sketched:

```rust
Empty::new()
    .header(
        EmptyHeader::new()
            .media(EmptyMedia::new().with_variant(EmptyMediaVariant::Icon).child(Icon::new(IconName::Search)))
            .title(EmptyTitle::new().child("No review open"))
            .description(EmptyDescription::new().child("Open a merge request or local changes.")),
    )
    .content(EmptyContent::new().child(Button::new("open").primary().label("Open a target")))
    .border_0()
```

- The dashed border is hard-coded (`:62`). Override with `.border_0()` through `Styled`, because user style is applied last (`refine_style`, `:66`). The mockup's empty and error blocks (`.diff .empty .box`) are a plain centered column with no border, so a `v_flex().items_center().justify_center()` is equally good. `Alert` (`comp/alert.rs`) fits inline errors, `Spinner`/`Skeleton` fit loading.

## 8. What E2 must avoid or watch

1. **`window_decorations` defaults to Server.** `TitleBar::window_options()` does not set it (see 1). Set `Some(WindowDecorations::Client)`. Test on a compositor with `xdg-decoration` (niri and sway are the likely ones in the sandbox) and on one without.
2. **Wayland `activate()` is a no-op without `app_id`** (`linux/wayland/window.rs:1893-1914`). Set it. Do not rely on `activate_window` to raise or focus the window.
3. **Do not build a second frame.** `Root` already supplies the shadow, 1 px border, resize zones and corner clipping. `window_radius` is 0 by default, so corners are square. If you set it, round the status bar's bottom corners and any panel backgrounds that touch a corner (`window_corner_radii`, `comp/window_border.rs:28`).
4. **Built-in window controls are fixed at 34 px and follow the desktop's button layout** (`window_button_layout`, `title_bar.rs:140`). Controls may appear on the left. Custom controls mean owning the Linux handlers and the Windows `window_control_area`.
5. **Theme edits.** Use `Theme::update`, never `global_mut` plus manual refresh (`mod.rs:261-270`). `Theme::change` wipes custom colors. `gpui_kit::init` leaves the theme Light until you apply yours. `ThemeRegistry::load_themes_from_str` ignores a theme whose name already exists.
6. **`font_size` is the rem size** (`comp/root.rs:879`). Changing the UI font size rescales spacing everywhere. A missing mono family can panic text layout (`theme/mono_font.rs:1-12`).
7. **Icons.** The default `Assets` has 101 icons. Anything else is blank. Missing icons give no error.
8. **Resizable.**
   - Default min size is 100 px.
   - Child count must stay constant.
   - `.visible(false)` is the collapse API, and `sizes()` is not the preferred size while a panel is hidden.
   - The `ResizablePanel` render has `expect("BUG: ...")` calls (`panel.rs:329,334`). Panels only work inside a group.
   - Never `overflow_hidden` a panel.
9. **Key chords.** The 1 s chord timeout and fallthrough of a non-matching second key. Single-letter diff bindings (`j`, `k`, `n`, `p`, `c`, `s`, `u`, `v`) must be scoped to a key context on the diff view, or they will fire while typing in an `Input` or `Textarea` elsewhere. The scoping rules are in section 5.
10. **Inspector** is initialised in debug builds (`comp/lib.rs:136`, `#[cfg(any(feature = "inspector", debug_assertions))]`). Not checked for key conflicts.
11. **Windows hit-test** of buttons inside the draggable bar relies on the NC-click-to-mouse-event translation (`gpui-pre-windows/src/events.rs:119-128`). That is the gpui design, but it is untested here. It needs a check on a real Windows machine before E2 is called done for Windows.
12. **Nothing Wayland-specific is documented as broken in 0.13.** A search of `comp`, `base` and the kit README for "wayland" finds only the title-bar comment at `title_bar.rs:361` (the compositor may grant server mode). Focus handling is covered by the dialog and sheet focus traps in `comp/root.rs` (`restore_modal_focus`, `:147`), which keep focus in the topmost dialog. No other focus bug is documented. Overlays (dialog, sheet, tooltip, notification, popover) all need `Root`, which `open_window` provides.
13. Only the facade `gpui_kit::*` should be imported (project rule, `AGENTS.md`).

## Mockup element to API map

Mockup: `mockups/index.html`. Tokens at lines 16-39 (`[data-theme="dark"]` and `"light"`, oklch). Layout at lines 370-450.

| Mockup element | gpui-component / gpui-kit API | Gap |
|---|---|---|
| Window frame, 38 px title bar (`header.titlebar`, grid row 1) | `TitleBar::new().h(px(38.)).bg(theme.title_bar)` inside `Root` frame; `WindowOptions { window_decorations: Some(Client), titlebar: TitleBar::title_bar_options(), app_owns_titlebar_drag: true }` | Default bar is 34 px with a gradient background (overridable). `window_options()` forgets `Client`. Mockup border is `--line`, which maps to `title_bar_border`. |
| Drag region, double-click maximize | built into `TitleBar` (`start_window_move`, `zoom_window`, Windows `Drag` area) | None, except custom clickable `div`s need `prevent_default`. |
| Min / Max / Close (`.winctl`, 44 x 38) | `TitleBar` built-in controls (`WindowControls`), close hover uses `danger` | Fixed 34 px wide. Button order follows the desktop layout. For 44 px, use `.window_controls(false)` and write the buttons. |
| Project picker / target picker (`.picker`, ghost text with caret) | `Button::new(..).ghost().label(..).dropdown_caret(true)` plus `Popover` or `PopupMenu`/`DropdownMenu`; `Combobox` if searchable | Ellipsis truncation at `max_w(380)` is a styling task. The `/` separator is a plain div. |
| Submit review (`.primary`) and its popover form | `Button::primary().label(..)` + `Popover::new(..).trigger(..).content(..)` with `RadioGroup`, `Textarea`/`Input`, buttons | None. The popover is a normal gpui-component pattern. |
| Settings gear (`.ib`, `title=`) | `Button::ghost().small().icon(IconName::Settings).tooltip_with_action(.., &OpenSettings, ..)` | None. `window.open_dialog(..)` for the modal (`WindowExt`). |
| `main.work` three-column flex | `h_resizable("shell").with_state(..)` with three `resizable_panel()`s | Dividers are 3 px pills on hover (comp style), not the mockup's 4 px accent bar at 50% opacity. Colors come from the Base resizable theme. |
| Left panel, 270 px, `border-right` | `resizable_panel().size(px(270.)).size_range(..).fixed()`, child `v_flex()` with `border_r_1` or rely on the handle line | Min/max not in the mockup. |
| Right assistant panel, 360 px | same, `.size(px(360.))` | Same. |
| Terminal panel, 240 px, row resize (`.resize.h`) | `v_resizable("center")` nested inside the center panel | None. Terminal widget itself is outside E2. |
| Collapse via status bar buttons / Ctrl-B, Ctrl-R, Ctrl-` | `.visible(bool)` on the panel + `Button.toggled(bool)` | `sizes()` is stretched while hidden. Persist only visible-panel sizes. |
| Panel header (`.phead`, 36 px, bottom border) | plain `h_flex().h(px(36.)).px_2().border_b_1()` | No dedicated component. |
| Left tabs Explorer / Changes / History | `TabBar::new(..).segmented()` or `.pill()` or `.underline()` with `selected_index`, `on_click` | Mockup tab style is a filled `--hover` pill. `pill`/`segmented` is closest. Needs a visual check in both themes. |
| Icon buttons `.ib` (26 x 26, muted, pressed state) | `Button::ghost().small().icon(..).toggled(..)` | Size 26 px versus the component's `small()` size. Verify. |
| Text buttons `.tb` | `Button::ghost().label(..)` | None. |
| Tooltips (`title=`) | `Button::tooltip(..)`, GPUI `.tooltip()` for non-buttons | None. |
| Status bar (`footer.status`, 28 px) | `StatusBar::new().left(..).right(..).child(..)` | `text_xs` and `py_1` defaults. Set `.h(px(28.))`. Bottom corners must be rounded by hand when `window_radius > 0`. |
| Status notices, spinner (`.spin`) | `Spinner`, `Label`, `Button::text()` | None. |
| Empty state in diff (`.diff .empty .box`) | `Empty` (`comp/empty.rs`) or a plain centered `v_flex` | Dashed border by default (override with `.border_0()`). |
| Blocker ("git too old") | `Empty` or `Alert` inside a full-size overlay, or `window.open_alert_dialog(..)` | Mockup is a full-window blocker. No built-in blocker component. |
| Command palette (`.palette`) | `command::{Command, CommandState, CommandGroup}` | Check styling against the mockup. Outside E2 scope unless the palette is in E2. |
| Settings modal (`.swin`) | `window.open_dialog(..)` + `setting::Settings` | Out of E2 scope. |
| Popovers / menus (`.pop`, `.opt`) | `Popover`, `PopupMenu`, `Select` | None. |
| Theme tokens `--bg --panel --editor --hover --active --line --text --muted --accent --on-accent` | `background`, `title_bar`/`sidebar`/`status_bar`/`popover`, `background` or `list`, `list_hover`/`accent`, `list_active`, `border`, `foreground`, `muted_foreground`, `primary`/`ring`/`link`, `primary_foreground` | `--faint` has no slot. Use `muted_foreground`, or an app palette entry. |
| Tokens `--add --del --mod --add-bg --del-bg --add-word --del-word --draft-bg --sel --cur --block` | Keep in an app-owned `ReviewPalette` global. `selection` covers `--sel`. | No diff tokens in `ThemeColor`. Must be app-owned. |
| Syntax tokens `--kw --str --num --type --fn --cmt --mac` | `Theme::highlight_theme` (`HighlightTheme`) | See the E0 diff findings. |
| `--ui-size` 14, `--code-size` 13, `--mono`, `--ui` | `theme.font_size` (also the rem size), `theme.mono_font_size`, `theme.mono_font_family`, `theme.font_family` | `font_size` scales every rem-based spacing. Decide whether the 14 px is "UI font" or "spacing base". |
| `--shadow` (popover) | `theme.shadow: bool` and component shadows | Not tokenized per surface. |
| Light/dark switch (`data-theme`) | `Theme::change(mode, ..)` then `Theme::update(..)` | Must re-apply custom colors after every `change`. |
| Reduced motion, scrollbars (`::-webkit-scrollbar`) | `theme.scrollbar_mode`, `cx.set_reduce_motion` | Scrollbar look comes from `scrollbar*` colors. |
