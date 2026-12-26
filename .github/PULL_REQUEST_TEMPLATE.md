## Summary

Describe what changed and why in 1-3 short bullets.

## Licence boundary check

- [ ] No code from `app/` (GPL-3.0-only) was moved into `core/`, `src/`, `broker/`, or `cli/` (Apache-2.0).
- [ ] No secret values, passwords, or role tokens appear in logs, error messages, tests, or CLI arguments.
- [ ] Docs and UI text use plain short English (no em dashes).

## Verification

Paste the commands you ran and their results:

- [ ] `sh scripts/check.sh` (or relevant subset)
- [ ] Main window changes looked at with `app/slint/dev/fakemain.py shots` (if applicable)
- [ ] Popup changes checked with `app/slint/dev/fakecore.py check` (if applicable)
