# xgpui repository instructions

## Scope

This guide applies to repository work. If `AGENTS.local.md` exists in this
checkout, read it before deciding how to handle branches, issues, pull requests,
pushes, merges, or UI app launches. Keep that file excluded from Git.

## Repository map

| Path | Start here for |
| --- | --- |
| `gpui/crates/` | Captured GPUI framework and backend crates. Start in `gpui` for shared behavior, `gpui-platform` for platform selection, and the relevant backend crate for platform or renderer behavior. |
| `extensions/crates/` | xgpui extension libraries. See the [extension crate index](extensions/crates/README.md) for ownership and crate-specific guidance. |
| `apps/xgpui-ext-lab/` | Unpublished native labs, benchmarks, browser demos, and real-window probes. See the [lab guide](apps/xgpui-ext-lab/README.md). |
| `apps/xgpui-ext-lab/labs.toml` and `tools/lab/` | Lab registrations and the launcher that powers the root `just` recipes. |
| `upstream.json`, `tools/release-sync/`, and `docs/upstream/` | Upstream provenance, capture tooling, integration, and generated manifests. Follow the [upstream integration guide](docs/upstream/README.md) when changing these. |
| `pages/` and `.github/workflows/` | Documentation site and CI entry points. Check the relevant workflow for target, feature, and display requirements. |

## Showcasing new UI features

Integrate each new user-visible UI feature into a relevant extension lab in
`apps/xgpui-ext-lab/`. Prefer an existing lab and give the feature a named view
when it needs its own entry. Add a new lab when no existing lab fits. Make the
feature easy to find and try when the lab or view opens.

Register new labs and views in `apps/xgpui-ext-lab/labs.toml`. For a new lab,
also add its launcher recipe to the root `justfile`. Run `just labs check`,
then start `just labs` on a supported platform and confirm the lab and any new
view appear in the menu. After obtaining any required launch approval, launch
the entry from the menu and exercise the feature.

## Validation matrix

Run commands from the repository root. Use `just` to list available recipes.
On Windows, the recipes require Git for Windows Bash on PATH.
While launch approval is pending, continue with headless checks such as
`just labs check`.

| Change | Validation |
| --- | --- |
| Rust logic in an extension crate | Run focused Cargo tests for the affected package with its required features. See the crate README and matching CI workflow for features and prerequisites. |
| Core GPUI or a platform backend | Run focused checks for the affected crate and backend using the Cargo configuration and feature examples in the [upstream guide](docs/upstream/README.md#integrate-and-validate). Check the relevant CI jobs for other targets. |
| Windowing, input, or rendering behavior that needs a live window | Run the applicable `just window-probes <task>` on a supported platform with the required display session, or use the corresponding CI job. Find task names, features, and supported platforms under `window-probes` in `labs.toml`. |
| Lab, view, task, or launcher registration | Run `just labs check`. Run the affected lab or task when the change also affects its behavior. |
| Upstream capture or generated build manifests | Follow the [upstream integration checks](docs/upstream/README.md#integrate-and-validate), including `build-manifests --check`. Run the release-sync tests when changing that tool. |

For a reproducible bug, add or extend a regression check that fails before the
fix. Use a unit test when it can exercise the failure. For a real-window
regression, put the probe in `apps/xgpui-ext-lab/tests/` and register it in
`labs.toml`.

Report what ran, which platforms CI covered, and what remains unverified. Rely
on CI for branch validation. Agents can reproduce and fix bugs on an available
Windows, Linux or macOS machine.

End every PR description with a `## How to test` section that the maintainer
can paste on any of Windows, Linux or macOS. Each has Bash and Git (Git for
Windows Bash on Windows). Give one `bash` command, run from the repository
root, that:

1. fetches `origin` and detaches at `origin/<PR head branch>`,
2. runs the focused tests for the changed crates,
3. opens each changed lab view with `just <lab> <view>`, one after another
   (closing one opens the next), and
4. ends with `; git switch -` so it returns to the previous branch even if a
   step fails.

Follow it with a checklist of what to look for in each view, and note any step
that only applies on some platforms. Omit the lab steps when nothing visible
changed. Keep the section in the PR description, never in a script file, and
update it when later commits change what to test.

## Core GPUI public API review

Track every public API addition or change in non-extension GPUI crates. For
each one, document its purpose, source and serialization compatibility,
migration requirements, and whether it could live in an extension. Complete
authorized implementation and verification, then present each concrete change
for user review before finalizing or releasing it. Implementation approval
does not imply approval of the final public API.

## Releases

Before starting or advancing a release, verify that every repository involved
has no uncommitted or untracked changes. Do not make trial edits in other
repositories, such as xgpui-luma, as part of a release.
