# Crates for rever: checked against the spec

Researched 2026-12-07. Versions, licenses and release dates come from the crates.io API (`max_stable_version` and the record of that version); advisories from a clone of [rustsec/advisory-db] at commit `3fb8d8a` (2026-12-07); stars and activity from the GitHub API. "Deps" is the count of unique transitive normal dependencies on Linux from `cargo tree`.

Method for transitive licenses: a scratch crate depended on the full recommended set below (gpui-kit, tokio, reqwest, rusqlite, tree-sitter with 23 grammars, ACP, rmcp, alacritty_terminal, keyring stores, and the rest). `cargo generate-lockfile` resolved 962 packages with no conflicts (633 on Linux, 519 on macOS, 497 on Windows). `cargo deny check licenses advisories` (cargo-deny 0.20.2, the installed version) ran with the allow-list from `docs/architecture.md` §6 for `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin` and `x86_64-pc-windows-msvc`. Results are in [License gate findings](#license-gate-findings).

The spec is taken from `PLAN.md` §2–§12, `docs/architecture.md` §3–§8 and `FEATURES.md` E0–E23.

## Summary

### Recommended additions

| Crate | Version | License | For |
|---|---|---|---|
| `serde`, `serde_json` | 1.0.229, ≥ 1.0.157 | MIT OR Apache-2.0 | every forge, ACP, store and replay payload; 1.0.157 fixes a stack overflow on untrusted JSON (RUSTSEC-2026-0650) |
| `anyhow` | 1.0.105 | MIT OR Apache-2.0 | the binaries, as AGENTS.md already requires; missing from §7 |
| `tracing-subscriber`, `tracing-appender` | 0.3.23, 0.2.5 | MIT | the log sink the `logging` skill describes: daily files, keep 7 |
| `tempfile` | 3.27.0 | MIT OR Apache-2.0 | atomic writes of `settings.json`, export files and the `0600` token file; scratch dirs in tests |
| `which` | 8.0.7 | MIT | resolving agent and editor commands on Windows, where `std::process::Command` finds `.exe` but not `npx.cmd` |
| `shlex` | 2.0.1 | MIT OR Apache-2.0 | splitting `$EDITOR`/`$VISUAL` (`code -w`) into argv |
| `keyring-core` plus one store per OS | 1.1.0 | MIT OR Apache-2.0 | replaces `keyring` 4.2.0, which its own README now calls a sample wrapper |
| `vte` (direct) | 0.15.0 | Apache-2.0 OR MIT | stripping escape sequences from agent stderr and remote output; already in the tree through `alacritty_terminal`. If the terminal is not approved, use `strip-ansi-escapes` 0.2.1 instead |
| `cargo-packager` (tool) | 0.11.8 | Apache-2.0 OR MIT | E22: AppImage, `.dmg` and WiX MSI from one config |

### Recommended changes to the §7 table

1. **GUI: depend on `gpui-kit` 0.13.0, not `gpui-component`.** `gpui-component` does not bring a platform; opening a window needs `gpui-pre-platform`, which `gpui-kit` re-exports as `application()` together with gpui-base, gpui-component and the Lucide icons.
2. **HTTP: drop `rustls-platform-verifier` as a separate entry.** reqwest 0.13's default `rustls` feature already is rustls + aws-lc-rs + the platform verifier. A per-account custom CA goes through `ClientBuilder::tls_certs_merge`, which builds `Verifier::new_with_extra_roots`.
3. **Secrets: `keyring-core` 1.1.0 with `zbus-secret-service-keyring-store` (Linux, `rt-tokio-crypto-rust`), `apple-native-keyring-store` and `windows-native-keyring-store`.** This is the pure-Rust D-Bus path PLAN §12 asks for, and it reuses the zbus 5 that gpui already brings for accessibility.
4. **Word diff: `similar` 2.7, not 3.2.1,** so rever shares gpui-component's copy (it pins `similar = "2.7"`). Or keep 3.2.1 and accept two copies; see the open questions.
5. **Errors, logs: add `anyhow`, `tracing-subscriber`, `tracing-appender`.**
6. **License gates: `cargo deny check licenses bans advisories sources`**, and settle the allow-list before E3. As written, the gate fails on gpui-kit itself: 0BSD (`enum-iterator`, used by gpui-component), BSL-1.0 (`xxhash-rust`, used by `notify` 9), plus MPL-2.0 build-time tools and unmaintained-crate advisories in the gpui stack.
7. **Minimum versions with fixed advisories:** `tokio` ≥ 1.54.1, `serde_json` ≥ 1.0.157, `url` ≥ 2.5.9, `rustls` ≥ 0.23.46 (transitive), `rmcp` ≥ 3.9.0, `libsqlite3-sys` ≥ 0.39.0 (rusqlite 0.43 uses 0.40).
8. **Agents: ACP protocol v2 is a Preview behind `unstable_protocol_v2`,** and the `speed` config category is behind `unstable_speed_config_category`. PLAN §7 lists both as supported.
9. **Paths: `etcetera` stays, but its `state_dir()` and `runtime_dir()` return `None` on macOS and Windows.** The log directory and the MCP socket need a fallback (data dir and temp dir).

Confirmed as they stand: `rpds`, `tokio`, `reqwest`, `rusqlite` (bundled), `bstr` with the git CLI, `tree-sitter` + `tree-sitter-highlight` 0.27.2, `agent-client-protocol` 5.6.1, `rmcp` 3.12.1, `alacritty_terminal` 0.26.0, `secrecy`, `jsonc-parser`, `notify`, `frizbee`, `jiff`, `thiserror`, `clap`, `insta`, `proptest`, `httpmock`, `cargo-nextest`, `cargo-deny`, `cargo-about`.

### Needs no crate

| Need | Covered by |
|---|---|
| Markdown rendering of forge and agent text | gpui-component's `TextView` (markdown-rs 1.0, GFM). `markdown_raw_html(false)`, `on_link_click` and `image_source` are the sanitizing hooks |
| Link detection | GFM autolink literals in `TextView`; `alacritty_terminal`'s `RegexSearch` in the terminal |
| Clipboard, primary selection | gpui `write_to_clipboard`, `read_from_clipboard`, `write_to_primary` |
| Opening URLs and files, Save as | gpui `open_url`, `open_with_system`, `reveal_path`, `prompt_for_new_path` |
| Reload when the user comes back | gpui `observe_window_activation` |
| `.gitattributes` (`linguist-generated`, `gitlab-generated`) | `git check-attr -z --stdin`, with `--source=<rev>` for the bare cache (git ≥ 2.40) |
| Explorer's file walk | `git ls-files -z` (checkout) or `git ls-tree -r -z` (cache), which also works over ssh |
| `askpass` | std: print the token from the env var; `clap` for the subcommand |
| MCP local socket | tokio `UnixListener` and `windows::named_pipe` |
| Retry and `Retry-After` backoff, `Link` pagination | a loop with `tokio::time::sleep`; header parsing in a few lines |
| Pasted MR URLs | `url`, re-exported by reqwest |
| Cache keys | git object ids are content hashes; SQLite keys by path or URL |
| Unicode width and graphemes | gpui shapes text; `str::floor_char_boundary` (stable since 1.91) cuts long lines; `unicode-width` and `unicode-segmentation` are already in the tree through gpui-component |
| Large text | the core holds `Arc<str>`; gpui-component already uses ropey for its inputs |
| Relative time | the UI shows no timestamps (PLAN §3); `jiff` parses forge RFC 3339 times |
| GitHub GraphQL | query strings and serde structs, as §7 says |
| Bidi and control characters in diffs | std `char` ranges |
| Crash reports | a std panic hook that writes the panic and backtrace through `tracing` |
| Single instance, CLI-to-app handoff | not in the spec |
| macOS GUI environment (`PATH` for git, ssh, agents) | read the login shell's env once at startup, as Zed does |

[rustsec/advisory-db]: https://github.com/rustsec/advisory-db

## GUI and platform services

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| GUI toolkit | `gpui-kit` ([crate][c-kit]) | 0.13.0, pins `gpui-pre =0.3.16` | Apache-2.0 | 2026-12-07 | One dependency for gpui, gpui-platform, gpui-base, gpui-component and assets ([manifest][kit-toml]); re-exports `platform::application` ([lib.rs][kit-lib]). The repo has 22k stars and was pushed today ([repo][gpc-repo]). Deps: 500 | `gpui-component` alone: no platform crate, so no window. Official `gpui` 0.2.2 (2025-10-22, [crate][c-gpui]): gpui-component does not build on it; stays the M0 fallback |
| Markdown for MR descriptions, comments, agent answers | `TextView` in gpui-component | — | — | — | Parses with `markdown` 1.0 (markdown-rs, MIT) using `ParseOptions::gfm()` ([markdown_ext.rs][gpc-mdext]), parses on a background task ([state.rs][gpc-state]), streams with `push_str` | `pulldown-cmark` 0.13.6 ([crate][c-pdc]): a second parser, and two advisories in October 2026 ([RUSTSEC-2026-0414], [RUSTSEC-2026-0433]). `comrak` 1.3.0 (BSD-2-Clause, [crate][c-comrak]): a second parser |
| Sanitizing hostile markdown | `TextView` hooks | — | — | — | `markdown_raw_html(false)` shows raw HTML as text ([text_view.rs][gpc-tv-raw]); with HTML on, its own renderer drops `<script>` and `<style>` ([html.rs][gpc-html]) and nothing runs. `on_link_click` replaces the default `cx.open_url` ([text_view.rs][gpc-tv-link]), so rever can show the full URL first. `image_source` overrides every image load ([text_view.rs][gpc-tv-img]), so remote images (tracking pixels) can be blocked | `ammonia` 4.2.6 ([crate][c-ammonia]): sanitizes HTML for a browser; rever never emits HTML. It also has 10 advisories in its history |
| Clipboard | gpui | — | — | — | `write_to_clipboard`, `read_from_clipboard`, `write_to_primary` on `App` ([app.rs][gpui-app]); gpui-component's `Clipboard` button wraps it ([clipboard.rs][gpc-clip]) | `arboard` 3.7.0 ([crate][c-arboard]): a second clipboard owner next to gpui's on X11 and Wayland |
| Open URL, open file, reveal, Save as | gpui | — | — | — | `open_url`, `open_with_system`, `reveal_path`, `prompt_for_new_path` ([app.rs][gpui-app]). On Linux gpui already uses `open` 5.4.5 (MIT) through `gpui-pre-linux` | `open` 5.4.5 / `opener` 0.9.0 directly ([crate][c-open], [crate][c-opener]): duplicates gpui |
| Link detection in plain text | none | — | — | — | Markdown gets GFM autolink literals; the terminal has `RegexSearch` ([docs][alac-regex]). No other surface shows long free text | `linkify` 0.12.0 ([crate][c-linkify]): add only if commit messages in History need clickable links |
| Refresh on focus | gpui `observe_window_activation` | — | — | — | ([context.rs][gpui-ctx]) Rerun the target's git batch when the window regains focus; works for ssh too, and idle stays free | A repo-wide `notify` watcher: no help over ssh, inotify limits on big repos |
| Single instance | none | — | — | — | Not in the spec. gpui has `on_open_urls` and `register_url_scheme` ([app.rs][gpui-app]) if a `rever://` handoff is ever wanted | `single-instance` 0.3.3 ([crate][c-single]): last release 2021-12-16. `interprocess` 2.4.11 ([crate][c-ipc]): not needed |

[c-kit]: https://crates.io/crates/gpui-kit
[c-gpui]: https://crates.io/crates/gpui
[kit-toml]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/kit/Cargo.toml
[kit-lib]: https://docs.rs/gpui-kit/0.13.0/gpui_kit/
[gpc-repo]: https://github.com/longbridge/gpui-component
[gpc-mdext]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/base/src/text/markdown_ext.rs#L472-L494
[gpc-state]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/base/src/text/state.rs#L195-L233
[gpc-tv-raw]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/base/src/text/text_view.rs#L671-L676
[gpc-tv-link]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/base/src/text/text_view.rs#L222-L240
[gpc-tv-img]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/base/src/text/text_view.rs#L400-L411
[gpc-html]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/base/src/text/format/html.rs#L728
[gpc-clip]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/component/src/clipboard.rs
[gpui-app]: https://docs.rs/gpui-pre/0.3.16/gpui/struct.App.html
[gpui-ctx]: https://docs.rs/gpui-pre/0.3.16/gpui/struct.Context.html
[c-pdc]: https://crates.io/crates/pulldown-cmark
[c-comrak]: https://crates.io/crates/comrak
[c-ammonia]: https://crates.io/crates/ammonia
[c-arboard]: https://crates.io/crates/arboard
[c-open]: https://crates.io/crates/open
[c-opener]: https://crates.io/crates/opener
[c-linkify]: https://crates.io/crates/linkify
[c-single]: https://crates.io/crates/single-instance
[c-ipc]: https://crates.io/crates/interprocess
[alac-regex]: https://docs.rs/alacritty_terminal/0.26.0/alacritty_terminal/term/search/struct.RegexSearch.html
[RUSTSEC-2026-0414]: https://rustsec.org/advisories/RUSTSEC-2026-0414.html
[RUSTSEC-2026-0433]: https://rustsec.org/advisories/RUSTSEC-2026-0433.html

## Core loop, runtime and data

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| Elm loop | our own `update` | — | — | — | As §7 | `crux_core` 0.20.0 (2026-08-07, [crate][c-crux]): built for shells that perform effects. `gpui_tea` 0.1.1 ([crate][c-tea]): 8 recent downloads |
| Persistent collections | `rpds` ([crate][c-rpds]) | 1.2.1 | MIT | 2026-05-15 | `HashTrieMapSync`; 1.8k stars, pushed 2026-10-03. Deps: 13 | `im` 15.1.0: MPL-2.0+ and formally unmaintained ([RUSTSEC-2026-0248]). `imbl` 7.0.2: MPL-2.0+ ([crate][c-imbl]) |
| Runtime | `tokio` ([crate][c-tokio]) | ≥ 1.54.1 | MIT | 2026-10-21 | 1.54.1 fixes an `Interval` race in 1.54.0 ([RUSTSEC-2026-0384]) | — |
| Serialization | `serde`, `serde_json` ([crate][c-serde], [crate][c-sj]) | 1.0.229, ≥ 1.0.157 | MIT OR Apache-2.0 | 2026-07-18, 2026-12-07 | Forge JSON is hostile: 1.0.157 fixes a stack overflow parsing `Value` from untrusted input ([RUSTSEC-2026-0650]) and a `RawValue` validation skip ([RUSTSEC-2026-0649]) | — |
| Errors | `thiserror` (core), `anyhow` (binaries) ([crate][c-te], [crate][c-anyhow]) | 2.0.21, 1.0.105 | MIT OR Apache-2.0 | 2026-09-23, 2026-11-23 | AGENTS.md rule. anyhow ≥ 1.0.103 fixes an unsoundness ([RUSTSEC-2026-0190]) | — |

[c-crux]: https://crates.io/crates/crux_core
[c-tea]: https://crates.io/crates/gpui_tea
[c-rpds]: https://crates.io/crates/rpds
[c-imbl]: https://crates.io/crates/imbl
[c-tokio]: https://crates.io/crates/tokio
[c-serde]: https://crates.io/crates/serde
[c-sj]: https://crates.io/crates/serde_json
[c-te]: https://crates.io/crates/thiserror
[c-anyhow]: https://crates.io/crates/anyhow
[RUSTSEC-2026-0248]: https://rustsec.org/advisories/RUSTSEC-2026-0248.html
[RUSTSEC-2026-0384]: https://rustsec.org/advisories/RUSTSEC-2026-0384.html
[RUSTSEC-2026-0649]: https://rustsec.org/advisories/RUSTSEC-2026-0649.html
[RUSTSEC-2026-0650]: https://rustsec.org/advisories/RUSTSEC-2026-0650.html
[RUSTSEC-2026-0190]: https://rustsec.org/advisories/RUSTSEC-2026-0190.html

## Git, files and paths

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| Git | the git CLI, paths as `bstr` ([crate][c-bstr]) | bstr 1.14.0 | MIT OR Apache-2.0 | 2026-11-18 | As §7 (D5) | `gix` 0.91.0 ([crate][c-gix]): can't serve the ssh path. `git2` 0.21.0: links libgit2, which is GPLv2 with a linking exception ([COPYING][libgit2-lic]) |
| Generated files from `.gitattributes` | `git check-attr -z --stdin linguist-generated gitlab-generated` | git ≥ 2.40 for `--source` | — | — | One call in the same batch, local or over ssh. The bare MR cache has no work tree, so it needs `--source=<head>`, which git learned in 2.40 ([2.40 notes][git-240]); PLAN's minimum is 2.30 | `gix-attributes` 0.38.0 ([crate][c-gixattr]): reimplements git's matching, and needs the blobs fetched first |
| Explorer's whole-repository tree | `git ls-files -z --cached --others --exclude-standard` (checkout) / `git ls-tree -r -z --name-only <rev>` (cache) | — | — | — | Same code for local, ssh and the bare cache; honours `.gitignore` ([git-ls-files]) | `ignore` 0.4.35 ([crate][c-ignore]) and `walkdir`: local disk only, no ssh, no bare repo |
| Watching `settings.json` | `notify` ([crate][c-notify]) | 9.0.0 | CC0-1.0 | 2026-11-21 | Already a gpui-component dependency. Watch the config directory, not the file: editors save by replacing it. Brings `xxhash-rust` (BSL-1.0) unconditionally | `notify-debouncer-full` 0.8.0: coalescing is a timer in the effect runner |
| Atomic writes (`settings.json`, export, `0600` token file) | `tempfile` ([crate][c-tempfile]) | 3.27.0 | MIT OR Apache-2.0 | 2026-03-11 | `NamedTempFile::new_in(dir)` then `persist` ([docs][tempfile-docs]); already in the tree; doubles as the test scratch dir. Resolve a symlinked `settings.json` first, or the rename replaces the user's dotfile link | `atomic-write-file` 0.3.1 (BSD-3-Clause, [crate][c-awf]): one more crate for the same rename |
| Config, state, cache dirs | `etcetera` ([crate][c-etc]) | 0.11.0 | MIT OR Apache-2.0 | 2025-10-28 | One dependency (`home`). `state_dir()` and `runtime_dir()` are `None` on the Apple and Windows strategies ([AppStrategy][etc-docs]), so logs fall back to the data dir and the MCP socket to the temp dir | `dirs` 7.0.0, `directories` 6.0.0: both pull `dirs-sys` → `option-ext`, which is MPL-2.0 ([crate][c-optext]) |
| Store | `rusqlite`, bundled ([crate][c-rusqlite]) | 0.43.0 | MIT | 2026-11-15 | Uses `libsqlite3-sys` 0.40, past the SQLite CVE fixed in 0.39 ([RUSTSEC-2026-0459]). The bundled SQLite is public domain ([sqlite.org][sqlite-lic]); list it in the asset manifest. Deps: 9 | — |

[c-bstr]: https://crates.io/crates/bstr
[c-gix]: https://crates.io/crates/gix
[libgit2-lic]: https://github.com/libgit2/libgit2/blob/main/COPYING
[git-240]: https://github.com/git/git/blob/master/Documentation/RelNotes/2.40.0.adoc
[c-gixattr]: https://crates.io/crates/gix-attributes
[git-ls-files]: https://git-scm.com/docs/git-ls-files
[c-ignore]: https://crates.io/crates/ignore
[c-notify]: https://crates.io/crates/notify
[c-tempfile]: https://crates.io/crates/tempfile
[tempfile-docs]: https://docs.rs/tempfile/latest/tempfile/struct.NamedTempFile.html
[c-awf]: https://crates.io/crates/atomic-write-file
[c-etc]: https://crates.io/crates/etcetera
[etc-docs]: https://docs.rs/etcetera/0.11.0/etcetera/app_strategy/trait.AppStrategy.html
[c-optext]: https://crates.io/crates/option-ext
[c-rusqlite]: https://crates.io/crates/rusqlite
[sqlite-lic]: https://www.sqlite.org/copyright.html
[RUSTSEC-2026-0459]: https://rustsec.org/advisories/RUSTSEC-2026-0459.html

## Forges, network and secrets

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| HTTP and TLS | `reqwest`, default features plus `json`, `stream` ([crate][c-reqwest]) | 0.13.5 | MIT OR Apache-2.0 | 2026-09-08 | In 0.13 the default `rustls` feature is rustls + aws-lc-rs + `rustls-platform-verifier` ([features][reqwest-feat]). The scratch graph has one hyper stack and no `ring`, `openssl-sys` or `webpki-roots`. rustls resolved to 0.23.48, past four October 2026 advisories ([RUSTSEC-2026-0346]). Deps: 108 | `octocrab` 0.55.0, `gitlab` 0.1906.1: three auth, retry and error models (as §7) |
| Custom CA per account | `ClientBuilder::tls_certs_merge` | — | — | — | Merges extra roots into the platform verifier through `Verifier::new_with_extra_roots` ([source][reqwest-certs]); one client per account that sets a CA | A direct `rustls-platform-verifier` 0.7.1 dependency: reqwest already wires it |
| GitHub GraphQL | query strings and serde | — | — | — | About five queries | `graphql_client` 0.16.1 ([crate][c-gqlc]): codegen. `cynic` 3.14.0: MPL-2.0 ([crate][c-cynic]) |
| Retry, `Retry-After`, pagination | a loop in the `Http` client | — | — | — | One retry loop and a `Link` header split | `backon` 1.7.0 ([crate][c-backon]): a crate for one loop |
| Pasted MR URLs | `url` through `reqwest::Url` | ≥ 2.5.9 | MIT OR Apache-2.0 | 2026-11-20 | Already in the tree; 2.5.9 fixes a stack overflow in `Url::origin()` ([RUSTSEC-2026-0592]) | — |
| OS keyring | `keyring-core` ([crate][c-kcore]) + `zbus-secret-service-keyring-store` (Linux), `apple-native-keyring-store`, `windows-native-keyring-store` | 1.1.0; 1.0.1, 1.0.3, 1.1.0 | MIT OR Apache-2.0 | 2026-11-20 | `keyring` 4.x moved the API into `keyring-core` and each store into its own crate; its README tells applications to depend on those directly ([README][keyring-readme]). The zbus store uses zbus 5, which `accesskit_unix` already brings. Enable `rt-tokio-crypto-rust` so the session is encrypted without OpenSSL ([features][zbus-store]) | `keyring` 4.2.0 ([crate][c-keyring]): works through its `v1` feature but hides which store and crypto run. `dbus-secret-service-keyring-store` 1.1.0: links the C libdbus |
| Secret wrapper | `secrecy` ([crate][c-secrecy]) | 0.10.3 | Apache-2.0 OR MIT | 2024-10-09 | Small and stable. Deps: 6 | — |
| `0600` token file fallback | std `OpenOptionsExt::mode(0o600)` with `tempfile` | — | — | — | — | — |

[c-reqwest]: https://crates.io/crates/reqwest
[reqwest-feat]: https://docs.rs/crate/reqwest/0.13.5/features
[reqwest-certs]: https://github.com/seanmonstar/reqwest/blob/v0.13.5/src/async_impl/client.rs
[c-gqlc]: https://crates.io/crates/graphql_client
[c-cynic]: https://crates.io/crates/cynic
[c-backon]: https://crates.io/crates/backon
[c-kcore]: https://crates.io/crates/keyring-core
[keyring-readme]: https://github.com/open-source-cooperative/keyring-rs
[zbus-store]: https://docs.rs/crate/zbus-secret-service-keyring-store/1.0.1/features
[c-keyring]: https://crates.io/crates/keyring
[c-secrecy]: https://crates.io/crates/secrecy
[RUSTSEC-2026-0346]: https://rustsec.org/advisories/RUSTSEC-2026-0346.html
[RUSTSEC-2026-0592]: https://rustsec.org/advisories/RUSTSEC-2026-0592.html

## Text handling

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| Strip escape sequences from agent stderr and remote output | `vte` ([crate][c-vte]) | 0.15.0 | Apache-2.0 OR MIT | 2025-02-02 | A `Perform` impl that keeps `print` and `\n`/`\t` ([docs][vte-perform]) is a few lines, and vte 0.15 is already in the tree through `alacritty_terminal` | `strip-ansi-escapes` 0.2.1 ([crate][c-strip]): one function, but it pins vte 0.14, so the scratch graph had two vte copies. Use it only if the terminal is not approved. `char::is_control` alone leaves `[31m` behind |
| Bidi and invisible characters in diffs and forge text | std `char` ranges (U+202A–202E, U+2066–2069, U+200B–200F) | — | — | — | A review tool must show them; GitHub warns on bidirectional text ([changelog][gh-bidi]) | — |
| Single-line fields (titles, author names) | `char::is_control` filter, length cap | — | — | — | — | — |
| Width, graphemes | already in the tree | — | — | — | gpui-component depends on `unicode-width` 0.2 and `unicode-segmentation` 1 ([manifest][gpc-toml]); gpui does the shaping. Long-line cuts use `str::floor_char_boundary`, stable since Rust 1.91.0 ([std][std-str]) | a direct dependency: nothing in the core measures columns |
| Large files | `Arc<str>` | — | — | — | The diff is read-only; gpui-component already uses `ropey =2.0.0-beta.1` for its inputs ([workspace][gpc-ws]) | `ropey` 1.6.1 ([crate][c-ropey]): last release 2023-10-18, and no edits to make |
| Draft re-anchoring | `similar` ([crate][c-similar]) | 2.7 (3.2.1 is current) | Apache-2.0 | 2026-10-24 (3.2.1) | gpui-component pins `similar = { version = "2.7", features = ["unicode"] }` ([manifest][gpc-toml]); the scratch graph held both 2.7.0 and 3.2.1 | `imara-diff` 0.2.0 ([crate][c-imara]): faster on huge inputs, but drafts map a few lines |
| Fuzzy filter | `frizbee` ([crate][c-frizbee]) | 0.13.0 | MIT | 2026-08-13 | Zero dependencies, MSRV 1.89, pushed 2026-11-18. gpui-component has no matcher of its own; `searchable_list` calls the delegate | `nucleo-matcher` 0.3.1: MPL-2.0. `fuzzy-matcher` 0.3.7: last release 2020-10-04 |
| Time | `jiff` ([crate][c-jiff]) | 1.1.0 | Unlicense OR MIT | 2026-12-02 | `chrono` is now formally unmaintained ([RUSTSEC-2026-0543]); it still arrives through `rmcp` and `schemars`, but rever code never names it. gpui also brings jiff 0.2.46 | `time` 0.3.55: fine, but jiff is already chosen. `humantime`, `timeago`: no timestamps on screen |
| Hashing | none | — | — | — | Git ids are content hashes; std `HashMap` for in-memory maps | `blake3` 1.8.9, `xxhash-rust` 0.8.21 (BSL-1.0), `sha2` 0.11.3: no use for them |

[c-vte]: https://crates.io/crates/vte
[vte-perform]: https://docs.rs/vte/0.15.0/vte/trait.Perform.html
[c-strip]: https://crates.io/crates/strip-ansi-escapes
[gh-bidi]: https://github.blog/changelog/2021-10-31-warning-about-bidirectional-unicode-text/
[gpc-toml]: https://github.com/longbridge/gpui-component/blob/v0.13.0/crates/component/Cargo.toml
[gpc-ws]: https://github.com/longbridge/gpui-component/blob/v0.13.0/Cargo.toml
[std-str]: https://doc.rust-lang.org/std/primitive.str.html#method.floor_char_boundary
[c-ropey]: https://crates.io/crates/ropey
[c-similar]: https://crates.io/crates/similar
[c-imara]: https://crates.io/crates/imara-diff
[c-frizbee]: https://crates.io/crates/frizbee
[c-jiff]: https://crates.io/crates/jiff
[RUSTSEC-2026-0543]: https://rustsec.org/advisories/RUSTSEC-2026-0543.html

## Syntax highlighting

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| Parser and highlighter | `tree-sitter`, `tree-sitter-highlight` ([crate][c-ts], [crate][c-tsh]) | 0.27.2 | MIT | 2026-11-07 | The same `tree-sitter` version gpui-component's optional highlighter uses ([manifest][gpc-toml]), so enabling it later costs no second copy. 27.8k stars, pushed today. `tree-sitter-highlight` deps: 14 | `tree-sitter-language-pack` 2.0.0 ([crate][c-tslp]): mixed grammar licenses behind one label (as §7). gpui-component's own `tree-sitter-languages` feature: highlights per hunk side, which §4 already rules out |
| Highlight queries | the query shipped in each grammar crate; nvim-treesitter (Apache-2.0, [repo][nvim-ts]) where one is missing | — | — | — | Every pick below ships `queries/highlights.scm` and a `HIGHLIGHTS_QUERY`-style const. TypeScript and TSX queries hold only additions; the grammar's `tree-sitter.json` chains JavaScript's (and JSX's) after them ([tree-sitter.json][ts-json]); C++ chains C's the same way | Helix queries: MPL-2.0 ([repo][helix]). Zed's queries: they live in `crates/languages`, which is GPL-3.0-or-later ([Cargo.toml][zed-lang]) |

### Grammar crates

All 23 resolved together against `tree-sitter` 0.27.2 in the scratch crate. Every pick depends on `tree-sitter-language` 0.1 rather than a fixed `tree-sitter`, except `tree-sitter-md`, which requires `tree-sitter` 0.27. "No LICENSE file" means the published crate has a `license` field but no license text; cargo-about then needs a `clarify` entry or the upstream file.

| Language | Crate | Version | License | Last release | Highlight query in crate | LICENSE file in crate | Upstream |
|---|---|---|---|---|---|---|---|
| Rust | `tree-sitter-rust` | 0.24.2 | MIT | 2026-03-27 | yes, `HIGHLIGHTS_QUERY` | yes | [tree-sitter][g-rust] |
| Go | `tree-sitter-go` | 0.25.0 | MIT | 2025-08-29 | yes | yes | [tree-sitter][g-go] |
| Python | `tree-sitter-python` | 0.25.0 | MIT | 2025-09-11 | yes | yes | [tree-sitter][g-py] |
| JavaScript, JSX | `tree-sitter-javascript` | 0.25.0 | MIT | 2025-09-01 | yes, `HIGHLIGHT_QUERY` + `JSX_HIGHLIGHT_QUERY` | yes | [tree-sitter][g-js] |
| TypeScript, TSX | `tree-sitter-typescript` | 0.23.2 | MIT | 2024-11-11 | yes, additions only; prepend JavaScript's | no | [tree-sitter][g-ts] |
| JSON | `tree-sitter-json` | 0.24.8 | MIT | 2024-11-11 | yes | no | [tree-sitter][g-json] |
| YAML | `tree-sitter-yaml` | 0.7.2 | MIT | 2025-10-07 | yes | yes | [tree-sitter-grammars][g-yaml] |
| TOML | `tree-sitter-toml-ng` | 0.7.0 | MIT | 2024-12-03 | yes | no | [tree-sitter-grammars][g-toml] |
| Markdown | `tree-sitter-md` | 0.5.4 | MIT | 2026-10-24 | yes, block + inline; the query says it comes from nvim-treesitter (Apache-2.0) | no | [tree-sitter-grammars][g-md] |
| HTML | `tree-sitter-html` | 0.23.2 | MIT | 2024-11-11 | yes | no | [tree-sitter][g-html] |
| CSS | `tree-sitter-css` | 0.25.0 | MIT | 2025-09-28 | yes | yes | [tree-sitter][g-css] |
| Bash | `tree-sitter-bash` | 0.25.1 | MIT | 2025-12-02 | yes, `HIGHLIGHT_QUERY` | yes | [tree-sitter][g-bash] |
| C | `tree-sitter-c` | 0.24.2 | MIT | 2026-04-22 | yes, `HIGHLIGHT_QUERY` | yes | [tree-sitter][g-c] |
| C++ | `tree-sitter-cpp` | 0.23.4 | MIT | 2024-11-11 | yes, additions only; prepend C's | no | [tree-sitter][g-cpp] |
| Java | `tree-sitter-java` | 0.23.5 | MIT | 2024-12-21 | yes | no | [tree-sitter][g-java] |
| C# | `tree-sitter-c-sharp` | 0.24.0 | MIT | 2026-11-18 | yes | yes | [tree-sitter][g-cs] |
| Ruby | `tree-sitter-ruby` | 0.23.1 | MIT | 2024-11-11 | yes | no | [tree-sitter][g-ruby] |
| PHP | `tree-sitter-php` | 0.25.2 | MIT | 2026-11-19 | yes | yes | [tree-sitter][g-php] |
| Swift | `tree-sitter-swift` | 0.7.4 | MIT | 2026-10-04 | yes | yes | [alex-pinkus][g-swift] |
| Kotlin | `tree-sitter-kotlin-sg` | 0.4.1 | MIT | 2026-05-09 | yes; the query says it is based on nvim-treesitter (Apache-2.0) | yes | [ast-grep][g-kt] |
| Lua | `tree-sitter-lua` | 0.5.0 | MIT | 2026-02-26 | yes | no | [tree-sitter-grammars][g-lua] |
| SQL | `tree-sitter-sequel` | 0.3.13 | MIT | 2026-11-10 | yes | yes | [DerekStride][g-sql] |
| Diff, patch | `tree-sitter-diff` | 0.1.0 | MIT | 2024-10-13 | yes | no | [tree-sitter][g-diff] |

Candidates for slots beyond these 23, all with a highlight query in the crate: `tree-sitter-scala` 0.26.14 (MIT), `tree-sitter-zig` 1.1.2 (MIT, no LICENSE file), `tree-sitter-make` 1.1.1 (MIT), `tree-sitter-containerfile` 0.9.2 (MIT, Dockerfile), `tree-sitter-elixir` 0.3.5 (Apache-2.0), `tree-sitter-proto` 0.6.1 (MIT), `tree-sitter-nix` 0.3.0 (MIT), `tree-sitter-xml` 0.7.0 (MIT), `tree-sitter-dart` 0.3.0 (MIT), `tree-sitter-haskell` 0.24.1 (MIT), `tree-sitter-powershell` 0.26.6 (MIT), `tree-sitter-cmake` 0.7.6 (MIT), `tree-sitter-r` 1.3.0 (MIT).

Rejected: `tree-sitter-kotlin-ng` 1.1.0 ships no queries; `tree-sitter-kotlin` 0.3.8 requires `tree-sitter` < 0.23; `tree-sitter-dockerfile` 0.2.0 requires `tree-sitter` 0.20 and has about 4k recent downloads; `tree-sitter-hcl` 1.1.0 ships no queries.

Trap: nvim-treesitter queries use Neovim-only predicates and directives (`#lua-match?`, `#set!`). Copy them only after checking each predicate against tree-sitter's documented set ([syntax highlighting][ts-hl]).

[c-ts]: https://crates.io/crates/tree-sitter
[c-tsh]: https://crates.io/crates/tree-sitter-highlight
[c-tslp]: https://crates.io/crates/tree-sitter-language-pack
[nvim-ts]: https://github.com/nvim-treesitter/nvim-treesitter
[ts-json]: https://github.com/tree-sitter/tree-sitter-typescript/blob/HEAD/tree-sitter.json
[helix]: https://github.com/helix-editor/helix
[zed-lang]: https://github.com/zed-industries/zed/blob/main/crates/languages/Cargo.toml
[ts-hl]: https://tree-sitter.github.io/tree-sitter/3-syntax-highlighting.html
[g-rust]: https://crates.io/crates/tree-sitter-rust
[g-go]: https://crates.io/crates/tree-sitter-go
[g-py]: https://crates.io/crates/tree-sitter-python
[g-js]: https://crates.io/crates/tree-sitter-javascript
[g-ts]: https://crates.io/crates/tree-sitter-typescript
[g-json]: https://crates.io/crates/tree-sitter-json
[g-yaml]: https://crates.io/crates/tree-sitter-yaml
[g-toml]: https://crates.io/crates/tree-sitter-toml-ng
[g-md]: https://crates.io/crates/tree-sitter-md
[g-html]: https://crates.io/crates/tree-sitter-html
[g-css]: https://crates.io/crates/tree-sitter-css
[g-bash]: https://crates.io/crates/tree-sitter-bash
[g-c]: https://crates.io/crates/tree-sitter-c
[g-cpp]: https://crates.io/crates/tree-sitter-cpp
[g-java]: https://crates.io/crates/tree-sitter-java
[g-cs]: https://crates.io/crates/tree-sitter-c-sharp
[g-ruby]: https://crates.io/crates/tree-sitter-ruby
[g-php]: https://crates.io/crates/tree-sitter-php
[g-swift]: https://crates.io/crates/tree-sitter-swift
[g-kt]: https://crates.io/crates/tree-sitter-kotlin-sg
[g-lua]: https://crates.io/crates/tree-sitter-lua
[g-sql]: https://crates.io/crates/tree-sitter-sequel
[g-diff]: https://crates.io/crates/tree-sitter-diff

## Assistant, processes and the editor

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| ACP client | `agent-client-protocol` ([crate][c-acp]) | 5.6.1 (schema 1.22.0) | Apache-2.0 | 2026-11-25 | Official SDK, pushed today. `SessionConfigOption` and `SetSessionConfigOptionRequest` are stable in v1. The v2 module is "PREVIEW", behind `unstable_protocol_v2`, and the `Speed` category is behind `unstable_speed_config_category` ([v2 docs][acp-v2], [features][acp-feat]). Leave the `process` feature off; spawning goes through rever's helper. Deps: 64 | — |
| MCP server | `rmcp` with `server` and `transport-async-rw` ([crate][c-rmcp]) | 3.12.1 | Apache-2.0 | 2026-12-02 | Official SDK, 4.2k stars. Advisories fixed by 3.9.0 ([RUSTSEC-2026-0462]). Deps: 80 | — |
| MCP local socket and the `rever-cli mcp` bridge | tokio `UnixListener`; `tokio::net::windows::named_pipe` ([docs][tokio-pipe]) | — | — | — | The bridge is two `tokio::io::copy` calls between stdio and the socket; it needs no MCP code | `interprocess` 2.4.11 (0BSD OR Apache-2.0, [crate][c-ipc]): wraps the same two primitives |
| Resolving commands on Windows | `which` ([crate][c-which]) | 8.0.7 | MIT | 2026-12-04 | `Command` only adds `.exe` ([std docs][std-cmd]), so `npx` (`npx.cmd`) and npm-installed agents are not found; `which` searches `PATHEXT` ([docs][which-docs]). One dependency; Zed uses it too ([Cargo.toml][zed-cargo]) | hand-rolled `PATHEXT` search |
| `$EDITOR` / `$VISUAL` with arguments | `shlex` ([crate][c-shlex]) | 2.0.1 | MIT OR Apache-2.0 | 2026-05-17 | Zero dependencies; the quoting advisory was fixed in 1.3 ([RUSTSEC-2024-0006]); Zed uses it ([Cargo.toml][zed-cargo]). Line syntax differs per editor (`+N file`, `file:N`, `-g file:N`), which is a small table in rever | `edit` 0.1.5 (CC0-1.0, [crate][c-edit]): last release 2023-12-17, blocks on the editor, no line numbers. `shell-words` 1.1.1: equivalent; shlex is already common |
| PATH and env of a GUI launch | none | — | — | — | A Dock or desktop launch gets a minimal environment; Zed spawns a login shell and reads its env ([Zed docs][zed-env]). Do the same once in the effect runner | — |
| `GIT_ASKPASS` helper | std | — | — | — | git calls the helper with the prompt as its argument and reads the answer from stdout ([gitcredentials]); `rever-cli askpass` prints the username or the env token | — |

[c-acp]: https://crates.io/crates/agent-client-protocol
[acp-v2]: https://docs.rs/agent-client-protocol-schema/1.22.0/agent_client_protocol_schema/
[acp-feat]: https://docs.rs/crate/agent-client-protocol/5.6.1/features
[c-rmcp]: https://crates.io/crates/rmcp
[tokio-pipe]: https://docs.rs/tokio/latest/tokio/net/windows/named_pipe/index.html
[c-which]: https://crates.io/crates/which
[which-docs]: https://docs.rs/which/8.0.7/which/
[std-cmd]: https://doc.rust-lang.org/std/process/struct.Command.html
[zed-cargo]: https://github.com/zed-industries/zed/blob/main/Cargo.toml
[c-shlex]: https://crates.io/crates/shlex
[c-edit]: https://crates.io/crates/edit
[zed-env]: https://zed.dev/docs/environment
[gitcredentials]: https://git-scm.com/docs/gitcredentials
[RUSTSEC-2026-0462]: https://rustsec.org/advisories/RUSTSEC-2026-0462.html
[RUSTSEC-2024-0006]: https://rustsec.org/advisories/RUSTSEC-2024-0006.html

## Terminal panel

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| PTY, ConPTY, VT parsing, grid, scrollback, selection | `alacritty_terminal` ([crate][c-alac]) | 0.26.0 | Apache-2.0 | 2026-04-06 | One crate for all of E23: `tty` opens a PTY or ConPTY ([tty docs][alac-tty]), `Term` holds the grid, scrollback and selection, `RegexSearch` finds URLs. Alacritty has 66.5k stars and was pushed 2026-12-06. Deps: 33, all permissive in the scratch run. Zed builds on it too, but on its own fork at a git rev ([Cargo.toml][zed-cargo]), so rever's crates.io version is the upstream one | `portable-pty` 0.9.0 (MIT, 2025-02-11) plus `vte` 0.15.0: rever would write the grid, scrollback and selection. `termwiz` 0.23.3 (MIT, 2025-03-20): a TUI toolkit, not a terminal state model. `wezterm-term`: not on crates.io. `libghostty-vt` 0.2.2 (MIT OR Apache-2.0, 2026-09-28, [crate][c-ghostty]): needs Zig 0.17 on `PATH` and fetches Ghostty's source at build time, its handles are `!Send`, it is pre-1.0, and it has no PTY ([README][ghostty-readme]) |

[c-alac]: https://crates.io/crates/alacritty_terminal
[alac-tty]: https://docs.rs/alacritty_terminal/0.26.0/alacritty_terminal/tty/index.html
[c-ghostty]: https://crates.io/crates/libghostty-vt
[ghostty-readme]: https://github.com/uzaaft/libghostty-rs

## Settings, logs and crashes

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| `settings.json` and `keymap.json` with comments | `jsonc-parser` with `serde` and `cst` ([crate][c-jsonc]) | 0.34.2 | MIT | 2026-12-04 | The `cst` module edits a value in place and keeps comments and formatting ([cst docs][jsonc-cst]); dprint's parser, 4.1M recent downloads. Deps: 7 | `json5` 1.3.8: loses comments on write. `json-strip-comments` 3.1.3 (Apache-2.0): read-only. `serde_jsonc` 1.0.108: last release 2023-10-30 |
| Log sink | `tracing-subscriber` + `tracing-appender` ([crate][c-tsub], [crate][c-tapp]) | 0.3.23, 0.2.5 | MIT | 2026-03-13, 2026-04-17 | `RollingFileAppender::builder().rotation(Rotation::DAILY).filename_prefix("rever").filename_suffix("log").max_log_files(7)` gives `rever.YYYY-MM-DD.log` and keeps 7, as the `logging` skill asks ([Builder docs][tapp-docs]); `non_blocking` gives the background thread and the guard. tracing-subscriber ≥ 0.3.20 fixes ANSI log poisoning from logged user input ([RUSTSEC-2025-0055]) | `file-rotate` 0.9.0, `rolling-file` 0.2.0, `logroller` 0.1.12: tracing-appender already covers daily rotation and retention |
| Panics | std `panic::set_hook` + `std::backtrace` → `tracing::error!` | — | — | — | A GUI on Windows has no stderr; the log file is where a bug report starts | `human-panic` 2.0.8 ([crate][c-hp]): prints to stderr and writes a report to the temp dir. `sentry` 0.49.6: a hosted service, and data leaves the machine |
| Native crashes (GPU driver, FFI) | deferred | — | — | — | Only if panic logs prove too little | `crash-handler` 0.8.1 + `minidumper` 0.11.0 (MIT OR Apache-2.0, Embark, [docs][crash-docs]): the pair Zed uses ([Cargo.toml][zed-cargo]); a second process and minidump handling |

[c-jsonc]: https://crates.io/crates/jsonc-parser
[jsonc-cst]: https://docs.rs/jsonc-parser/0.34.2/jsonc_parser/cst/index.html
[c-tsub]: https://crates.io/crates/tracing-subscriber
[c-tapp]: https://crates.io/crates/tracing-appender
[tapp-docs]: https://docs.rs/tracing-appender/0.2.5/tracing_appender/rolling/struct.Builder.html
[c-hp]: https://crates.io/crates/human-panic
[crash-docs]: https://docs.rs/crash-handler/0.8.1/crash_handler/
[RUSTSEC-2025-0055]: https://rustsec.org/advisories/RUSTSEC-2025-0055.html

## Testing

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| Snapshots | `insta` ([crate][c-insta]) | 1.49.0 | Apache-2.0 | 2026-10-03 | As §7; 3k stars, pushed 2026-12-06 | — |
| Property tests | `proptest` ([crate][c-proptest]) | 1.12.0 | MIT OR Apache-2.0 | 2026-10-10 | As §7 | — |
| Forge HTTP fakes | `httpmock` ([crate][c-httpmock]) | 0.9.0 | MIT | 2026-10-20 | Its `record` feature records real responses and plays them back ([docs][httpmock-docs]), which is how `rever-testkit`'s recorded forge JSON gets made; pushed 2026-11-09 | `wiremock` 0.6.5 ([crate][c-wiremock]): no recording, last push 2025-08-24. `mockito` 1.7.2: no recording |
| Scratch dirs | `tempfile::TempDir` | 3.27.0 | MIT OR Apache-2.0 | 2026-03-11 | Same crate as the atomic writes | `assert_fs` 1.1.4: assertion helpers rever's tests don't need |
| Runner | `cargo-nextest` ([crate][c-nextest]) | 0.9.152 | Apache-2.0 OR MIT | 2026-11-13 | As §7 | — |
| Mutation check | the manual check in the `testing` skill | — | — | — | — | `cargo-mutants` 27.1.0 (MIT): automates it; worth a look once there are many critical decisions |
| Real sshd test | a container started by a `just` recipe | — | — | — | — | `testcontainers` 0.28.0: a Docker client crate for one optional test |

[c-insta]: https://crates.io/crates/insta
[c-proptest]: https://crates.io/crates/proptest
[c-httpmock]: https://crates.io/crates/httpmock
[httpmock-docs]: https://docs.rs/httpmock/0.9.0/httpmock/
[c-wiremock]: https://crates.io/crates/wiremock
[c-nextest]: https://crates.io/crates/cargo-nextest

## License, notices and release tooling

| Need | Pick | Version | License | Last release | Why | Rejected alternatives |
|---|---|---|---|---|---|---|
| License, ban, advisory gate | `cargo-deny` ([crate][c-deny]) | 0.22.3 | MIT OR Apache-2.0 | 2026-12-03 | Run `check licenses bans advisories sources`; the advisories check would have caught every finding below ([config docs][deny-cfg]) | `cargo-audit`: advisories only |
| Notices file | `cargo-about` ([crate][c-about]) | 0.9.3 | MIT OR Apache-2.0 | 2026-10-26 | As §7 ([docs][about-docs]). Needs `clarify` entries for the grammar crates that ship no license text, plus manifest entries for SQLite (public domain), the Lucide icons (ISC, `LICENSE-LUCIDE` in `gpui-kit-assets`) and nvim-treesitter-derived queries (Apache-2.0) | — |
| Packages (E22) | `cargo-packager` ([crate][c-packager]) | 0.11.8 | Apache-2.0 OR MIT | 2025-11-27 | One config produces `.AppImage`, `.dmg`, `.deb` and a WiX `.msi` ([README][packager-readme]); pushed today. A build tool, not shipped | `cargo-bundle` 0.12.0: makes a macOS `.app` but no `.dmg`, and its MSI support is experimental ([README][bundle-readme]). `cargo-wix` 0.3.9: MSI only |

[c-deny]: https://crates.io/crates/cargo-deny
[deny-cfg]: https://embarkstudios.github.io/cargo-deny/checks/licenses/cfg.html
[c-about]: https://crates.io/crates/cargo-about
[about-docs]: https://embarkstudios.github.io/cargo-about/
[c-packager]: https://crates.io/crates/cargo-packager
[packager-readme]: https://github.com/crabnebula-dev/cargo-packager
[bundle-readme]: https://github.com/burtonageo/cargo-bundle

## License gate findings

`cargo deny check licenses` on the scratch crate, with the §6 allow-list, failed on six crates. None of them is a rever choice; all come through gpui-kit or `notify`.

| Crate | License | Path | Linked into the binary | Suggested handling |
|---|---|---|---|---|
| `enum-iterator` 2.3.0, `enum-iterator-derive` 1.5.0 | 0BSD | `gpui-component` | yes | Allow 0BSD: it is public-domain-equivalent and asks less than MIT ([SPDX][spdx-0bsd]) |
| `xxhash-rust` 0.8.21 | BSL-1.0 | `notify` 9.0.0 (unconditional) | yes | Allow BSL-1.0: no attribution needed in binary distributions ([SPDX][spdx-bsl]) |
| `option-ext` 0.2.0 | MPL-2.0 | `gpui-kit-assets` → `rust-embed` (`interpolate-folder-path`) → `shellexpand` → `dirs` 6 → `dirs-sys` | no, it runs inside the `rust-embed-impl` proc macro | A per-crate exception, noted as build-time only |
| `cbindgen` 0.28.0 | MPL-2.0 | build-dependency of `gpui-pre-apple` on macOS and iOS | no, it generates headers at build time | A per-crate exception, noted as build-time only |
| `dwrote` 0.11.5 | MPL-2.0 | `zed-font-kit`, under `cfg(target_family = "windows")` | no: `cargo tree` finds `zed-font-kit` on no Windows target and `dwrote` on no target at all | A false positive in cargo-deny 0.20.2; re-run on 0.22.3, else a documented exception |

`cargo deny check advisories` found no vulnerabilities, only unmaintained crates, all transitive: `chrono` ([RUSTSEC-2026-0543], via `rmcp` and `schemars`), `instant` ([RUSTSEC-2024-0384]) and `paste` ([RUSTSEC-2024-0436]) via gpui-component, `ttf-parser` ([RUSTSEC-2026-0192]) via `cosmic-text` on Linux, and `zvariant`, `zbus_names`, `zvariant_derive` ([RUSTSEC-2026-0370]) via `accesskit_unix`. Each needs an `ignore` entry with a reason until gpui-kit moves.

Duplicates worth knowing: `similar` 2.7.0 and 3.2.1, `vte` 0.14.1 (from `strip-ansi-escapes`) and 0.15.0, `jiff` 0.2.46 (gpui) and 1.1.0, `zbus` 5 (accesskit) and 6 (`notify-rust` in gpui-pre-linux). Only the first two are rever's to fix.

[spdx-0bsd]: https://spdx.org/licenses/0BSD.html
[spdx-bsl]: https://spdx.org/licenses/BSL-1.0.html
[RUSTSEC-2024-0384]: https://rustsec.org/advisories/RUSTSEC-2024-0384.html
[RUSTSEC-2024-0436]: https://rustsec.org/advisories/RUSTSEC-2024-0436.html
[RUSTSEC-2026-0192]: https://rustsec.org/advisories/RUSTSEC-2026-0192.html
[RUSTSEC-2026-0370]: https://rustsec.org/advisories/RUSTSEC-2026-0370.html

## Open questions for the user

All nine were decided on 2026-12-07; the outcomes are in PLAN.md §14 (Crate research).

1. **Allow-list.** Add 0BSD and BSL-1.0 to the §6 list (gpui-component and `notify` need them), or keep the list and add per-crate exceptions? And accept build-time-only MPL-2.0 (`cbindgen`, `option-ext`) as documented exceptions?
2. **git minimum.** Raise it from 2.30 to 2.40 so `git check-attr --source` reads `.gitattributes` in the bare MR cache, or keep 2.30 and add `gix-attributes`?
3. **Raw HTML in forge markdown.** GitHub descriptions often use `<details>` and `<img>`. Render them through `TextView`'s limited HTML renderer, or show them as text with `markdown_raw_html(false)`? Either way, block remote images or load them through the core's HTTP client with a size cap?
4. **ACP v2.** Enable the Preview `unstable_protocol_v2` feature, or ship v1 only until v2 is stable? Same for the `speed` category.
5. **New crates to approve:** `which`, `shlex`, `tempfile`, `tracing-subscriber`, `tracing-appender`, `anyhow`, `serde`/`serde_json`, `keyring-core` and its three store crates, direct `vte`; and `cargo-packager` as a release tool.
6. **`similar`.** Use 2.7 to share gpui-component's copy, or keep 3.2.1 and carry two?
7. **Terminal editors.** When `$EDITOR` is vim or helix, open it in a new terminal tab, or use only `$VISUAL` and GUI editors?
8. **Native crash dumps.** Panic-hook logs only for v1, or add `crash-handler` + `minidumper`?
9. **PLAN §1 vs §12 on Zed's queries.** §1 allows "Zed's tree-sitter queries", §12 says not from Zed. Zed's queries sit in `crates/languages`, licensed GPL-3.0-or-later, so §1 should probably drop them.
