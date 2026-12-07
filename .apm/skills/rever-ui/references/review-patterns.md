# Review patterns: taken, refused, held back

From the survey of 15 review tools in `docs/research/review-ui-patterns.md` (sources there). The
user took every gap below ("take all gaps"); read this before adding or dropping a review feature.

## Taken (PLAN D14)

| Pattern | From | Where it lives |
|---|---|---|
| Submit popover lists every pending draft with its `file:line`, outdated ones in amber; Submit shows the draft count | Gerrit, GitHub, GitLab, Graphite, Phorge | Submit popover |
| Comment now or add to the review, per comment | GitHub, GitLab | composer: Add to review (primary), Comment now |
| Compare any two pushes, hiding rebase-only changes (git 2.38+, else a plain push-to-push diff) | Gerrit, GitLab, Graphite, Reviewable, Phorge | History: check two pushes; right-click a push |
| Next/previous unresolved thread or draft, plus "Go to thread…" in the palette | Gerrit, GitLab, Phorge, Reviewable | `Shift-N` / `Shift-P` |
| File-level comments, per forge capability | GitHub, GitLab, Gerrit, Reviewable | right-click a file |
| Split falls back to unified in a narrow pane | Zed, Phorge, VS Code | the toolbar shows the mode on screen |
| Marking viewed collapses the file; "Hide viewed files" | GitHub, GitLab, VS Code | `v`, the palette, a status-bar filter |
| Hidden whitespace shown in the status bar | GitHub, Tower | status bar, click to undo |
| An assistant answer becomes a draft only by the user's action | Graphite, Copilot | "Draft comment" on hover |
| `?` shortcut sheet; single-letter keys can be turned off | GitHub, GitLab, Gerrit | `?`, Settings → Diff |
| Generated files from `.gitattributes` (`linguist-generated`) | GitHub, GitLab, Graphite | collapsed by default |
| Every file in one scrolling diff, Overview first, commits since your last review | GitHub, GitLab, Gerrit, Phorge | the diff view, History |

## Refused

| Pattern | Seen in | Why |
|---|---|---|
| Opening or scrolling past a file marks it viewed | JetBrains, Gerrit option | in one scrolling diff the mark would mean nothing |
| One file at a time on large changes | GitHub, Reviewable | a renderer limit; rever meets PLAN §8 instead |
| An assistant that approves or posts | GitLab Duo, Copilot | the reviewer owns the review (D4) |
| Publishing drafts made outside rever | GitLab `bulk_publish` | rever lists what it will post first |
| Banners for state changes | Graphite | the action goes in History and the palette |
| Handing a comparison to an external tool | Tower | every comparison stays in the review surface |

## Held back

- Comments on lines outside the forge's hunks are off on every forge (D16). GitHub's website
  allows them, but its API answers 422. Turn one on only once the forge's API is seen to accept it.
