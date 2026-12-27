# Linux shell compatibility review for #149

Compared with the epic base `a7e83ea3`. Pending maintainer review.
The working manifests still use the published version numbers. The
[release policy](../RELEASING.md#versioning-policy) requires a **major
xgpui release** for the public AccessKit change.

## Core GPUI

### Window close requests

`Window::request_close(&mut self, cx: &mut App)` is additive. App-drawn
Close buttons can now consult the same veto as native window controls.
The platform hook and the application's callback live in core. An extension
cannot reliably invoke that callback or coordinate nested requests.

- Existing `on_window_should_close` registrations need no changes. A nested
  request is ignored even if the callback installs a replacement. The
  replacement runs on the next request.
- Use `request_close` for user-initiated Close commands and `remove_window`
  for unconditional removal after confirmation. The latter keeps its old
  behavior. Code that previously supplied an extension trait method of the
  same name can qualify the trait call explicitly.
- No serialized data changes. The callback and guard are runtime state.

### AccessKit re-export

Core exposes `gpui::accesskit`, including types used by elements, actions,
platform adapters and accessibility trees. Moving from 0.24.1 to 0.25.2
is **source-breaking** even for consumers without a direct AccessKit
dependency. The newer Unix adapter reports disabled controls correctly.
The shell cannot change AT-SPI state mapping in that adapter.

- Use the GPUI re-export throughout, or update a direct dependency to the
  same compatible AccessKit version. Types from 0.24 and 0.25 are distinct.
- `CustomAction::description` changed from `Box<str>` to `String`.
  `description: "Open".into()` compiles on both versions. Change generic
  setter bounds from `Into<Box<str>>` to `Into<String>` and from
  `Into<Box<[T]>>` to `Into<Vec<T>>` where applicable.
- Replace deprecated `Tree` with `TreeInfo` when targeting 0.25.
- The description remains a string in JSON. The shell introduces no stored
  format. AccessKit added a node property and changed its schema. Consumers
  persisting raw trees should version and test their own payloads.

## Shell and downstream consumers

`ShellOptions::resolved_preferences_for_app(&self, cx: &App)` is additive.
Use it for live headers and previews so X11 text scaling already accounted
for by window DPI is applied only once. The existing `resolved_preferences`
continues to accept standalone desktop snapshots. No public options fields,
trait requirements or serialized settings changed. Resolution belongs in
the shell because core already supplies the effective text scale.

The minimal consumer in the `ShellApp` rustdoc is compile-tested.
An external consumer using the published xgpui 9.0.1 and xgpui-shell 0.9.0
also compiled against the local pair. Explicit boxed action descriptions
failed on the branch with E0308 and passed after the conversion above.
Luma's SDK and XGPUI Lab compiled with the local Cargo patches. Luma's
live shell previews can adopt the new resolver after upgrading the pair.

## Release requirements

- Publish the new core and its matched platform adapters together. Review
  dependents exposing core types for incompatible version bumps. The private
  Wayland output and IME changes do not add public backend API.
- Raise the shell's core minimum to the first release with `request_close`.
  The published 9.0.1 lacks it. The shell exposes core window and entity
  types, so use a new pre-1.0 minor line and upgrade downstream apps together.
- Run Windows and macOS CI against the matched adapters before release.
  Linux checks cannot establish those platforms' native behavior.
