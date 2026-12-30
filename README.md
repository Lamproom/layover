<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Lamproom/brand/main/lockups/layover-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/Lamproom/brand/main/lockups/layover-light.svg">
    <img alt="Layover" src="https://raw.githubusercontent.com/Lamproom/brand/main/lockups/layover-dark.svg" height="64">
  </picture>
</p>

<p align="center">
  <img src="docs/assets/hero.svg" width="100%" alt="A dark desktop under a floating Gantry bar of frosted pills. In a terminal, layover wear has measured Night Mail and Signal Lamps: each run&#x27;s average level, brightest frame, longest lit dwell, hottest area and flashes, and both pass. The arrow in the bar slides out the quiet lamps, and a click on the dim moon among them springs the Layover drawer out of it. Now says Armed, saver after 15m, lock with the dark, screens off after 1h, with the idle line drawn to scale, nothing holding it, holds of 30m to 4h, and the hacks up next as pictures, Night Mail first, with Start saver now and Skip. Hacks is a gallery under a search box, filter chips (All 47, In rotation 46, Off 1, Starred 1 and the families), Measure and Audition: each card a picture of the hack with its family, passes, a star and a switch; Night Mail is up next, Frost Aurora is switched off and dimmed, Signal Lamps is starred. History shows today as a strip (dark overnight, the saver held while a microphone was recording, the saver at lunch, then the lock and the dark) and what the line did and why. Back on Now, Start saver now closes the drawer and the saver fades in over the whole screen, bar included: a dim mail train with lit windows crosses dark hills while the moon climbs over drifting stars and signal lamps. It hands off through black to Signal Lamps, soft red, green, amber and frost lamps drifting out of focus. The mouse moves and the saver is gone at once. In the terminal layover hold 1h says held by you for 1h more and brings the moon out into the bar, red with 1h beside it; layover release sends it back behind the arrow.">
</p>

<!-- docs -->
<p align="center"><a href="https://lamproom.github.io/layover/"><b>Docs</b></a>: setup, every command and every config key, on one page.</p>
<!-- /docs -->

<p align="center">
  <b>A screensaver for Wayland that looks after your monitor.</b><br>
  GPU hacks on overlay layer surfaces, an idle line that runs saver, lock and dark,<br>
  and a lamp in your bar that says why the screen did what it did.
</p>

<p align="center">
  <a href="https://github.com/Lamproom/layover/releases/latest"><img src="https://img.shields.io/github/v/release/Lamproom/layover?color=88c0d0&amp;label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/burn--in-tested%20every%20release-88c0d0" alt="Burn-in tested, every release">
  <img src="https://img.shields.io/badge/Arch%20%2B%20Hyprland%20first-Linux%20%C2%B7%20Wayland-a3be8c" alt="Arch and Hyprland first; Linux with Wayland">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-b48ead" alt="MIT license"></a>
</p>

A layover is the rest a train crew takes between runs. Layover is what your
desk does between yours. [Switchyard](https://github.com/Lamproom/switchyard)
dispatches your work, [Roundhouse](https://github.com/Lamproom/roundhouse)
says whether the machine is fit to run it, and Layover looks after the screen
while you're away.

Layover is early. It runs on niri and Hyprland every day; sway has the
protocols it needs and is only tested headless. The hacks also run as a saver
on Windows and macOS. `docs/design.md` is the spec.

## Why

xscreensaver is an X11 program. Under Wayland it can't tell when you're idle
and can't lock, so most Wayland desks run hypridle, a shell script and a
lock screen, and the screen just goes black. Layover brings the hacks back,
draws them with the GPU across every output as one picture (a Samsung G9
split into two outputs gets one 32:9 scene), and treats your panel like an
OLED it has to look after.

## Rule one

Every hack wears the panel evenly, gently and briefly.

1. **Nothing holds still.** A lit pixel changes within 20 seconds, and the
   whole frame slowly orbits.
2. **Dim by default.** No subpixel above 60%, and a limiter holds the
   frame's average under 12%.
3. **Share the load across subpixels.** Colors turn through the color wheel
   every 6 minutes so red, green and blue age together, and white is capped.
4. **Take turns, then rest.** Hacks hand off every 10 minutes, and the run
   ends with the screens off.
5. **Measured, not eyeballed.** Every hack passes a wear test before it
   ships: an hour rendered headless, light added up per pixel, checked against
   the budget. A hack that changed since it passed can't be released.
6. **Safe defaults, honest warnings.** You can change any limit. The shipped
   config says why each exists, and `layover check` and the lamp list every
   value you've loosened.

## The idle line

| After | What happens |
| --- | --- |
| 15 minutes idle | A hack starts. Any key, click or real pointer movement dismisses it. |
| 1 hour idle | The session locks and the screens turn off. |

While a lock screen is up and the screens are on, they turn off after a
minute: a lock screen doesn't move. Both timings go down to 1 minute or off.
The session also locks before the machine sleeps and when something runs
`loginctl lock-session`.

`layover lock` locks now. `layover dark` turns the screens off now, until the
next key or mouse move; on a shortcut, `layover dark --delay 600ms` gives you
time to take your hand off the mouse.

When something goes wrong, Layover tries again and says so. A saver that dies
is started again, a lock that doesn't come up is run again and never counts
as locked, a lock screen that crashes is replaced at once so you can still
unlock, and a monitor that wakes itself in the dark is turned off again.
While one of them keeps failing the moon turns amber or red (see [the lamp](#the-lamp)) and its tooltip says which.

Some monitors drop their link in standby and come back as if replugged,
which a compositor can take badly: on Hyprland 0.57 one such wake can close
every open window. `dark_with = "black"` under `[line]` keeps those screens
on and shows black instead, lock screen included, at the cost of the
monitor never sleeping. Where it can't (no gamma control, or another
program holds it) the screens turn off as usual. Where nothing can darken
them at all, the saver comes back and the moon says why.

niri has no protocol for turning the screens off, so there Layover asks niri
itself (`niri msg action power-off-monitors`). `dark_command` and
`wake_command` do the same for any other compositor.

Some things hold the line: a window keeping the screen on (a video), an app
recording from a microphone (a call), Logbook on air, a meeting about to
start on Timetable (the saver only), and `layover hold`. Playing audio holds
only the dark, so music never leaves a still desktop on the panel: the saver
runs instead. Audio never holds the lock, and never keeps a lock screen lit:
with the shipped settings a desk with music on locks after an hour and its
screens go off a minute later. Set `lock = "off"` or a later `dark` if you
listen for longer. Idle inhibitors from windows that hold one all the time
(T3 Code's) are ignored on Hyprland, which says which window holds one; on
other compositors every inhibitor holds the line, and the drawer can only say
that an app keeps the screen on, not which.

## The line

Layover reads the other tools on the desk from the lamps they print for
waybar ([Timetable](https://github.com/Lamproom/timetable),
[Switchyard](https://github.com/Lamproom/switchyard), Waybill,
[Signal Box](https://github.com/Lamproom/credential-broker),
[Roundhouse](https://github.com/Lamproom/roundhouse),
[Tablet](https://github.com/Lamproom/tablet),
[Logbook](https://github.com/Lamproom/logbook),
[Tannoy](https://github.com/Lamproom/tannoy)). Whichever are
installed:

- **Hold the saver.** Logbook on air holds everything; a meeting about to
  start holds the saver.
- **Cheap mode.** While Switchyard builds on its main line or Roundhouse
  warns about heat, the saver draws at half rate, half size and three
  quarters of the brightness, and says so on the lamp.
- **The Departure Board.** A hack you can read from across the room: a row
  per tool with its state ("MEETING IN 7M", "33 TASKS WAIT ON YOU", "AGENT
  ASKS FOR A KEY"). States and counts only: song titles, meeting names,
  secret names and task text never reach the screen.

`[feeds]` in the config names each tool's command, turns one off with `[]`,
and turns the holds and cheap mode off.

## The night light

Turn on `[warm]` and Layover warms the screens in the evening and clears
them in the morning, fading over half an hour so it never jumps: from
20:00 to 07:00 as shipped, or from sunset to sunrise where you set
`warm.place`. The drawer's Night light card turns it off until morning in
one click. It tints where the compositor sends the picture to the screen,
so screenshots and recordings keep their true colors, and it steps aside
while Lineside picks a color.

```toml
[warm]
enabled = true
kelvin = 4000          # 6500 is daylight; lower is warmer
from = "sunset"        # or "20:00"
until = "07:00"        # or "sunrise"
place = [40.71, -74.01]
```

## Brightness

Turn on `[brightness]` and Layover turns the monitors' own brightness down in
the evening and up in the morning, on the same hours as the night light. The
drawer's Brightness card has a slider that holds another level until the next
fade begins, and buttons to hold it until morning or go back to auto;
`layover brightness 60` does the same as the slider.

```toml
[brightness]
enabled = true
day = 85               # percent
night = 35
```

It needs [`ddcutil`](https://www.ddcutil.com) and a monitor with DDC/CI
turned on. `layover doctor` says what is missing.

## Install

**On Arch**, add [Lamproom/pkgbuilds](https://github.com/Lamproom/pkgbuilds#install) to your paru config once, then:

```sh
paru -Sy --pkgbuilds && paru -S lamproom-layover-bin
systemctl --user enable --now layover.service
```

The [releases](https://github.com/Lamproom/layover/releases) have
binaries for x86_64 Linux (glibc 2.39 or newer), with the unit and
the examples beside them:

```sh
mkdir -p /tmp/layover && cd /tmp/layover
curl -fLO https://github.com/Lamproom/layover/releases/latest/download/layover-x86_64-unknown-linux-gnu.tar.gz
curl -fLO https://github.com/Lamproom/layover/releases/latest/download/SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
tar -xzf layover-x86_64-unknown-linux-gnu.tar.gz
install -Dm755 layover layover-board layover-lock -t ~/.local/bin/
sudo install -Dm644 pam/layover /etc/pam.d/layover
```

Or build it, which needs Rust, git (for the commit `layover --version`
shows), `clang` and PipeWire development headers (`libpipewire`):

```sh
cargo build --release --locked
install -Dm755 target/release/{layover,layover-board,layover-lock} -t ~/.local/bin/
sudo install -Dm644 packaging/pam/layover /etc/pam.d/layover
```

It needs a Vulkan driver, PipeWire (`libpipewire`, for the audio and microphone holds),
GTK4 and `gtk4-layer-shell` (for the drawer) and a compositor with
`ext-idle-notify-v1`, `wlr-layer-shell`, `wlr-output-power-management` and
`ext-session-lock-v1` (for the lock).

It locks with its own `layover-lock`, which checks your password through PAM.
Another locker goes in `lock_command`, for example `["swaylock"]` or
`["hyprlock"]` (which needs its own `~/.config/hypr/hyprlock.conf`: without one
it exits and nothing locks).

Start the daemon with your session, in place of hypridle. It covers
hypridle's idle timeouts, `lock-session` and locking before sleep. An app that
asks through the desktop portal holds the line by name when
[Depot](https://github.com/Lamproom/depot) is the portal. Layover doesn't read
`org.freedesktop.ScreenSaver` or `systemd-inhibit --what=idle`, so hold the
line by hand for an app that uses only those. With
systemd, copy `packaging/systemd/layover.service` (`systemd/layover.service`
in a release) to `~/.config/systemd/user/`, set
`ExecStart=%h/.local/bin/layover daemon`, and run
`systemctl --user enable --now layover.service`. Or from Hyprland (0.55+,
Lua config):

```lua
hl.exec_cmd("~/.local/bin/layover daemon")
```

Then add the lamp to waybar from `packaging/examples/waybar-modules.jsonc`
and `packaging/examples/waybar-style.css`, and run `layover doctor`. It
checks the config, the daemon and `layover.service`, the three Wayland
protocols, the Vulkan adapter, PipeWire, Hyprland's socket, the lock command,
logind, the feeds, the waybar module and the drawer with its libraries, and
exits 1 when something is broken.

### Upgrading

Install as above, then restart what was running:

```sh
systemctl --user restart layover.service
pkill -x layover-board     # the drawer starts again when you open it
layover doctor             # says so when the daemon is another build
```

Until the restart, the old daemon keeps starting the saver it was built with.

### Windows and macOS

On Windows and macOS Layover is the saver alone: the same hacks, care pass
and wear limits, drawn fullscreen on every monitor until a key, a click or
the mouse moves. There is no daemon, lamp, drawer or lock there; the
system's own screensaver settings decide when it starts and the system
locks.

**On Windows**, the [releases](https://github.com/Lamproom/layover/releases)
have `layover-x86_64-pc-windows-msvc.zip`. Copy `layover.exe` to
`C:\Windows\System32\layover.scr` (a screensaver is an exe named `.scr`) and
pick Layover under Settings, Personalization, Lock screen, Screen saver.
It runs the `/s` the system passes; the small preview (`/p`) stays blank and
Settings (`/c`) prints where `layover.toml` lives
(`%APPDATA%\layover\layover.toml`). It draws with DirectX 12 (or Vulkan).

**On macOS** it builds from source (`cargo build --release --locked -p
layover`) and draws with Metal; `layover saver` shows it now. macOS
doesn't start it on idle yet (that needs a `.saver` bundle), so there it is
a saver you run by hand or from a hot corner script.

`layover saver --hack <id> --window 1280x720 --shots <dir>` shows hacks in a
plain window on any of the three and writes a PNG every five seconds, which
is how a port is checked without watching it.

## Locking, and a YubiKey on the lock screen

`layover-lock` shows a dim clock and a password field on black, and moves them
every minute so they wear the panel evenly. It draws without the GPU, and if it
ever crashes the session stays locked. Type your password and press Enter; Escape
clears the field.

To unlock with a touch of a YubiKey instead of (or as well as) your password, use `pam_u2f`. A
suggestion, not tested on every setup:

```sh
sudo pacman -S pam-u2f
mkdir -p ~/.config/Yubico
pamu2fcfg > ~/.config/Yubico/u2f_keys      # touch the key when it blinks
```

Then add one line to `/etc/pam.d/layover`, above `auth include login`:

```
auth sufficient pam_u2f.so
```

`sufficient` lets the key alone unlock; `required` asks for the key and your
password. Keep a root shell open while you try it. When `pam_u2f.so` is
installed and enabled in `/etc/pam.d/layover` (or in a dedicated
`/etc/pam.d/layover-u2f` service containing only `auth required pam_u2f.so cue`,
which avoids touching `pam_faillock` on cancel), `layover-lock` shows
`[F2] Key` in the password well. `layover-greeter` checks `/etc/pam.d/greetd`
for an active `pam_u2f.so` line to toggle `[F2] Key`. Both trigger touch
directly without typing a dummy character, share the same Signal-Box UI
(`layover-ui`), live or Daypress backdrop, and burn-in drift, dimming down to a
drifting clock on dark ground after idle.

## The login screen

`layover-greeter` is the same screen before you log in: a
[greetd](https://git.sr.ht/~kennylevinsen/greetd) greeter with your theme, a
hack behind it and a picker for the session. On Arch:

```sh
sudo pacman -S greetd greetd-agreety
sudo install -Dm644 /usr/share/doc/lamproom-layover-bin/greetd/* -t /etc/greetd/
sudo install -Dm644 /usr/share/doc/lamproom-layover-bin/pam/greetd /etc/pam.d/greetd
sed "s/<user>/$USER/" /usr/share/doc/lamproom-layover-bin/tmpfiles/lamproom-greeter.conf |
  sudo tee /etc/tmpfiles.d/lamproom-greeter.conf
sudo systemd-tmpfiles --create lamproom-greeter.conf
layover sync-greeter       # your theme and settings; the daemon keeps them current
layover doctor             # says what the greeter still misses
```

Read `/etc/greetd/config.toml` before you turn it on: it names the user and
the program. Keep a text login
on another terminal, then `sudo systemctl enable greetd.service` and reboot.

## The lamp

| Lamp | Means |
| --- | --- |
| dim moon | armed, waiting; in the last five minutes it counts down to the saver |
| amber moon | the saver won't come: something holds it (a meeting about to start), `line.saver` is off, or it keeps failing; or part of the config can't be used |
| red moon | the screens won't turn off: your own hold (it shows its minutes left), something holding the dark (a video, a call), `line.dark` off, or a screen that keeps waking; or the lock failed |
| frost moon | a hack is running |
| none | the daemon isn't running |

The tooltip says what and why. `[lamp]` in the config sets which of these is
amber, red or neither (`hold`, `saver`, `dark`, `lock`, `config` and
`loosened`, for every other value looser than shipped, which leaves the moon
dim by default):

```toml
[lamp]
hold = "warn"      # your own hold amber instead of red
loosened = "warn"  # any loosened value turns the moon amber
```

Click it and the drawer springs out of the moon; middle-click starts the
saver now, right-click opens a quick menu (holds of 30m to 4h, Start saver
now, Audition, Release), and the wheel lengthens or shortens a hold by 15
minutes. The tooltip leads with the state and why in bold.

## The drawer

Three tabs. **Now** shows the state and why, the idle line drawn to scale
with how long you've been away and how long until each station, what is
holding the line and what each hold stops, holds of 30m to 4h, the next few
hacks with Start saver now and Skip, and anything looser than shipped with
what it risks. **Hacks** is a gallery of every hack with its picture (hover
to play it), a switch to take it out of the rotation and a star to bring it
up twice a round; click one for its sheet with its loop, how it changes over
a few minutes, a 20 second Preview and its wear numbers against your budget.
**Audition** (on the Hacks tab, or `layover audition`) steps through every
hack on the screen itself: arrows step, `k` keeps one or leaves it out, `s`
stars it, Escape ends it. **History** shows today as a strip (armed, saver,
held, dark) and the last 50 things the line did, with the time and why; a
saver run shows the hacks it showed. Keys: Tab or `1` to `3` for the tabs,
`n` start, `h` hold, `+` and `-` lengthen or shorten a hold, `r` release,
`/` find a hack, and Escape steps back, then closes. It looks like every
other drawer of the suite; restyle them all in
`~/.config/bar-anchor/style.css`, or Layover's alone in
`~/.config/layover/style.css`. An edit shows at once.

## Commands

```
layover daemon                 run the idle line
layover bar                    the waybar module
layover toggle [--center]      open or close the drawer from the clicked moon
layover menu [--center]        the quick menu (the lamp's right click)
layover status                 what the idle line is doing, and why
layover now | stop             start or stop the saver
layover hold 1h | release      hold the line, or end the hold
layover hold +15m | -15m       lengthen or shorten your hold
layover next [<id>]            start the next run with a hack, or skip the one up next
layover warm off | on          turn the night light off until morning, or back on
layover brightness             how bright the monitors are set, and until when
layover brightness 60 | auto   hold them at 60% until the next fade, or follow the hour
layover brightness 60 --until-morning
                               hold it until morning
layover check                  check the config and list loosened values
layover doctor                 check the setup (exits 1 when something is broken)
layover hacks                  list the hacks (* in the rotation, ** starred)
layover rotation <id> never|sometimes|often
                               take a hack out of the rotation, put it back, or star it
layover audition [--from <id>] step through every hack on the screen: arrows step,
                               k keeps or leaves one out, s stars it, Esc ends
layover saver --hack starfield --for 20s
                               show a hack now, without the daemon
layover wear [<id>...]         run the wear test against your config and write heat maps
layover thumbs [--force]       draw the drawer's thumbnails (the drawer runs it when they're stale)
```

## Hacks

| Hack | |
| --- | --- |
| `night-mail` | A mail train crosses dark hills while the moon climbs across the sky. |
| `frost-aurora` | Frost, green and purple curtains over black mountains. |
| `signal-lamps` | Out-of-focus yard lamps drifting in the dark, a few of them blinking. |
| `starfield` | The classic flight through the stars, rebuilt for 32:9. |
| `menger-vault` | An endless vaulted Menger sponge curving through the dark (after Menger by Jamie Zawinski). |
| `quasi-lattice` | Shifting aperiodic crystal tilings from interfering plane waves (after Quasicrystal by Jamie Zawinski). |
| `ripple-tank` | Rings from drifting sources cross into shifting interference bands (after Interference by Hannu Mallat). |
| `moire-loom` | Overlapping optical rulings weave shifting watered-silk interference bands (after Moire and Moire2 by Jamie Zawinski). |
| `julia-filigree` | Luminous Julia-set filaments morphing across the dark (after Julia by Sean McCullough). |
| `prism-barrel` | Stained-glass shards and sweeping arcs tumbling through shifting mirror chambers (after Kaleidescope by Ron Tapia). |
| `helix-tunnel` | Curving helical ribs, vortex bands and rushing starlight (after Atunnel by Roman Podobedov, Timetunnel by Sean Brennan and Wormhole by Jon Rafkind). |
| `pulsar-ridge` | Hidden-line pulsar ridgelines scrolling across the dark (after Unknown Pleasures by Jamie Zawinski). |
| `truchet-weave` | Multi-scale interlaced Truchet arcs and chevron ribbons weaving across the dark (after Truchet by Adrian Likins). |
| `voronoi-glass` | Drifting Voronoi cells with beveled crystal borders, faceted glass interiors and glowing nuclei (after Voronoi by Jamie Zawinski). |
| `apollonian-lace` | Nested tangent Apollonian circles and Mobius-drifting Descartes rings across the dark (after Apollonian by Allan R. Wilks and David Bagley). |
| `marble-vein` | Domain-warped marble veins and combed ebru ink ribbons folding across the dark (after Marbling by Jamie Zawinski and Dave Odell). |
| `flux-grid` | Undulating 3D wave-lattice canopy with wireframe ribs, faceted tiles and rolling sinusoidal swells across the dark (after Gflux by Josiah Pease and CWaves by Jamie Zawinski). |
| `lava-drift` | Buoyant 3D molten wax columns rising, merging into stretched necks and pinching apart across the dark (after Lavalite by Jamie Zawinski and Metaballs by W.P. van Paassen). |
| `klein-fold` | Sculptural 3D manifolds drifting and morphing across the dark between superquadrics, figure-8 Klein bottles and 4D hypertori (after Superquadrics by Ed Mackey, Klein and Hypertorus by Carsten Steger). |
| `reagent-bloom` | Reaction-diffusion waves, curling spirals and coral blooms drifting across the dark (after RD-Bomb by Scott Draves). |
| `fault-strata` | Growing crystalline cracks halting in T-junctions with one-sided watercolor sand strata drifting across the dark (after Substrate by Jared Tarbell and Mike Kershaw). |
| `ember-plume` | Buoyant curling flames, glowing ember beds and drifting cinders rising across the dark (after XFlame by Carsten Haitzler). |
| `spore-cloud` | Competing cellular-automaton colonies and age-limited Life clouds blooming, colliding and fading across the dark (after Cloudlife by Don Marti and Petri by Dan Bornstein). |
| `crystal-reef` | Branching coral dendrites and faceted frost crystals accreting and dissolving across the dark (after Coral by Frederick Roeber and Crystal by Jouk Jansen). |
| `flame-veil` | Luminous iterated-function fractal flames and drifting IFS attractors woven across the dark (after Flame by Scott Draves and Patrick Naughton, and IFS by Pascal Massimino). |
| `star-shell` | Aerial chrysanthemum, willow, ring and strobe firework shells climbing and bursting into drifting spark trails across the dark (after Fireworkx by Rony B. Chandran and Pyro by Jamie Zawinski). |
| `tidal-spiral` | Colliding 3D spiral galaxies pulling luminous tidal bridges and orbital star streams across the dark (after Galaxy by Uli Siegmund, Harald Backert and Hubert Feyrer, and Grav by Greg Bowering). |
| `silk-flurry` | Silky 3D plasma ribbons and luminous smoke tendrils streaming from orbiting sparks across the dark (after Flurry by Calum Robinson and Tobias Sargeant). |
| `fluid-beads` | Luminous fluid beads sloshing, colliding and cascading through tilting gravity chambers across the dark (after Fluidballs by Peter Birtles and Jamie Zawinski). |
| `silver-shoal` | Bioluminescent boid schools and darting swarms weaving, banking and scattering across the dark (after GLSchool by David C. Lambert and Swarm by Jeff Butterworth). |
| `wisp-swarm` | Translucent X-ray critter wakes and wind-casting scent seekers weaving glowing trails across the dark (after XRaySwarm by Chris Leger and Anemotaxis by Eugene Balkovsky). |
| `ribbon-trace` | Bouncing vector ribbons, hollow triads, twisted quads and gravity arcs fanning across the dark (after Qix by Jamie Zawinski). |
| `cycloid-rose` | Nested spirograph gears, Ptolemaic epicycle linkages and twin-pen guilloche rosettes drifting across the dark (after XSpirograph by Rohit Singh and Epicycle by James Youngman). |
| `hyper-cell` | Four-dimensional regular polytopes rotating and turning inside out across the dark (after Hypercube by Joe Keane and Jamie Zawinski, and Polytopes by Carsten Steger). |
| `phase-knot` | Phase-drifting Lissajous loops, beaded harmonic worms, 3D knots and twisted phase ribbons across the dark (after Lissie by Alexander Jolk and Lisa by Caleb Cullen). |
| `conduit-run` | Glossy pipes laying themselves through a 3D lattice on ball joints and rounded elbows, then draining away for the next run (after Pipes by Marcelo F. Vianna). |
| `valence-spin` | Ball-and-stick molecules tumbling across the dark, from benzene and caffeine to a buckyball and a salt crystal (after Molecule by Jamie Zawinski). |
| `facet-bloom` | The uniform polyhedra, Platonic, Archimedean, snub and stellated, tumbling across the dark and each growing out of the last (after Polyhedra by Zvi Har'El and Jamie Zawinski). |
| `far-meridian` | Procedural worlds turning through day and night as they drift across the dark: seas and cities, rust deserts, ice, ringed giants and lava (after GLPlanet by David Konerding). |
| `hive-wire` | Glowing wires crawl cell to cell across a slowly turning honeycomb, branching out from a few sparks and fading behind their own front (after Hextrail by Jamie Zawinski). |
| `gear-train` | Involute gears meshing in an open trio, a planetary set and a compound train, tumbling slowly as they drift across the dark (after Gears by Jamie Zawinski, after Brian Paul's glxgears). |
| `twisting-puzzle` | A six-color twisting cube scrambles itself one face turn at a time, then solves itself in reverse, tumbling as it drifts across the dark (after Rubik by Vadim Konovalov). |
| `cube-waves` | Nested rippling kinetic cube shells twisting in phase and gliding across the dark (after Cubenetic by Jamie Zawinski). |
| `block-stack` | A conveyor of colorful cubes rising into a rotating staggered tower and tumbling away smoothly from the top (after CubeStack by Jamie Zawinski). |
| `bounded-orbs` | A tumbling open 3D cage with colored spheres bouncing elastically inside its walls (after Boxed by Sander van Grieken). |
| `deep-pod` | A pod of whales, dolphins and sharks swimming along sinusoidal currents in dark water (after Atlantis by Mark J. Kilgard). |
| `piston-works` | A cutaway four-cylinder reciprocating engine with crank-slider rods, pistons and soft combustion pulses tumbling across the dark (after Engine by Ben Buxton, Ed Beroset and Jamie Zawinski). |
| `clockwork-drift` | An endless scrolling watchmaker's ribbon of interlocking involute gears drifting across a tilted dark plane (after Pinion by Jamie Zawinski). |
| `hinge-snake` | Twenty-four alternating colored triangular wedges folding smoothly between five classic 3D shapes across the dark (after GLSnake by Jamie Wilkinson, Andrew Bennetts and Peter Aylett). |
| `skyline-swell` | Undulating ocean swells of dark architectural towers with lit crowns drifting past an orbiting camera (after CityFlow by Jamie Zawinski). |
| `block-tunnel` | An endless flight down a gently winding tunnel lined with beveled glowing blocks fading out of fog (after Blocktube by Lars Damerow). |
| `pulse-conduit` | Four braided curving spline conduits with luminous energy pulses racing along them across the dark (after Energystream by Eugene Sandulenko and Konrad "Yoghurt" Zagorowicz). |
| `kelp-reach` | Four undulating 3D tentacles lined with inner domes drifting and curling across the dark (after Skytentacles by Jamie Zawinski). |
| `poly-bit` | A tumbling crystalline Bit morphing smoothly between its nested idle core, a glowing Yes octahedron and a spiky No stellation (after Tronbit by Jamie Zawinski). |
| `mirror-sphere` | A spinning mirror ball gliding across the dark while soft reflected light motes sweep behind it (after Discoball by Jamie Zawinski). |
| `shard-cycle` | A faceted crystal cracking apart into swirling tumbling shards and smoothly reassembling across the dark (after Crumbler by Jamie Zawinski). |
| `bell-drift` | Three bioluminescent articulated jellyfish pulsing gently and drifting across dark currents (after Hydrostat by Justin Windle and Jamie Zawinski). |
| `wandering-eyes` | Floating eyes with fibrous irises and smooth blinking eyelids gliding and glancing across the dark (after Peepers by Jamie Zawinski). |
| `halo-weave` | Concentric precessing gyroscopic hoops carrying softly chasing luminous beads across the dark (after Raverhoop by Jamie Zawinski). |
| `capsule-tower` | A modernist twin-core capsule tower with sliding pods and warm dim porthole windows rotating across the dark (after Nakagin by Jamie Zawinski). |
| `notched-spire` | Six counter-rotating toothed tiers of hex blocks meshing and parting as the spire tumbles across the dark (after Chompytower by Jamie Zawinski). |
| `torus-coil` | An articulated segmented torus writhing along a knotted spine with a travelling wave across the dark (after Squirtorus by Jamie Zawinski). |
| `crown-spore` | Sculptural spiky corona-virion spheres drifting and tumbling in deep microscopic fog (after Covid19 by Jamie Zawinski). |
| `guards-lantern` | A guard's lantern searches a dark platform, and your pictures show only where its light falls (after Spotlight by Rick Schultz). Needs `[saver] images` or `[saver.immich]`. |
| `raking-light` | Your pictures as a relief in a dark room, every ridge catching a low lamp as it circles past (after Bumps by Shane Smith). Needs `[saver] images` or `[saver.immich]`. |
| `rain-glass` | Your pictures behind a dark windowpane in the rain, bent by each drop's spreading rings (after Ripples by Tom Hammersley). Needs `[saver] images` or `[saver.immich]`. |
| `loupe` | Two watchmaker's lenses wander over your pictures in the dark, each magnifying what lies under it (after Zoom by James Macnicol). Needs `[saver] images` or `[saver.immich]`. |
| `photo-pile` | Prints of your pictures drop one by one onto a dark table under a drifting lamp, each a little askew, the oldest leaving as the next lands (after Photopile by Jens Kilian). Needs `[saver] images` or `[saver.immich]`. |
| `glass-warp` | Drifting glass lenses and swirling ripples bend your pictures across the dark (after Distort by Jonas Munsin). Needs `[saver] images` or `[saver.immich]`. |
| `melt-glass` | Your pictures melt downward in soft liquid curtains beneath drifting brushes, fading back into the dark (after Decayscreen by David Wald, Vivek Khera, Jamie Zawinski and Vince Levey). Needs `[saver] images` or `[saver.immich]`. |
| `spring-tiles` | Your pictures cut into beveled square tiles that bounce and ripple as drifting plucks strike the grid (after Twang by Dan Bornstein). Needs `[saver] images` or `[saver.immich]`. |
| `shear-drift` | Your pictures swept into curl-driven jets and shear bands that wrap and fade back into the dark (after Slip by Scott Draves and Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `quadrant-spin` | Framed prints turning a quarter rotation at a time through four recursive quadrant-swap orbits (after BlitSpin by Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `roto-plane` | A rotating, panning and breathing-zoom field of tiled pictures lit by drifting pools in the dark (after Rotzoomer by Claudio Matsuoka and Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `flip-plate` | Double-sided 3D picture slabs tumbling slowly in staggered depth lanes, crossfading one slab at a time (after FlipScreen3D by Ben Buxton and Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `puzzle-drift` | Your pictures cut into twelve interlocking jigsaw pieces that drift apart tumbling in 3D and rejoin smoothly (after Jigsaw by Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `night-slides` | A framed print gliding across the dark with slow Ken Burns pans and zooms, crossfading between pictures (after GLSlideshow by Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `faceted-print` | Your pictures broken into a jittered stained-glass triangle mosaic lit by drifting lamps (after Tessellimage by Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `picture-wheel` | A tilted 3D carousel ring of eight framed picture cards orbiting across the dark, updating one card at a time (after Carousel by Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `plate-scan` | Drifting optical inspection windows zoom smoothly into your pictures with reticles, calibration ticks and phosphor scan lines (after Esper by Jamie Zawinski). Needs `[saver] images` or `[saver.immich]`. |
| `cathode-set` | Drifting curved 4:3 CRT screens showing your pictures with scanlines, phosphor grille and gentle channel-change roll (after AnalogTV by Trevor Blackwell). Needs `[saver] images` or `[saver.immich]`. |
| `departure-board` | Split-flap rows from the other tools on the desk. Text-heavy, so it drifts, flaps and hands off after 3 minutes. |
| `cipher-rain` | Strands of signal marks raining down columns at five depths as the camera drifts between them (after GLMatrix and XMatrix by Jamie Zawinski). Text-heavy, so it hands off after 3 minutes. |
| `dispatch-crawl` | A dispatch from the night line crawling up a plane tipped back toward the stars and fading into the distance (after Starwars by Jamie Zawinski and Claudio Matsuoka). Text-heavy, so it hands off after 3 minutes. |
| `word-drift` | Short lines from the night line gliding in letter by letter, bobbing for a moment and peeling away to make room for the next (after Fontglide by Jamie Zawinski). Text-heavy, so it hands off after 3 minutes. |
| `turntable` | Station notices whose lines spin on their own axes one after another to turn the page (after FlipText by Jamie Zawinski). Text-heavy, so it hands off after 3 minutes. |

A hack is one WGSL function, `hack(p, t) -> color`, in
`crates/layover-hacks/src/hacks/`. The care pass applies rule one after it,
and the wear test decides whether it ships.

Picture hacks like Guard's Lantern draw from your own pictures and nothing else:
Layover never captures the desktop, which would show your open windows to anyone
walking past. Point `[saver] images` at a folder (subfolders are searched too),
or pull dynamically from Immich with `[saver.immich]`:

```toml
[saver]
images = "~/Pictures/layover"
```

```toml
[saver.immich]
url = "http://192.168.1.51:30041"
key_command = ["broker", "get", "IMMICH_API_KEY"]
people = ["Alice", "Bob"]
albums = ["Family"]
favorites = false
```

Without either source they sit out of the rotation.

- `layover-lock` and `layover-greeter` share `crates/layover-ui` (identical frosted Signal-Box card, YubiKey touch pulse, shake/Caps-Lock feedback, `pam_faillock` countdown, Signal Rail, Switchyard-guarded Power drawer, and 47m x 43m OLED drift); `layover-greeter` adds the pre-login Session & Arch Recovery picker (`Lamproom (Niri)`, `Safe Shell (TTY)`, `Minimal Recovery`) and `greetd` IPC.
- `layover sync-greeter` atomically writes `theme.json`, `greeter.toml`, OLED-dimmed `plate.png`, and sanitized count-only `signal-rail.json` to `/var/lib/lamproom/greeter/`.
- `layover backdrop` runs a fault-isolated headless `layover-hacks` child streaming BGRX frames so `layover-lock` stays zero-GPU in-process.

## Config

`~/.config/layover/layover.toml`. Every key, with its reason and warning, is
in [`packaging/examples/config.toml`](packaging/examples/config.toml). A
missing file means the shipped defaults. The daemon takes an edit by itself
within ten seconds or so, once nothing is running and the session is unlocked.

## License

MIT
