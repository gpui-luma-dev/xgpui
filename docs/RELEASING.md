# Releasing XGPUI

This is the authoritative release guide. Historical publication evidence is kept
in [the publication archive](release-reviews/publishing-history.md); release-specific
reviews live in [release-reviews/](release-reviews/).

A release starts as a **release issue** that shows the whole plan in one place:
what changed, every crate's next version and why, the release notes and the
remaining steps. Everything that changes the repository then lands through
reviewed PRs. The owner approves the release decisions and merges. The agent
publishes the crates and deploys the website through GitHub Actions.

| Step | Who | Result |
| --- | --- | --- |
| 1. Release issue | agent | Change review, versions, notes and checklist; no repository changes |
| 2. Decisions | owner | Version questions answered on the issue |
| 3. Release PRs | agent, owner merges | Versions and pins, website docs, records, merged to `main` |
| 4. Tag and draft record | agent | Release tag on the merged commit and a draft GitHub release |
| 5. Publish crates | agent | Publish crates workflow uploads from the tag and produces verification reports |
| 6. Finish the record | agent | Verification table added and the GitHub release published |
| 7. Deploy the website | agent | Publish documentation workflow deploys the site and the agent verifies it live |

The issue's checklist tracks these steps; the agent ticks items as their PRs
merge. [#338](https://github.com/gpui-luma-dev/xgpui/issues/338) (XGPUI 4.1.0)
is the first release made this way. Use it as the reference for the next one: its
description shows the expected layout, and its **Lessons learned** section is
folded into the rules below.

A small compatible release can take the shorter
[express release](#express-release) path when the owner approves it.

## 1. Release issue — agent

When the owner asks for a release, open an issue titled
`Release: <headline versions> — <main changes>`. Change nothing in the
repository in this step.

- **Baseline:** the most recent **completed** release tag (see
  [Release records](#release-records)). Exclude unfinished or superseded tags.
- **Candidate:** current `main`, recorded by commit. If anything merges to `main`
  before the tag is created, re-run the review and update the issue.
- **Local tests first:** run the full local suite on the candidate before writing
  the rest of the issue: `just test`, `just clippy`, `just pages-check` and
  `git diff --check`. CI doesn't run the GPU pixel and real-window suites, so a
  regression already on `main` can surface only here. On #492 the shader brush
  test had been failing on `main` since the 1.30.2 port; it was found only after
  the release PRs were open, bisected, and fixed in #495 before tagging. Record the host and result in the
  issue. A failure is a release blocker: fix it on `main` (or under the release
  epic) first, then re-run the review on the new candidate.

  Run these checks one at a time, with no other Cargo build running. On #551 the
  first `just test` failed in the shared build with `LNK1104: cannot open file
  'msvcrt.lib'` while `release-check` was linking at the same time; the rerun on
  its own passed. The real-window suites also need an unlocked, interactive
  desktop: on a locked Windows desktop every clipboard call fails, so
  `windows-backend`'s `test_clipboard` fails. Before treating a failure as a
  regression, rerun the suite (`just test --only <suite>`) in the right conditions
  and compare with `main`.
- **Changes:** list every merged PR since the baseline and group the packaged
  changes by crate. Distinguish source changes from README, manifest and test-only
  changes; only packaged content needs a version.
- **Versions:** run the read-only [`release-check`](#tools) against the baseline as
  an input, then give every crate a next version and a reason under the
  [versioning policy](#versioning-policy). Show breaking changes and the
  re-exports that carry them into dependents.
- **Re-exports and pins, by hand:** `release-check` doesn't see a crate whose own
  code is unchanged but whose pinned dependency takes a breaking bump. On #338 it
  reported `xgpui-gamut` unchanged, yet gamut re-exports `xgpui-color`, so color's
  breaking release forced gamut 0.5.0. List every internal requirement the new
  versions no longer satisfy, and every `pub use` of another XGPUI crate.
- **Dependency pins:** list each internal requirement that must rise, and why.
- **Packaged READMEs:** compare every crate README's install snippet with the new
  versions. READMEs ship in the package and drift; #338 found four snippets naming
  versions from earlier releases.
- **Downstream check (recommended):** build xgpui-luma against the candidate and
  run its lab tests. Record what breaks and what had to change. On #338 this found
  two native paragraph bugs (fixed in #336) and eight API breaks before anything
  was published. Don't edit the xgpui-luma checkout itself: `AGENTS.md` forbids
  trial edits in other repositories during a release. Build a disposable snapshot
  of its committed state outside both checkouts instead, and put the patches in
  the snapshot:

  ```sh
  snapshot=/path/to/scratch/luma-downstream   # outside both checkouts
  mkdir -p "$snapshot/.cargo"
  git -C ../xgpui-luma archive HEAD | tar -x -C "$snapshot"
  # $snapshot/.cargo/config.toml: one [patch.crates-io] entry per XGPUI crate,
  # for example  xgpui-color = { path = "/abs/path/to/xgpui/extensions/crates/xgpui-color" }
  cd "$snapshot"
  cargo check --workspace --all-targets
  cargo test -p xgpui-lab
  cargo tree -p xgpui-lab -i xgpui-color --depth 0   # shows the local path if the patch applied
  ```

  List the crates from `cargo metadata --no-deps` in this checkout, excluding
  `xgpui-build` and `xgpui-ext-lab`. Check that xgpui-luma has no `.cargo`
  directory of its own before adding one to the snapshot. Record the xgpui-luma
  commit in the issue.
- **Release notes (draft):** highlights, migration notes per breaking crate, the
  core public API changes with the PRs that approved them, and verification so far.
- **Publish order:** every crate to publish, in dependency order with its new version,
  computed from Cargo metadata.
- **Checklist:** the remaining steps in this guide, plus any release-specific PRs.
  The issue ends with a **Lessons learned** section, filled in after the release
  (see [step 7](#7-deploy-the-website--agent)).

Questions the policy can't settle (for example, whether a technically breaking
change in a core crate takes a major or a minor version) go in a **Decision
needed** section with the options and a recommendation.

## 2. Decisions — owner

Answer the issue's open decisions. The agent records each answer in the issue
and ticks it off.

## 3. Release PRs — agent, owner merges

Work under `issue-<N>/epic`, one PR per concern, each into the epic. GitHub
deletes the epic branch when it merges, so a follow-up after that recreates
`issue-<N>/epic` from `main`.

- **Versions and pins:** crate manifests, dependency requirements (including the
  labs' manifests for breaking versions), [`scripts/release-packages.json`](../scripts/release-packages.json),
  packaged README install snippets and `Cargo.lock`. Before opening it,
  `build-manifests --check` must pass and `release-check` must report every
  changed crate `ready-for-new-version` with no pin problems.
- **Website docs:** `pages/` updated for the coming versions: What's new, crate
  pages, guides for new APIs, and the homepage's Start here subtitles. Leave the
  changes uncommitted until the owner has hosted them locally (`just pages-serve`)
  and approved them. Before the preview, make sure nothing else is listening on
  port 8000: on Windows a second `http.server` can bind the same port, and on #551
  a server left over from the previous release answered with stale pages. Stop the
  preview servers you started once the owner approves. What's new can't name the
  release tag, which is created on the commit that contains it; link the release
  issue and the
  [GitHub releases](https://github.com/gpui-luma-dev/xgpui/releases) list instead.
  Merged, **not deployed**.
- **Records:** a review file in `docs/release-reviews/` when the release needs
  more evidence than the issue holds, and any guide changes.

Run focused checks on each PR into the release epic, including repair PRs. For
an Apple packaging fix, for example, reproduce the failure against the isolated
crate archive and verify the fix there. Run the [local release checks](#validation)
on the assembled epic. Reserve the full cross-platform CI suite for the PR into
`main`. Manually dispatching it on #529 duplicated the automatic run when #530
opened on the same Git tree.

Before opening the epic's PR into `main`, tell the owner which workflows the
changed paths will trigger, the expected workflow and job counts (including
matrix jobs), and which release step they gate. Open the PR and follow its
automatic checks on the latest commit. Link the checks from the release issue.
These checks must pass before merging, subject to the queue-timeout exception below.

If a job times out in the queue, confirm that it received no runner and ran no
steps. Retry only that job once. If it times out in the queue again, record the
job and both attempts in the PR and ask the owner how to proceed. For a macOS
queue timeout, the owner can accept equivalent local results on the same commit
or explicitly waive the missing check. A failed test still blocks the merge.
The owner tests Windows and Linux by hand after the changes reach `main`.

The owner merges into `main`. The repository doesn't allow auto-merge, and the
agent isn't woken when CI succeeds, so the owner tells the agent to merge once CI
is green. The agent re-checks every result before merging.

## 4. Tag and draft record — agent

On the merged commit, **before any upload**:

- Create the remote tag `release-YYYY-MM-DD-COMMIT` (the commit's UTC date and its
  first 12 hex characters) and verify that it resolves to the full commit SHA.
  Each distinct commit gets its own tag; a retry of the same release reuses it.
- Create a **draft** GitHub release on that tag with the issue's title, notes and
  old → new version table. Keep a copy of the title and body for the final record.
- Add the tag and the draft's link to the issue.

## 5. Publish crates — agent

Run **Publish crates** on `main` with the reviewed tag. The Ubuntu 24.04
runner verifies tag ancestry and the commit suffix, then runs the tagged
release tooling tests, preflight and registry packaging checks.

The confirmation defaults to `check`. This validates packaging without credentials
or uploads. Use it to diagnose a packaging failure or test workflow changes.
For publication, enter `publish FULL_COMMIT_SHA` with the SHA verified in step 4.
That run repeats the checks and passes the organization's `CARGO_REGISTRY_TOKEN`
Actions secret only to the upload step.

Linux builds the Linux paths in the archived packages. Review platform-specific
changes using the corresponding PR checks or local builds before tagging.
Linux packaging does not exercise Apple or Windows code paths. Record any gaps
in platform coverage on the release issue.

Once the tag and draft release are verified, the agent dispatches the workflow
from `main` with the reviewed inputs, waits for completion and records the run
link and result on the issue.

```sh
gh workflow run publish-crates.yml --ref main \
  -f tag=release-YYYY-MM-DD-COMMIT \
  -f "confirmation=publish FULL_COMMIT_SHA"
```

Each stage requires the previous stage's report for the same tag. The workflow
uploads JSON reports as the `crates-io-release-<run>-<attempt>` artifact. Publication skips versions already
on crates.io with identical contents, verifies each upload before its dependents
proceed, and stops on an unknown upload outcome.

On failure, inspect the artifact's stage reports and the numbered Cargo logs
alongside each report. The tagged release tool redacts the registry token and
caps each log at 64 KiB. Match the failing command to its log using the report.
For an uncertain upload, check crates.io before retrying. To apply a workflow
fix to an existing tag, dispatch a **new** run from updated `main` with the same
tag and confirmation. Rerunning an old job uses the original workflow.

### Publishing from a local checkout — owner fallback

If the workflow can't publish (no runner becomes available, or the Actions secret
is unavailable), the owner can run the same three stages locally. They are the
stages the workflow runs, with the same reports and the same skip-and-verify
behavior, so a later workflow run or local retry on the same tag picks up where
this one stopped.

- **Host:** use Linux with the [native build dependencies](LINUX-SETUP.md).
  Apply the same platform review as for hosted publication.
- **Source:** any clean, up-to-date checkout that has the release tag. Each stage
  builds from a `git archive` of the tag, not from the working tree.
- **Token:** `release-publish` reads `CARGO_REGISTRY_TOKEN` from its environment.
  Give it to that one command only, from the owner's secret store, and don't
  leave it in the shell, its history or any file. The agent never handles the
  token; the owner runs `release-publish`.

```sh
git fetch origin --tags
just release-preflight --tag release-YYYY-MM-DD-COMMIT
just release-check --tag release-YYYY-MM-DD-COMMIT
just release-publish --tag release-YYYY-MM-DD-COMMIT   # needs CARGO_REGISTRY_TOKEN
```

`release-publish` supplies the `publish FULL_COMMIT_SHA` confirmation from the
tag. Each stage refuses to run without the previous stage's successful report for
the same commit. Reports are written next to the repository, in
`../xgpui-release-artifacts/FULL_COMMIT_SHA/` (`preflight.json`, `check.json`,
`publish.json`, plus a timestamped folder per run). Attach or summarize
`publish.json` on the issue in place of the workflow artifact; step 6 reads it the
same way. Never run a local publish while a Publish crates run for the same tag
is in progress.

**On failure:** keep the tag and draft. Retry the same tag where it's safe; verified
uploads are skipped. Never change an uploaded version's contents or move its tag.
A source fix needs a repair PR, a new commit, a new tag and a new draft. Mark the
old draft superseded and keep its tag.

## 6. Finish the record — agent

After the Publish crates workflow succeeds:

- Read the publish report from the Actions artifact. Every crate must be `published-verified` or
  `already-published` with a registry checksum, and the source SHA must match the
  tag.
- Check the release from a fresh consumer outside the checkout: exact versions from
  crates.io, no repository patches or credentials, building code that uses the new
  APIs. State the host and what it doesn't cover.
- Restore the reviewed notes in the draft, append the
  [verification table](#release-records) and the consumer result, then publish the
  draft and recheck the tag SHA.
- Tick the issue's checklist.

## 7. Deploy the website — agent

The agent dispatches **Publish documentation**
([`pages.yml`](../.github/workflows/pages.yml)) from `main` with
`gh workflow run pages.yml --ref main` and waits for the result. It can run while Publish crates is
still uploading, as on #492, because What's new links the release issue for
publication status. Prefer running it after the upload when the pages announce
versions as available on crates.io. On #338 "deployed" was reported before any
run existed, so before closing the issue the agent confirms all of these:

- a Publish documentation run on the release commit succeeded;
- the latest `github-pages` deployment is that commit;
- the live pages carry the new content (What's new, the homepage and the changed
  guides);
- both gallery Wasm bundles are served.

Then the agent adds the deployment link to the release record and the issue, and
writes the issue's **Lessons learned** section: what worked, what caused friction,
and suggested changes for the owner to decide. Anything durable goes back into
this guide in a docs PR. Close the issue.

## Express release

A shorter path for a small compatible release, used for the first time on
[#561](https://github.com/gpui-luma-dev/xgpui/issues/561) (xgpui-color 0.5.1). It
went from the merged change to a verified publish in about an hour. The owner
approves the express path on the request; the agent proposes it only when all of
these hold:

- one crate, or a few, changes its packaged content;
- nothing breaks, so every new version is compatible with the one it replaces;
- no internal dependency requirement has to rise, and no dependent crate needs a
  new version;
- the website update can wait for a later
  [documentation-only deployment](#documentation-only-publishing).

What stays the same, because the tools and the next release depend on it:

- **Local tests:** `just test` and `just clippy` on the candidate, as in
  [step 1](#1-release-issue--agent). CI doesn't run the GPU pixel and real-window
  suites.
- **`release-check`:** against the baseline, before the bump (the changed crates
  report `version-bump-required`) and after it (`ready-for-new-version`, every
  other crate `unchanged`, no pin problems), with `build-manifests --check`.
- **One bump PR:** commit the version bump on `issue-<N>/epic` and open one PR
  into `main`, covering the crate manifest, `scripts/release-packages.json`,
  packaged README install snippets and `Cargo.lock`. Write "Part of #N", not
  "Closes #N": on #561 a closing keyword would have closed the release issue
  when the bump merged, before anything was published. The owner merges once CI
  is green.
- **Steps 4 to 6:** the tag, draft release, Publish crates run, registry-only
  consumer check and verification table, unchanged. Without the table the
  release isn't a baseline, and the next `release-check` compares against the
  previous one. Check it by running `release-check --epoch` against the new tag,
  which should report every crate `unchanged`.

What changes:

- **Short release issue:** baseline and candidate commits, the local test and
  `release-check` results, the changes since the baseline, the version table
  with reasons, recorded owner decisions, draft notes and a checklist. Skip the
  migration, core API and publish-order sections when they would be empty.
- **No website PR and no deployment:** the site keeps describing the previous
  versions until a documentation-only deployment. Say so in the issue and in the
  release notes, and leave the What's new item unchecked in the issue.
- **No downstream check:** the xgpui-luma build stays optional, as in
  [step 1](#1-release-issue--agent), and needs the owner's OK.
- **Lessons learned:** keep it to a few lines in the issue, then close it.

If the review turns up a breaking change, a pin that has to rise or a dependent
that needs a release, stop and switch to the full flow.

## Versioning policy

- **Patch:** compatible fixes, internal backend changes, packaged documentation and compatible dependency updates.
- **Minor:** new capabilities that preserve supported public APIs.
- **Major:** deliberate breaking changes to supported public APIs.
- **Before 1.0:** use a minor bump for breaking changes or new capabilities; use a patch for compatible fixes, internal changes and packaged docs. State whether a minor release contains breaking changes.
  Cargo treats a pre-1.0 minor bump as incompatible, so a crate that re-exports
  the bumped crate needs its own release before its users see the change. When a
  new capability is compatible, such as an added derive, the owner may choose a
  patch instead. On #561, xgpui-color took 0.5.1 rather than 0.6.0, which would
  have forced new versions of xgpui-gamut and xgpui-media. Record the decision as
  an exception.
- **Dependent crates:** bump only when packaged content or dependency requirements change. Do not automatically propagate a major bump; review whether changed dependency types affect the crate's public API. A crate that re-exports a dependency inherits that dependency's breaking changes.
- **Internal requirements:** use full stable compatible requirements (for example,
  `3.0.0` or `0.4.0`) for XGPUI libraries. Preserve an existing minimum when it
  admits the candidate version; raise it when code needs a newer API or fix.
  Release preparation must not raise compatible minimums just because a
  dependency releases. Exact requirements remain appropriate in registry
  verification fixtures. Upstream helper pins remain unchanged.
  Release tools support full stable caret/default, tilde and exact requirements;
  other syntax requires explicit review.
- **Compatibility review:** inspect removed or renamed APIs, signatures, `#[non_exhaustive]` and exhaustive enum variants, features and minimum supported Rust version. Explain their impact and the proposed version in the issue.
- **Exceptions:** need the owner's decision on the issue, recorded with the compatibility impact in the release notes.

Every changed crate needs a version rationale. Automated checks inform the review;
they don't assign versions.

Public API additions and changes in non-extension GPUI crates are reviewed and
approved individually in their own PRs (see `AGENTS.md`). The release issue lists
them with links to those approvals.

## Documentation-only publishing

Website fixes and improvements can ship without a crate release, tag or version
bump. After the approved `pages/` change merges, the agent dispatches the same
Publish documentation workflow on `main` and verifies the deployment. Keep the
website accurate for currently published crates and don't announce unreleased
APIs as available. A docs-only deployment is not a new release baseline.

Documentation inside a published crate archive is different: shipping its updated
contents requires a new crate version.

## Release records

The GitHub release is the durable record, and `release-check` reads past releases
to find the baseline. Keep the human notes and the old → new table, and append a
separate three-column table containing every mapped crate and its actual result:

```markdown
| Crate | Version | Result |
| --- | --- | --- |
| `crate-name` | VERSION | published-verified |
| `unchanged-crate` | VERSION | already-published |
```

The history checker recognizes exactly `published-verified` and
`already-published` in the third column. Prose or an old/new version table alone
is not enough. Mark abandoned partial releases **incomplete** or **superseded**,
keeping their tags and publication results; never use them as a baseline.

The [maintenance/Parley release](https://github.com/gpui-luma-dev/xgpui/releases/tag/release-2026-11-08-cb66d2b2238b)
shows a complete record: 15 verified new versions, 2 verified skips, a
registry-only consumer, and the full notes with the verification table.

## Tools

Release tooling and its regression tests live in `tools/release-sync` and run
through `just test` on every host. The version source of truth is
[`scripts/release-packages.json`](../scripts/release-packages.json); don't keep a
second current-version table elsewhere.

```sh
# Read-only: changed packages, versions and pins against a baseline and crates.io.
cargo run --locked --manifest-path tools/release-sync/Cargo.toml -- release-check --epoch LAST_COMPLETED_RELEASE_TAG --report ../xgpui-release-artifacts/release-check.json

# The generated root manifest is current.
cargo run --locked --manifest-path tools/release-sync/Cargo.toml -- build-manifests --check

# The release-tooling suite only.
just test --only release-sync
```

`release-check` needs registry access but uploads nothing, and it doesn't compile
or test code. Pass the baseline explicitly: the history parser recognizes only the
verification table above, and a missed baseline can falsely flag unchanged crates.

The local tooling commands (`just release-preflight`, `release-check`,
`release-publish`) wrap `registry-release` in its `plan`, `dry-run` and `publish`
modes. With `--tag` they are the stages the Publish crates workflow runs; see
[Publishing from a local checkout](#publishing-from-a-local-checkout--owner-fallback).
`just release-check --tag` is the packaging stage, not the read-only
`release-check --epoch` comparison above:

- **plan** inspects candidate archives and registry versions, reporting
  `publish-needed`, `already-published` or `version-conflict`. Changed packaged
  contents under an existing version fail the plan.
- **dry-run** also performs registry-backed package and build verification where
  dependencies are available. Dependents of unpublished candidates are verified
  during publishing.
- **publish** requires the `publish FULL_COMMIT_SHA` confirmation, which the `just`
  recipe supplies from the tag, and `CARGO_REGISTRY_TOKEN`.

Existing versions are skipped only after comparing packaged source and normalized
manifests. Generated lockfiles, VCS metadata and publication permissions are
excluded from that comparison; source, resources, README, features and dependency
requirements remain significant.

### Known gaps

These are known holes in the tooling. Cover them by hand until they're fixed:

- `release-check` doesn't flag a crate whose pinned dependency takes a breaking
  bump, or one that re-exports such a dependency.
- No check compares packaged README install snippets with
  `scripts/release-packages.json`.
- `just pages-check` doesn't check relative links in `docs/*.md`.
- `scripts/fixtures/native-package-consumer` pins old exact versions. Step 6's
  fresh consumer replaces it for now.
- `just pages-serve` doesn't detect a server already listening on its port. On
  Windows both bind, and the older one can answer.
- `windows-backend`'s `test_clipboard` reports a locked desktop or a
  non-interactive session as an ordinary assertion failure, not a missing
  prerequisite.

## Validation

Run these on the candidate before opening the release issue (see
[step 1](#1-release-issue--agent)), and again on the epic before the release PRs
merge:

```sh
just test
just clippy
just pages-check
git diff --check
```

`just clippy` runs the same Clippy policy as CI's Build warnings workflow, which
fails on any warning; `just test` doesn't run it. PRs into an epic get no CI, so
without it a lint first shows up on the epic's PR into `main`. On #574 a
`clippy::type_complexity` error in the shell lab failed that PR's first run,
after all the local tests had passed. Run it before opening any epic's PR into
`main`, not only for a release. It checks the current host's code paths;
Windows- and Linux-only code is still covered by CI.

`just test` runs the current host's suites. Use `just test --list` to inspect
coverage, or `just test --only native-libraries` to isolate a failure. CI covers
macOS, Linux and Windows for PRs into `main`. After a push to `main`, the
smoke workflow checks generated manifests and the static site on the integrated
commit. For an explicitly approved direct push that bypasses PR checks, dispatch
the applicable full validation workflows on `main`. The owner's manual Windows
and Linux checks happen on `main`. Use the labs (`just labs`) for graphical checks.
`just pages-check` checks the static website in `pages/`, which is edited by hand. Toolchain and host
prerequisites are in [Local development](https://xgpui.dev/local-development.html#build-prerequisites).

## Website deployment

`.github/workflows/pages.yml` runs on manual dispatch only. It checks `pages/`, builds both demo collections, checks that the bundles exist and uploads `pages/` as is. Internal documentation and tooling are never uploaded.

Select **Settings → Pages → Source: GitHub Actions**. After deployment, repeat the browser checks at `https://xgpui.dev/` and refresh nested URLs directly to catch stale assets.

### Custom domain

Production traffic for `xgpui.dev` was migrated in [issue #61](https://github.com/gpui-luma-dev/xgpui/issues/61) and [PR #64](https://github.com/gpui-luma-dev/xgpui/pull/64) (verified 2026-10-28).

- The repository Pages custom domain is `xgpui.dev`, with **Enforce HTTPS**. The certificate covers `xgpui.dev` and `www.xgpui.dev`.
- Organization ownership is verified by the TXT record at `_github-pages-challenge-gpui-luma-dev.xgpui.dev`. Retain it.
- Apex A records: `185.199.108.153`, `185.199.109.153`, `185.199.110.153`, `185.199.111.153`. `www` is a CNAME to `gpui-luma-dev.github.io`. Preserve unrelated DNS records.
- No `CNAME` file is needed: Actions publishing uses the repository setting.
- `http://xgpui.dev/`, `https://www.xgpui.dev/` and the former project URL `https://gpui-luma-dev.github.io/xgpui/…` redirect to the HTTPS apex, keeping path and query. Keep site links relative so localhost previews also work.

```sh
dig A xgpui.dev +short
dig CNAME www.xgpui.dev +short
dig TXT _github-pages-challenge-gpui-luma-dev.xgpui.dev +short
curl -IL https://www.xgpui.dev/
curl -IL 'https://gpui-luma-dev.github.io/xgpui/examples/extensions/?demo=color&backend=webgl'
```

For rollback, redeploy a known-good commit through the workflow. If removing the domain mapping, change Pages DNS before removing the GitHub custom-domain association, and keep the ownership record. GitHub's [custom domain](https://docs.github.com/en/pages/configuring-a-custom-domain-for-your-github-pages-site/managing-a-custom-domain-for-your-github-pages-site) and [troubleshooting](https://docs.github.com/en/pages/configuring-a-custom-domain-for-your-github-pages-site/troubleshooting-custom-domains-and-github-pages) guides have the details.
