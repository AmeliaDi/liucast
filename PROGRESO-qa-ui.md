# PROGRESO QA UI — baseline

Date: 2027-01-01. Worktree: `/home/marcy/Desktop/liucast test/wt-ui-qa`. Branch: `ui-qa`.

## Done

- Read coordinator inventory and project rules.
- Built `liucast-app` with Blood 0.0.30.
- Walked the casual native window and Studio Lite on this tree only.
- Recorded reports:
  - `qa/ui-walk.md`
  - `qa/ui-walk-1280x720.md`
  - `qa/ui-issues.md`

## Evidence

- Native X11 1280×720 casual and Lite windows opened from this worktree.
- Hits, titles, resize logs, and source were used. Bitmaps were not opened.
- `cargo test -p liucast-ui --offline --lib`: 45 passed, 0 failed, 3 ignored.
- Headless smoke ran; it is not treated as a native walk.

## Distinctions

- **probado**: native casual controls listed in `qa/ui-walk.md`; Lite mix-strip miswire; 960×540 casual Fuentes collapse; Lite Esc quit.
- **sin probar**: Win32, ARM64, pixel/HiDPI appearance, several Lite chrome items after search owned input, live accented labels.
- **pendiente**: all 48 issues in `qa/ui-issues.md`. Rebuild agents own the fixes.

## Not done

- No production UI edits.
- No push.
- No image analysis.
- User checkout untouched.
- No real-platform emit.

## Issue counts

- Render: 8 (3 blockers)
- Components: 9 (3 blockers)
- Screens: 24 (8 blockers)
- Coordinator: 7 (3 blockers)
- Total: 48 issues, 17 blockers
