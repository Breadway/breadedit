# AGENTS.md: Repo hygiene

Scope: branching, remotes and safety. The design is in [README.md](README.md).

## Branches

Single trunk: `main`. Use short-lived `feature/x` or `fix/x` branches, open a
pull request on GitHub, and delete the branch once merged.

## Remotes

- `origin`: GitHub (`Breadway/breadedit`). The primary: push and open PRs here.
- `forgejo`: `git.breadway.dev/Breadway/breadedit`. The secondary copy. Do not
  merge PRs there: work merged only on a mirror can be overwritten.

Issues are tracked on breadboard under the key `BOS`.

Every PR description needs a closing line naming its card, such as
`Part of BOS-148`. Breadboard uses it to show the PR and issue as one; a plain
mention or a comment with the URL does not link them.

## Safety

- Tests only touch files they made themselves, in a temporary folder. Never run
  a copy, move or delete against the user's own files.
- Test windows in a private headless session, not in a live one.

## Don't

- Don't embed credentials in remote URLs.
