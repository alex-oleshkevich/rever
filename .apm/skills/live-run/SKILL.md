---
name: live-run
description: Running rever for real inside the wayland-mcp sandbox (a nested niri session) and driving it with screenshots, keys, clicks and scrolls. Use whenever you run or launch the app, check a change live, screenshot rever, or run a spike.
---

# Live run

rever runs only inside the `wayland-mcp` sandbox, never on the user's desktop: a crash or a stray
key there lands in the user's session. The wayland-mcp tools are deferred; load them first with
`ToolSearch` (`select:mcp__wayland-mcp__sandbox_start,mcp__wayland-mcp__app_launch,...`).

## Steps

1. **Start the sandbox.** `sandbox_start {width: 1600, height: 1000}`, then `target_select` with
   the target it returns.
2. **Launch.** `app_launch` with `argv: ["<repo>/scripts/run.sh"]`, `cwd: "<repo>"`,
   `env: {"REVER_TIMINGS": "1"}`, the target, `wait_ms: 3000`. `scripts/run.sh` (what `just run`
   calls) builds the release binary and runs it with scratch `XDG_*` dirs under `var/xdg`. Run that
   script, not `just run` with `XDG_CONFIG_HOME` redirected around it, which breaks `mise`; pass
   `REVER_SCRATCH` in `env` for a fresh scratch dir. The script gives rever no D-Bus session;
   `REVER_KEYRING=scratch` starts one with an empty keyring (password `test`), for accounts and file
   dialogs. The diff on the stress fixture is the E0 spike:
   `argv: ["just", "spike"]`.
3. **Wait for it.** `app_logs` shows the build. The app logs to
   `<scratch>/state/rever/rever.<date>.log` (`rever started`, `settings applied`); the spike prints
   `first frame painted: … ms`, then highlight progress, and its colors finish after about 9 s.
4. **Look.** `screenshot {max_dimension: 1600}`; pass `crop` for detail. The host window is scaled
   (1.25), so act in `space: "logical"` coordinates or with the screenshot's `shot_id`.
5. **Focus, then drive.** The window only reloads `settings.toml` when it regains focus; niri
   keeps focus on a lone window, so open a second app (alacritty) and close it to trigger it. The
   workspace holds keyboard focus at launch, so keys work without a click. The nested niri answers
   a client's requests late while no input arrives (a 2 s `wl_display.sync`), so a repaint driven
   by the core (a notice, a reload, maximize) can show seconds late: move the pointer before the
   screenshot. `key` takes
   `observe: {delays_ms: [500]}` and returns a screenshot after the key. Use `scroll` for the wheel
   and `drag` for a selection.
6. **Cover the change.** Every key, click, popover and state the change touches, in both themes
   once the app has a theme switch. Judge against the mockup and `.impeccable.md` (`rever-ui`
   skill), not against the code.
7. **Tear down.** `app_stop`, then `sandbox_stop`. Delete any screenshots you saved outside the
   tool-results folder.

## Reporting

Report the timings from `app_logs`, each screenshot that shows the change, and every rough edge,
however small; the E0 run found the focus bug and a clipped split row this way.
