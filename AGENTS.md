# Layover

`docs/design.md` is the spec; the README is the tour. Read the spec section
for whatever you change, and read **Rule one** in it before touching a hack,
the care pass, the wear test or a default.

## Crates

- `layover-core`: config and its defaults, durations, the loosened-value
  check, the state machine (`state.rs`: events in, effects out), holds
  parsing (PipeWire / pactl streams, compositor clients), the line (`feeds.rs`: each
  tool's waybar lamp read into facts and a board row), the lamp, the drawer's
  snapshot, the socket protocol, the waybar reader and the wear cache.
  No Wayland, no GPU.
- `layover-hacks`: the renderer (hack pass, limiter, care pass), the hacks
  as WGSL in `src/hacks/`, the Departure Board's font and cells
  (`board.rs`), and the wear test. No Wayland.
- `layover`: one binary. The daemon (`daemon.rs`, `wayland.rs`, `feeds.rs`
  runs each tool's `bar` command), the saver
  (`saver.rs`: overlay surfaces through smithay-client-toolkit), the CLI and
  the waybar module.
- `layover-lock`: the lock screen, a program of its own. No GPU, no GTK, no
  `unwrap` outside tests, and only `PAM_SUCCESS` may unlock. Uses shared
  `layover-ui` to match `layover-greeter` visually (minus the session picker),
  with optional fault-isolated `layover backdrop` child frames. Never test it on
  the desk you work on or with real PAM: a nested compositor and a stand-in
  `libpam` keep a mistake from locking you out.
- `layover-ui`: shared CPU-only Cairo/Pango auth card, zeroizing password
  buffer, key mapping, suite theme loader, privacy-safe `/sys` Signal Rail, and
  `logind` power guard used by both `layover-lock` and `layover-greeter`.
- `layover-greeter`: the `greetd` Wayland login greeter (`wlr-layer-shell`,
  `Layer::Background` wgpu hacks with CPU/black fallback, `Layer::Top` Cairo
  `layover-ui`, Session & Arch Recovery picker, and `dark_with = "black"`).
  Reads only `/var/lib/lamproom/greeter/`, populated atomically by
  `layover sync-greeter` and the daemon.
- `bar-anchor` is no longer in this repo: it's the shared
  [bar-anchor](https://github.com/Lamproom/bar-anchor) crate, pinned by tag in the root `Cargo.toml`.
  Change it there and move the tag; its `Anchor` JSON must stay
  identical across the apps.
- `layover-board`: the GTK4 layer-shell drawer. Its motion and placement
  are bar-anchor's (`motion`, `stage`), and so is its look (`look`):
  `style.css` styles only Layover's own widgets, with the `@ba_` tokens. Check its
  layout headless with `GDK_BACKEND=broadway layover-board --shot out.png
  snapshot.json [now|hacks|hacks-list|sheet:<id>|history|menu]` (a snapshot is the `snapshot` field of
  a `{"cmd":"board"}` line).

## Build and test

Builds are heavy (wgpu). On Nate's desk run them under `lowprio`:
`lowprio cargo build --workspace --locked`, `lowprio cargo test --workspace
--locked`, `lowprio cargo clippy --workspace --all-targets -- -D warnings`.
`.githooks/pre-push --checks` also runs `cargo fmt --check`, the other
platforms' clippy and `cargo deny check`.

The wear test needs a GPU adapter and over ten minutes, so the push checks
skip it and check `crates/layover-hacks/wear-passed.txt` instead. After any
change to a hack, the renderer or the test, run it for what the failing check
names (`LAYOVER_WEAR_RECORD=1`, see "The wear test" in the spec) and commit
the list. `LAYOVER_SKIP_GPU_TESTS=1` is only for a machine with no adapter.

## Isolation

The desk you work on may run an installed Layover. Point a dev build
elsewhere with `LAYOVER_RUNTIME_DIR`, `LAYOVER_STATE_DIR`,
`LAYOVER_CONFIG_DIR` and `LAYOVER_CACHE_DIR`. `layover saver --hack <id>
--for 20s` shows one hack and exits without touching the daemon.

## The installed copy

This desk runs the released package, `lamproom-layover-bin` from
[Lamproom/pkgbuilds](https://github.com/Lamproom/pkgbuilds), in `/usr/bin`. Releasing
installs it here.

Never copy a build into `~/.local/bin`: a shell would find that one and the
bar the other. Test a build from `target/`, isolated as above.

After an upgrade `systemctl --user restart layover.service`, and `pkill -x layover-board`
if the drawer is open. Leave `layover bar` running: it reconnects by itself.

## Releases

A release is built, published and installed from this desk.

1. Write the release notes in `docs/releases/X.Y.Z.md`, in plain words for
   someone who uses Layover: what they'll notice, not the commits. The
   release publishes them and fails without them.
2. Bump `version` in the root `Cargo.toml` (`cargo update -w` for the lock),
   commit it as `build: X.Y.Z` and push.
3. `git tag vX.Y.Z && git push origin vX.Y.Z`.
4. `lamproom-release` (bar-anchor's `tools/release.sh`) tests, builds the
   archives, publishes them, updates `lamproom-pkgbuilds` and installs the
   package here. What goes in the archives is in `release.toml`; what the
   package installs is in `lamproom-pkgbuilds/apps.toml`.
5. Restart the service and check `layover doctor`.

## Rules

- Rule one is not a style preference. A hack that fails the wear test does
  not ship, and the shipped budget only changes in a commit that explains why.
- New config keys go in `config.rs` defaults, `packaging/examples/config.toml`
  (with the reason and, for a protective value, the warning) and the spec. A
  test fails when the example and the defaults disagree.
- Hands off other programs: Layover reads compositor IPC and PipeWire (with
  `pactl` fallback) and never changes
  their state. The only things it sends are output power, gamma (the night
  light and a black dark), the monitors' brightness (`ddcutil`, off as
  shipped), the user's lock command and the user's own commands.
- The daemon never blocks on the saver or the lock: both are child processes.
  Nor on a monitor: only the `brightness` thread runs `ddcutil`.

## The line's privacy rule

A Departure Board row carries states and counts only, in Layover's own
words. Never copy free text (titles, songs, meeting names, secret names,
task text) from a lamp into a row; `feeds::tests::rows_never_copy_titles`
checks recorded lamps. Fixtures keep personal text replaced.

## When behavior changes

Update in the same commit: `docs/design.md` for a new key, station, hold,
socket message or rule; the README for anything a new user meets; and
`docs/assets/hero.py` when the lamp, a hack or the wear numbers it shows
change, then run `python3 docs/assets/hero.py` to rewrite `hero.svg` (never
edit the SVG by hand).

Commits are conventional, scoped by area: `core`, `state`, `holds`, `hacks`,
`wear`, `feeds`, `saver`, `daemon`, `cli`, `anchor`, `board`, `docs`, `ci`.

## Platforms

The suite targets Linux, Windows and macOS. `platforms` in
`docs/assets/suite.toml` lists where this app builds today, and `planned`
what a port still owes; the pre-push hook holds it to `platforms`.

- Turn the hook on once per clone: `git config core.hooksPath .githooks`.
  It is bar-anchor's `tools/pre-push`, copied verbatim; change it there and
  copy it back, never here. Before a push it checks formatting and runs clippy
  for every platform listed: the one it runs on natively, the others with
  `--target` (needs `rustup target add x86_64-pc-windows-gnu
  aarch64-apple-darwin` and, for crates with C code, `mingw-w64-gcc`). A listed
  platform whose target is missing is skipped with a note. A clippy failure is
  a broken build on that platform: fix it, don't push past it with
  `--no-verify`.
- Code for one platform goes behind `#[cfg(...)]`, helpers included: a
  function only Linux calls is dead code on Windows, and `-D warnings` fails
  the build there.
- A test that needs something one platform has (a Linux-only binary, Unix
  socket behavior, a POSIX shell, a path layout) is gated with `#[cfg(...)]`
  or skips elsewhere.
