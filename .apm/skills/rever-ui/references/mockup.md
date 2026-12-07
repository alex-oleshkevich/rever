# Editing and checking the mockup

`mockups/index.html` is one self-contained page: CSS tokens at the top under
`[data-theme="dark"]` and `[data-theme="light"]`, then the markup, then a script with one state
object `S`, a `render*` function per region and `renderAll()`. `setTheme("light")` switches
themes; `effMode()` is the mode on screen, which differs from `S.mode` in a narrow pane.

## Editing

- Make exact replacements with a short Python script that asserts each old string occurs once
  before replacing it; the file is about 1,900 lines and similar lines repeat.
- Style a component through its own container class. A broad selector written for the settings
  window's User/project switch once squeezed the diff toolbar's Unified/Split buttons out of shape.
- The same change updates the text that describes it in `PLAN.md` and `FEATURES.md`.

## Checking

Serve from the `mockups` directory on port 8791 (8765 belongs to another session) and drive it with
`brr` (`brr prime` prints its guide; each `brr tab <command> --help` lists its flags). Use the brr
MCP tools when the session has them, otherwise the CLI, passing `--tab-id` to every tab command:

```bash
cd mockups && (setsid python3 -m http.server 8791 --bind 127.0.0.1 >/dev/null 2>&1 &)
```

- Launch a `chromium-headless` profile at `http://127.0.0.1:8791/index.html` (`profile_launch`).
- Size the viewport with `emulate` (1440×900), read errors with `console-messages`, look with
  `snapshot`, act with `click` and `press-key`, switch themes with
  `evaluate "setTheme('light')"`, and take a `screenshot` per theme.

1. Exercise every click, key and state the change touches, in both themes, at 1440×900 and at a
   narrow size (1280×800) when panels or split are involved.
2. The console shows no error except the missing favicon.
3. After a token change, run the contrast script from `SKILL.md`.
4. Clean up: `instance_stop` the browser you launched, stop the server by its PID
   (`ss -ltnp 'sport = :8791'`), delete the screenshots.

Open the mockup in the user's browser (`xdg-open mockups/index.html`) only when they ask to see it.
