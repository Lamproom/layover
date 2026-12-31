# Layover design

Layover is a screensaver for Wayland desktops: one daemon that runs the idle
line (saver, lock, dark), GPU hacks drawn on overlay layer surfaces, and a
lamp in waybar. A layover is the rest a train crew takes between runs.

This file is the spec. The README is the tour.

## Rule one: every hack wears the panel evenly, gently and briefly

Burn-in is uneven wear: some subpixels age faster than their neighbors because
they were driven brighter or longer. Black costs an OLED nothing, and wear
spread evenly across the panel never shows. Every hack Layover ships, every
classic hack it runs and its lock screen follow these rules, on every panel,
OLED or not.

1. **Nothing holds still.** A lit pixel changes within `care.max_dwell`.
   Anything that must stay up drifts, and the whole frame orbits on
   `care.orbit`.
2. **Dim by default.** Frames are mostly black. The care pass scales every
   subpixel by `care.max_drive`, and an average limiter holds the frame's
   average picture level under `care.max_average`.
3. **Share the load across subpixels.** The care pass turns hues through the
   color wheel on `care.hue_cycle`, so red, green and blue age together, and
   caps light where all three are lit at once (`care.max_white`). No hack
   leans on one channel.
4. **Take turns, then rest.** Hacks hand off every `care.rotate`
   (`care.text_rotate` for text-heavy ones). The run ends in dark.
5. **Measured, not eyeballed.** Every hack passes the wear test
   (`layover-hacks/src/wear.rs`) against the shipped budget before it ships,
   at the rate and on the shapes of canvas it ships on. A hack that failed, or
   changed since it passed, is a failing build.
6. **Safe defaults, honest warnings.** Every limit can be changed. The shipped
   config says why each one exists and warns that raising it puts the
   monitor at risk. `layover check`, the daemon log and the lamp's tooltip
   list every value looser than shipped.

Layover also skips strobing or flashing hacks for photosensitivity rather than
trying to cap their flash rate. The wear test measures it: a hack that flashes
more than three times in a second over a quarter of any 10 degree field
(WCAG 2.3.1), or that moves a whole output's average by 2% in one frame, fails.

A change that weakens any of these needs its own commit that says so.

## The idle line

Three stations and a lock, measured from the last input:

| Station | Default | What happens |
| --- | --- | --- |
| Saver | `15m` | A hack starts on every output. Any input dismisses it. |
| Lock | `dark` | The lock command runs (`layover-lock` as shipped), and counts once the lock is up. |
| Dark | `1h` | Every output's power goes off, or with `line.dark_with = "black"` every output shows black. |

`line.saver` and `line.dark` take a duration of at least `1m`, or `"off"`.
`line.lock` takes a duration, `"dark"` (lock as the screens go off) or
`"off"`. While a lock client is running and the screens are on,
they go dark after `line.locked_dark` (default `1m`) idle: most
lock screens sit still, and even `layover-lock`'s moves only once a minute.

`layover dark` darkens now, as `line.dark_with` says, and the next input brings
the screens back. `--delay` (up to an hour) waits first. For the first 750
milliseconds the daemon doesn't listen for input, so letting go of the
shortcut's own keys doesn't cancel the dark; a delay no longer than that
(`600ms`) can't be counted on to be cancelled. In a longer one it listens from
then on, and once there has been no input for 100 milliseconds the next input
cancels the dark. (On a desk already idle for 10 seconds the idle probe hears
the first input whenever it comes, and that cancels it too.) It is not the Lock
station: nothing locks until `line.lock` says so, counted from the last input
as always. Without a daemon it waits and turns the outputs off itself, whatever
is typed meanwhile, and refuses when `dark_with` is `"black"`, since that black
lasts only while the daemon runs and a standby is what `"black"` is set to
avoid.

Idle comes from `ext-idle-notify-v1`. Version 2's
`get_input_idle_notification` ignores idle inhibitors, so Layover reads them
itself (see holds) and can skip the ones that are always on. It uses that
only where it can read them, which is Roadbed or Hyprland, or with `holds.inhibitors`
off. Anywhere else, and without version 2, it uses `get_idle_notification`,
logs that inhibitors can't be filtered, and every inhibitor holds the line:
a saver must never start over a video because nothing could see it.

There an inhibitor that starts resumes the stations' notifications just as
input does. With version 2 the daemon takes only the input probe's word that
someone came back (and, for a station sooner than the probe, a second input
notification at that station's time), so a video that starts under the saver
or in the dark is not a return. A second 10 second probe counts inhibitors
too. When input has been idle 15 seconds and that one hasn't fired, something
keeps the screen on: the drawer lists it without a name, and once a station it
kept away would have come, the lamp says held. The compositor counts from the
start when the inhibitor ends, so the countdowns do too.

A 10 second idle probe beside the stations tells the daemon when the last
input was, so the drawer's rail and the lamp can count down to the saver.
It only marks the time; the stations still come from their own
notifications. Its resume is also the one that comes after a short idle,
since a station's notification only resumes after it fired.

Output power uses `zwlr_output_power_manager_v1`. Without it the daemon runs
`line.dark_command` and `line.wake_command` when set, otherwise asks Roadbed
for atomic KMS solid-black OLED blanking (keeping DisplayPort links alive), and
otherwise asks niri (`niri msg action power-off-monitors`) in a niri session,
except when `dark_with` is `"black"`, which says the monitors must not go to
standby. When
nothing can darken the screens the dark has failed: the lamp shows
`lamp.dark`, the history says why, and the saver comes back if the dark had
stopped it. An output that appears during the dark (a
monitor whose standby drops its link comes back lit) is turned off again 3
seconds later, up to five times a dark; then the lamp says a screen keeps
waking. A daemon that starts while every output is off starts in the dark, so
the first input still wakes them.

`line.dark_with` says how the dark darkens: `"standby"` (shipped) turns the
outputs off as above; `"black"` keeps them on and sends every output a zero
gamma ramp through `zwlr_gamma_control_manager_v1`, the control the night
light uses. The ramp is applied where the compositor sends the output to
the screen, so it covers the lock screen too, and the compositor
takes it back the moment the daemon exits (the lock screen then shows until
`line.locked_dark` darkens it again). It exists for monitors whose standby
drops their link: waking one is a hotplug, and Hyprland 0.57 can disconnect
every client when an output is removed and added again within a second. The
black sits over the night light, which keeps its color underneath and gets
it back on wake. An output added during a black dark goes black as soon as
its ramp size arrives. Where the compositor has no gamma control, or an
output refuses (another program holds its gamma), the dark falls back to
standby and the log says so once. Each dark asks every output again, so one
that refused the night light earlier is not left lit. `"black"` is looser than shipped (power):
the monitors never sleep, a backlight keeps drawing power, and an OLED
never gets its standby pixel refresh.

### The lock

The lock command is a child the daemon watches. Asking for the lock is not
being locked: the model counts the session as locked, and stops the saver
under it, only once the lock is up. `layover-lock` says so itself (below); for any other
locker Hyprland does (`j/locked`), and elsewhere a program still running after
2 seconds counts. One that ends early, or runs without locking for 10 seconds
(5 for `layover-lock`), has failed. While nobody is at the desk a
failed lock is tried again after 5, 15, 30 and then every 60 seconds; the
saver stays up meanwhile, the history says it failed, and the lamp shows
`lamp.lock` (red, shipped) until a lock works. A lock that was up and crashes
is another matter: the compositor keeps the session locked with nothing on it
to unlock, so a new one is started with someone at the desk too, at once if it
had been up 30 seconds, else after the same pauses, and input doesn't cancel
it. A lock asked for while the last one is still leaving waits up to 2 seconds
for it. `line.lock_command`'s program may be a name, a path or `~/...`, and
`doctor` looks for it exactly as the daemon does. `layover-lock` is looked for
next to the running `layover` first, then on `PATH`. `layover lock` runs the
lock command now, through the daemon when there is one.

logind (the system bus) also asks for the lock: `loginctl lock-session`
(the session's `Lock` signal; not used when the lock command is itself
`loginctl`), and `PrepareForSleep` with `line.lock_before_sleep` (default
`true`, unused while `line.lock` is `"off"`). A delay inhibitor holds the
sleep until the lock is up, 4 seconds at most. Without logind the daemon says
so once. The daemon always listens and holds the inhibitor, and answers a sleep it
needn't lock for at once, so these settings can change while it runs.

#### layover-lock

The shipped locker is a program of its own, so a crash in the daemon, a hack or
a GPU driver can't take the lock with it. It locks through
`ext-session-lock-v1`: the compositor hides everything else, and if the locker
dies the session stays locked. Rules it keeps:

- **Only a yes from PAM unlocks.** That is the one path to
  `unlock_and_destroy`. Every other way out leaves the session locked, and the
  daemon starts a new locker over it.
- **No GPU.** Pictures are drawn on the CPU into `wl_shm` buffers. It opens no
  Vulkan, EGL or GTK, so a wedged driver can't stop it. The live backdrop is
  painted into the same surface as the card, never a subsurface: niri stacks
  one over the card, which hides the password field, and sway shows none.
- **It keeps rule one.** Black, with a dim clock, date and password field that
  move together to a new place every minute.
- **Every output is covered**, ones that appear while locked included.

PAM runs on a thread of its own with the service `layover`
(`packaging/pam/layover`, installed as `/etc/pam.d/layover`), or `login` when
that file is missing. With neither, no password could ever unlock, so it
refuses to lock and says why. Enter on an empty field asks PAM nothing. Only a
prompt that hides its answer gets the password; one that would show it (a user
name, a challenge) ends the check. What a module says while it works ("Please
touch the device.") shows under the field at once. The password sits in one
fixed buffer that is wiped after each try, and the process is not dumpable. The
text the keyboard library hands over on the way there is wiped only in the copy
`layover-lock` receives.

It holds an flock on `$XDG_RUNTIME_DIR/layover/lock.pid` while it runs. The
folder must be the user's own and writable by nobody else, and the file a plain
one, not a link: otherwise it says so and locks without the file. The file
holds its pid, and a second line, `locked`, once the compositor has confirmed
the lock. Both must be true to count as locked: a locker that is starting or
stuck holds the file without having locked anything. Readers ask the same of
the folder and the file, and read no more than its first 64 bytes. They take a
shared lock, so two of them never mistake each other for a locker, and count
the holder only while its pid is a live `layover-lock` of the same user. A
second `layover-lock` finds the first one locked and exits 0.

The daemon passes it the write end of a pipe (`LAYOVER_LOCK_STATUS_FD`) and it
writes one line there when the lock is up. It also tells the daemon over the
socket (`lockstate`), which is how one started by hand is noticed, and tells
logind (`SetLockedHint`). Neither has to answer for the lock to hold.

### When something fails

Layover never leaves a still desktop, a lit panel or an open session behind
and calls it done.

- A saver that ends on its own while nobody is at the desk is started again
  after 5, 15, 30 and then every 60 seconds. After three runs in a row of
  under a minute the lamp says the saver keeps failing. Input cancels it.
- A saver told to stop that hasn't after 3 seconds is killed; one asked for
  while the last is still stopping starts when that one has ended.
- The daemon starts the saver from the file it was started from, or, once an
  upgrade has replaced that, from its own running image.
- A config that can't be read as a whole costs only the keys that are wrong:
  the daemon runs on the rest, the log and `layover check` name each, and the
  lamp says part of it is not used. An id no hack has, in `hacks`, `skip` or
  `often`, is passed over and noted.
- In the saver, a hack the GPU refuses gives its turn to another (black when
  none is left), an output that appears is covered, and one whose surface is
  lost is set up again. One that has taken no frame for 2 seconds shows a
  frozen frame, so the saver ends and the daemon starts another.

### Holds

When a station is reached, the daemon checks what holds it:

| Hold | Source | Holds |
| --- | --- | --- |
| Inhibitor | Roadbed idle inhibitors over IPC, Hyprland clients with `inhibitingIdle`, and `inhibit` requests on the socket, minus `holds.ignore` | saver, lock, dark |
| Microphone | an active PipeWire `Stream/Input/Audio` stream (via `libpipewire`, with `pactl` fallback) that is not a level meter | saver, lock, dark |
| Audio | an active, unmuted PipeWire `Stream/Output/Audio` stream (via `libpipewire`, with `pactl` fallback) | `holds.audio`: `"dark"` (default), `"all"` (saver, lock and dark) or `"off"`; never the lock screen's own dark |
| Not answering | compositor IPC or audio state is there but gave no answer | saver, dark; for three readings in a row |
| On air | Logbook recording or dictating (the line), `feeds.hold_on_air` | saver, lock, dark |
| Meeting soon | Timetable's `soon` or `now` (the line), `feeds.hold_meeting` | saver |
| Manual | `layover hold <duration>` | saver, lock, dark |
| Audition | `layover audition` running (its `audition` connection open) | saver, lock, dark |

Audio holds only the dark by default: a static desktop while music plays is
the worst case for a panel, and a hack under the care rules is not. It doesn't
hold the lock: with `lock = "dark"`, a Dark station that audio holds still
locks, and the lock screen goes off `line.locked_dark` later whatever plays,
because it sits still. A held station is checked again every 60 seconds while
the desk stays idle.

Holds and whether the session is locked are read on a thread of their own
(`looker.rs`), so a sound server or a compositor that hangs never holds up
input, the wake or a command. An answer asked for before input came back is
dropped.

Streams come from a live PipeWire registry watcher (`audio_hold.rs`, linked
against `libpipewire`) tracking `Stream/Output/Audio` and `Stream/Input/Audio`
nodes and their `SPA_PROP_mute` params, falling back to `pactl -f json list
sink-inputs` and `source-outputs` only when PipeWire is unavailable. The watcher
starts lazily only when audio or microphone holds are enabled, and updates while
idle or while the drawer is open so its Now tab can say what holds the line. ALSA's
status can't tell a device PipeWire holds open from one that is recording.

### The state machine

`layover-core/src/state.rs` is pure: events in (a station reached with the
holds at that moment, input resumed, a command, the saver exiting, a tick),
effects out (start or stop the saver, run the lock, power outputs off or on,
publish the lamp). Every rule about what the daemon does lives there with a
test.

## The line

Layover reads the other tools on the desk the way waybar does: it runs each
one's `bar` command (`[feeds]`: `timetable bar`, `yard bar`, `waybill bar`,
`broker bar`, `rh bar`, `tablet bar`, `logbook bar`, `tannoy bar`) and reads
the lamp lines it prints (text, class as a string or a list, tooltip). Each
feed is a child of the daemon with `PR_SET_PDEATHSIG`, read on its own
thread, and started again with backoff (2 s doubling to a minute) when it
ends. A command that isn't installed is skipped and named once in the log,
and one that has ended six times without ever printing a lamp (another
program of the same name) isn't started again; `[]` turns a feed off.

`layover-core/src/feeds.rs` turns a lamp into a reading, pure and tested
against recorded lamps:

| Tool | Read from | Gives |
| --- | --- | --- |
| Timetable | `now`, `soon`, `in`, `next`, `focus`, `own`, `free`; minutes from "in 7m" | meeting soon (`soon`, `now`), a row |
| Switchyard | `building`, `queued` (the main line), `running`, `ok`, `failed`; a count in the text | heavy build, a row |
| Waybill | "N tasks wait on you" in the tooltip | a row |
| Signal Box | `asking`, `live` with its count, `ending`, `missed`, `locked` | a row |
| Roundhouse | `heads-up` or `act` with a heat bullet (°C) in the tooltip | hot, a row |
| Tablet | `held`, `stale`, `dropped`, `connecting`, `off` | a row |
| Logbook | `recording`, `dictating` (on air), `mic`, `transcribing` | on air, a row |
| Tannoy | `playing`, `paused`, `hidden` | a row |

**Privacy.** A row carries states and counts only, in Layover's own words:
"MEETING IN 7M", "33 TASKS WAIT ON YOU", "AGENT ASKS FOR A KEY". Nothing
copies free text from a lamp into a row, so song titles, meeting names,
secret names and task text never reach the screen; a test checks recorded
lamps for leaks.

**Cheap mode.** While Switchyard builds on its main line or Roundhouse warns
about heat (and `feeds.cheap` is on), the saver draws at half the frame
rate, half the render size and three quarters of the drive. Motion keeps its
speed, so dwell and the wear test are unchanged; only the GPU's share goes
down. It comes and goes as the line changes, is written to the history, and
shows in the lamp's tooltip and the drawer.

## Hacks

A hack is a WGSL fragment function in `layover-hacks/src/hacks/`:

```wgsl
fn hack(p: vec2<f32>, t: f32) -> vec3<f32>
```

`p` is the position on the canvas in canvas heights: `y` runs from 0 at the
bottom to 1 at the top and `x` from 0 to the canvas aspect. The canvas is the
bounding box of every output, so a G9 split into two outputs gets one 32:9
picture. `t` is seconds since the saver started. The prelude
(`hacks/prelude.wgsl`) has the uniforms, hashes, noise and 3D SDF primitives;
a hack with `raymarch: true` also gets `hacks/raymarch.wgsl` (sphere tracing,
tetrahedron normals, ambient occlusion and soft shadows over its `sdf(p, t)`),
a hack with `feedback: Some(...)` also gets `hacks/feedback.wgsl` and ping-pong
`Rgba16Float` state textures stepped by `step_state(uv, p, t)` with per-hack
exponential fade (`g.fade = exp(-dt / fade_secs)`), a hack with
`particles: Some(...)` also gets `hacks/particles.wgsl` (persistent `Particle`
storage buffer, atomic fixed-point splat helpers and `step_particle(idx, t)` /
`resolve_state(uv, p, t, splat)` compute passes resolving into the ping-pong
state textures), `lines: Some(...)` also gets `hacks/lines.wgsl`
(instanced SDF quads for segments, discs, rings/arcs, rounded boxes and
triangles with `Alpha`, `Add` or `Max` blending, energy-conserving subpixel
antialiasing and optional glow over `shape(idx, t)`), and `mesh: Some(...)`
also gets `hacks/mesh.wgsl` (procedural indexed primitives and involute
spur and ring gears (`MeshSource::Involute`) in `mesh.rs`, a
`Depth32Float` depth buffer, isotropic perspective/orthographic cameras and
instanced Blinn-Phong + rim lighting over `mesh_camera(t)` and
`mesh_instance(draw, inst, t)`; a hack that defines
`mesh_surface(in, cam, front_facing)` shades its own fragments instead, for
procedural surfaces, and `mesh::sphere` builds a finer sphere for
`MeshSource::Custom`), and `pictures: Some(...)` also gets
`hacks/pictures.wgsl` (Tier I: the newest pictures from `saver.images` or
`saver.immich` on a mipmapped texture array, with `pic(k, uv, height)`, `pic_uv`,
`pic_cover`, `pic_contain` and `pic_crossfade(t)`; "Picture hacks" in
`docs/hacks-catalog.md` is the guide). A hack with `text_heavy: true` is Tier T: it
gets the Departure Board's dot font (`FONT`, with punctuation the board never
shows and an original set of signal marks for rain from `RAIN_FIRST`) and
`hacks/text.wgsl` (`txt_char` over Layover's own lines in
`layover-hacks/src/text.rs`, `txt_dots` for round dots that fade to a soft
tone once they are smaller than a pixel or two, and `txt_rain_glyph`). A
text hack draws those lines or strings it makes up, never text from the
desk: no titles, windows, lamps or files.

Each frame:

1. Stateful hacks (`feedback`) first step their ping-pong state texture through
   `step_state` (or for Tier P `particles`, run `step_particle` and
   `resolve_state` compute passes into the feedback texture), fading older
   history on the hack's clock.
2. The hack pass draws the whole canvas into one offscreen texture at
   `power.render_scale`, with the orbit offset added to every position; Tier M
   hacks (`mesh`) render depth-buffered instanced geometry over that background
   into the same offscreen texture with matching `orbit`, and Tier L hacks
   (`lines`) draw their instanced SDF primitives into the offscreen texture
   with the same orbit offset (inside the hack pass, or after the mesh pass
   when combined with `mesh`).
3. The limiter pass measures the average level of every texel on each output,
   after the hue turn, and takes the brightest output's: a gain that holds it
   under `care.max_average` drops in the same frame and rises again over about
   two seconds.
4. A care pass per output samples that output's part of the texture (using
   lightweight FXAA when `saver.antialias` is on and the hack is not
   text-heavy) and applies, in order: hue turn (if the hack allows it), drive
   scale, limiter gain, white cap and fade.

Hacks hand off with a fade through black. Text-heavy hacks declare it and use
`care.text_rotate`. A run does not start from the top: the daemon passes the
saver its order (`--hack` once per turn), starting after the last hack the
previous run showed, so short runs still reach every hack. `layover next
<id>` (Play it next time on a sheet) pins a hack to start the next run;
`layover next` alone skips the hack that would come next.

Picture hacks (Tier I) read only from `[saver] images` (a folder searched with
its subfolders for JPEG, PNG and WebP) or `[saver.immich]` (mutually exclusive),
and never capture the desktop (`ext-image-copy-capture` and `wlr-screencopy`
are out of bounds: a grab would show open windows to anyone walking past).
When neither source is set or has matching pictures they sit out of the
rotation; asked for by name (`--hack`, Audition) with neither set they show
generated test cards.

`[saver.immich]` takes `url`, `key_command` (preferred, e.g. `["broker", "get",
"IMMICH_API_KEY"]` in the public tier so the unattended saver does not pop a
prompt), `api_key` (direct fallback), `people` (case-insensitive person names,
matching any listed person), `albums` (case-insensitive album names, matching
any listed album) and `favorites` (favorites-only toggle). When multiple filter
types are set, all must match; only non-trashed timeline images are queried, and
unmatched `people` or `albums` names never fall back to the unfiltered library.
The read-only API key needs `asset.read`, `asset.view`, `person.read` (for
`people`) and `album.read` (for `albums`). It fetches `size=preview` thumbnails,
and keeps credentials, asset IDs and filenames out of logs and off the screen.

Because a share or server can be slow or down, the daemon looks at the source on
a thread of its own (every 30 minutes, when `[saver]` changes, and
sooner while it has nothing; for Immich, a single-item query) and takes the picture hacks in or out between runs.
The saver shuffles the pool once per run and goes round it in that order, so no
picture repeats until every one has had its turn, and it reads or fetches and
decodes one picture ahead on a thread: a picture that won't open is skipped, a
source that drops away mid-turn leaves the pictures already on the GPU moving,
and one with nothing to show after 6 seconds gives the turn to another hack in
the run, never to test cards. Pictures arrive one at a time on the hack's
`hold_secs` clock and the last `slots` stay on the GPU, so a hack can crossfade
or show several at once.

### The Departure Board

`departure-board` draws the line: a header ("DEPARTURES · THE LINE" and the
clock) over a row per tool with TIME (when the row last changed), WHAT, FROM
and STATUS, the last colored by the row's tone (calm, busy, alert, quiet).
Letters are a 5 × 7 dot-matrix font (`layover-hacks/src/board.rs`) on
split-flap tiles. A hack with `board: true` gets a second bind group holding
the cells (`glyph | tone << 8`) and when each row changed; the font is a WGSL
constant built from the Rust table.

Rule one for text: the board drifts on two unequal periods inside its
margins, every 8 seconds the rows shift up a slot with a flap, it turns its
own neutral hue (the care pass leaves `hue_turn` off so the status colors
keep their meaning), and it hands off after `care.text_rotate`. It passes the
wear test on sample rows.

The saver gets the rows from the daemon's `line` subscription and uploads
them only when a row or the clock changes. Without a daemon it says nothing
is on the line.

### Audition

`layover audition [--from <id>]` (the drawer's Audition, the quick menu's
Audition hacks) is the saver stepping through every hack, in or out of the
rotation, on the real panel, so you can choose by looking. It runs the
saver's surfaces and care pass with keyboard focus and reads keys by evdev
code, so a keyboard layout doesn't move them: Left and Right (or Up and Down,
or the wheel) step, `k` keeps a hack in the rotation or leaves it out, `s`
stars it, Space pauses, Escape or a click ends it. Pointer movement doesn't.
Each hack gets 20 seconds unless paused, and two minutes without a key end
Audition. Changes go to the daemon's `rotation` request (into the config
directly without a daemon), and the last hack in the rotation can't be left
out. While it runs it holds the line through an `{"cmd":"audition"}`
connection the daemon holds until it closes.

A strip says where you are in the Departure Board's dot font, drawn on the
CPU into a small overlay layer surface that takes no input. Rule one for it:
the plate is dim and the text stays under 70% of full, it shows for 4
seconds after a key or a step and fades out over one, and while shown it
drifts 24 pixels either way and 6 up and down.

### The wear test

`layover-hacks/src/wear.rs` renders a hack headless through the same limiter
and care pass the saver uses and adds up every subpixel. A hack is measured in
runs of two kinds:

- **Sparse**: about a frame a second for a long time, small. It measures how
  light adds up. The frames fall at uneven moments within each second, so a
  pattern that repeats every second is not caught at the same point each time
  and taken for still. Stateful hacks take theirs exactly a second apart,
  since their steps per frame are capped.
- **Live**: 30 frames a second, larger, coming up out of black as it does on
  the panel, with stateful hacks at the steps they really take. It measures
  every frame's average, dwell from every frame, and flashes.

| Metric | Runs | Budget |
| --- | --- | --- |
| Brightest frame: the highest average of any one output in any frame | both | `care.max_average` |
| Longest lit dwell: how long a subpixel, or a pixel's mean, stays above 10% with its lowest and highest level less than 3% apart | both | `care.max_dwell` |
| Peak drive | both | `care.max_drive` |
| Hottest area: the highest per-pixel average level | sparse | `care.max_hot_spot` |
| Uneven: how far any subpixel's average sits above the whole frame's, over 10 minutes or more | sparse | half of `care.max_hot_spot` |
| Channel share: each of red, green and blue as a share of all light | sparse | 40% |
| Flashes: in any second, over a quarter of any 10 degree field | live | 3 |
| Frame jump: how far an output's average moves in one frame | live | 2% |

The three channels are followed apart, since a pure red bar that never moves
is dim as a mean of three, and so is their mean, since the hue turn moves a
still picture's light from one channel to the next. The 10% line sits under the shipped `care.max_average`, so
a still frame the limiter has dimmed all the way still counts as lit. Dwell
compares the whole stretch rather than one second with the next, so a wobble
in place is still and a slow drift that goes somewhere is not. "Uneven" is for
what dwell can't see: a place that keeps going dark and coming back.

`every_hack_passes_the_wear_test` runs it for every hack against the shipped
budget (it needs a GPU adapter): an hour at 256 x 72 and two 40 second
live runs at 640 x 180 (two seeds, two starts) on the G9, and ten minutes each
at 320 x 180's worth of pixels on one 16:9 output, one portrait output and two
stacked ones, each from its own seed. `LAYOVER_WEAR_SHARD=i/n` takes every n-th hack, to split them across
machines; `LAYOVER_WEAR_ONLY=id,id` narrows it while working on a hack. It
takes over ten minutes, so the push checks skip it. With
`LAYOVER_WEAR_RECORD=1` it writes the key of each hack that passed (its shader,
the renderer, the test and the shipped care values) to
`crates/layover-hacks/wear-passed.txt`, and a test every push and release runs
fails while any hack's key is not the one on that list. Switchyard's
`layover-wear` runs the whole of it every night. Patterns that must
fail are tests too: still lines, text, pictures and meshes, stateful and
particle hacks that never fade, color bars, dim greys, a blinking patch and
8 Hz strobes. Picture hacks run on the generated test cards (daylight, dusk
and night, from a fixed seed) on their own picture clock.

`layover wear [<hack>...]` runs it against your config on your own desk: the
outputs as Hyprland places them (the G9's when it can't say), or one output of
`--canvas WxH`. At the size the saver draws at, it plays `--minutes` (60) sparse,
then 40 seconds live from each of three starts. It prints every run, writes a
heat map PNG of the sparse one and keeps a row per hack in `wear.json`. A row says what it measured
(`key`: the hack's shader, the renderer, the test and the care values), for how
many minutes and when; a row whose key no longer matches is stale.

## The night light

`[warm]`, off as shipped. The daemon warms the screens in the evening and
clears them in the morning: from `warm.from` (a clock time, or `"sunset"` with
`warm.place = [latitude, longitude]`) the color moves to `warm.kelvin` over
`warm.fade`, and from `warm.until` (or `"sunrise"`) it moves back over the
same fade. The fade is followed a step at a time from the 5 second tick, so
it never jumps; a night shorter than the fade clears from wherever it got.

It sets the color where the compositor sends each output to the screen, with
`zwlr_gamma_control_manager_v1`: no other program runs for it, screenshots
and recordings keep the true colors, and the compositor takes the color
back the moment the daemon exits. One program holds an output's gamma at a
time; when another (hyprsunset, a calibration tool) has it, the output
refuses, the log and the drawer say so, and Layover tries again when an
output is added. A new output (a relink, the G9's halves coming back) is
tinted as soon as the compositor says its ramp size.

The drawer's Night light card says where it is ("Warm until 07:00",
"Warming", "Clear until 20:00") and has one button: Off until morning, which
holds it clear until the end of the night that is on (or of tonight, by day),
and Back on. `layover warm off|on` does the same, and the hold survives a
daemon restart (`warm-off` in the state directory). While Lineside's color
picker is open (its `lineside-picker` layer, seen on Hyprland's event socket)
the color is handed back at once so you pick by true colors, and it returns
over two seconds when the picker closes. A picker can also ask for this over
the socket (`picking`), which works on any compositor; one that never says it
has finished is forgotten after two minutes. A click moves at that same pace. A
daemon started at night shows the color at once, with no fade: the compositor
cleared it when the last daemon exited, and fading back in on every restart
looked like a flicker.

## Brightness

`[brightness]`, off as shipped. The daemon sets the monitors' own brightness
over DDC/CI: `brightness.day` percent by day and `brightness.night` at night,
fading between them. It keeps `[warm]`'s `from`, `until` and `fade` whether or
not the night light is on, and its own where it has them; `"sunset"` and
`"sunrise"` use `warm.place`. The night and the day must each be at least as
long as the fade.

`ddcutil` does the talking (VCP feature 10, scaled to the largest value the
monitor counts to, which is not always 100). One thread of the daemon runs it,
one command at a time, so commands never overlap on the bus and the idle line
never waits for a monitor. It is handed the newest level only: what a dragged
slider passed through meanwhile is never sent. A monitor is not written twice
with the same level, except when you ask for one by hand, since its own buttons
may have changed it.

Every connection that `ddcutil detect` says answers is written, also the two
halves of a monitor split between two inputs (the G9 as `DP-2` and `DP-3`).
Where only one half answers, the other's silence is not an error: connections
with the same maker, model and serial are one monitor (without a serial, each
is its own). `brightness.displays`
picks monitors by connector or by a part of that name.

A command that fails is tried again after 2 seconds, doubling to 5 minutes;
from the third failure the drawer and the log say the monitor doesn't answer.
With no `ddcutil` or no access to `/dev/i2c-*` nothing is run: the drawer's
card and `layover doctor` say which, and it is looked for again every minute.
When no monitor answers, detection runs again after 30 seconds, doubling to
half an hour, and at once when an output is added or you ask for a level.

In the dark no monitor is written: one in standby doesn't answer and may wake,
and one showing black (`line.dark_with = "black"`) could light up its own menu.
What the hour changed is written once, 4 seconds after the screens are back,
which gives a relinking monitor time to settle. The dark does not lower the
brightness either: that would leave the lock screen dim until DDC/CI caught up.
A lock screen or the saver is lit, so the level still follows the hour there.
An added output is looked for after the same 4 seconds.

A level you set (`layover brightness 60`, the drawer's slider) is held until
the next fade begins, and that fade starts from it, so the end of a hold is
never a jump. `--until-morning`, or the card's Hold until morning, holds it
through the evening's fade to the start of the next one that brightens; moving
the slider then keeps that end. `layover
brightness auto` and Back to auto end it. A hold survives a daemon restart
(`brightness-hold` in the state directory). Turning `[brightness]` off leaves the
monitors at the level they have.

## Config

`[lamp]` sets how loudly the lamp shows each thing that keeps a station
from coming ([the lamp](#the-lamp)). `[bar]`, `[drawer]` and `[theme]` set where the drawer opens from, its size
and its font; the rest is the idle line, holds, care, power and the saver
(`hacks`, `skip`, `often`, `antialias`, which defaults to `true`, `images`, the
picture folder for the picture hacks, and `[saver.immich]`, both empty by
default).

The rotation is `saver.hacks` (every hack when empty, in order) without
`saver.skip`; each hack in `saver.often` takes a second turn half a round
after its first (with three or more in the rotation). The drawer's switch
and star, Audition and `layover rotation <id> never|sometimes|often` write
`skip` and `often`, so a hack added in a later release joins on its own.
They go through the daemon, which edits `layover.toml` with `toml_edit`
(comments and layout stay; a symlinked config stays a symlink) and refuses
a change that would leave the rotation empty. Without a daemon,
`layover rotation` edits the file itself.

`~/.config/layover/layover.toml` (`$LAYOVER_CONFIG_DIR` overrides the
directory). `packaging/examples/config.toml` is the shipped file with every
key, its reason and its warning; a test checks it parses to the built-in
defaults.

The daemon looks at the file's time and size every 5 seconds and takes a
change once two looks agree, nothing is running and the session is unlocked:
the stations are counted anew from then, and what is off in the new file stops.
`layover.toml` with a mistake in it costs only the keys that are wrong, as at
start, and the lamp says so.

## Processes and files

- `layover daemon`: the idle line. One Wayland connection for idle and output
  power, a Unix socket at `$XDG_RUNTIME_DIR/layover/daemon.sock`, and the saver
  as a child process.
- `layover saver`: the overlay surfaces and the renderer. The daemon starts it
  and stops it with SIGTERM; it also exits on its own on any key, button or
  pointer movement past a few pixels.
- `layover-lock`: the lock screen ([layover-lock](#layover-lock)). It outlives a
  daemon restart. On Windows and macOS it only answers `--version`.
- `layover bar`: the waybar module, one JSON line per lamp change. Waybar
  reads a custom module's tooltip as Pango markup, so `bar` escapes it and
  sets the first line (the state and why) in bold.
- `layover --version` names the commit it was built from. `layover status`
  exits 1 when the daemon isn't running; with `--json` it prints the lamp.
  `--help` after any command prints
  the usage and runs nothing, and a command refuses arguments it doesn't take.
- `layover doctor`: one `ok`, `fail` or `info` line per check: the config
  and its hacks, whether the daemon is this build, the picture source (`[saver.immich]` with matching count and
  any unmatched `people` or `albums` names, or `[saver] images`), the daemon (a
  `status` request) and `layover.service`, the compositor's `ext_idle_notifier_v1`, `zwlr_layer_shell_v1` and
  `zwlr_output_power_manager_v1` (or `line.dark_command`), `zwlr_gamma_control_manager_v1` when the night light is on, a Vulkan adapter,
  `ddcutil` and `/dev/i2c-*` for the brightness (a failure only when it is on),
  `pactl`, Roadbed or Hyprland IPC when `holds.inhibitors` is on, the lock and dark
  commands (for `layover-lock`, also the compositor's `ext_session_lock_manager_v1` and its PAM service; for hyprlock,
  its config, without which it can't lock), logind, the feeds, the waybar module, `layover-board` and GTK 4 with
  gtk4-layer-shell. It changes nothing and exits 1 when a check fails.
  `--json` prints `{"ok":B,"checks":[{"name","level","detail"}]}`.
- The feeds: each tool's `bar` command, a child of the daemon (the line).
- `layover-board`: the drawer. The daemon starts it, from next to its own
  binary, the first time one is asked for; it stays resident while hidden.
- Logs go to `$XDG_STATE_HOME/layover/daemon.log` and `board.log`
  (`$LAYOVER_STATE_DIR` overrides). The daemon's rolls over at 1 MB to
  `daemon.log.old`, which is cut back to its last 1 MB when a program that
  still writes to it takes it past 2 MB. `layover wear` keeps its last results in
  `wear.json` beside them.
- `layover thumbs` draws the drawer's thumbnails into
  `$XDG_CACHE_HOME/layover/thumbs` (`$LAYOVER_CACHE_DIR` overrides): per
  hack a frame at 0:30, a settled frame at 2:30 and a 4 second loop at 8 fps
  as a strip, 384 pixels wide in the desktop's shape (every Hyprland monitor
  together; 16:9 elsewhere). They come out of the same care pass as the
  saver from a fixed seed, lifted by `1 / care.max_drive` so they read on a
  lit drawer. `index.json` keys each hack on its shader, the shared shaders
  and the canvas, so only stale ones are drawn again.

| Crate | Role |
| --- | --- |
| [`bar-anchor`](https://github.com/Lamproom/bar-anchor) | Anchoring and panel placement, shared by the waybar apps and pinned by tag in the root `Cargo.toml`. |
| `layover-core` | Config, durations, holds, the line's lamp readings, the state machine and its history, the lamp, the drawer's snapshot, the socket protocol, the waybar reader and the wear cache. No Wayland, no GPU, no UI. |
| `layover-hacks` | The renderer, the hacks, the Departure Board's font and cells, the rotation schedule and the wear test. |
| `layover` | The daemon, the saver, the CLI and the waybar module. |
| `layover-lock` | The lock screen: `ext-session-lock-v1`, PAM, and Cairo and Pango on the CPU. |
| `layover-board` | The drawer: GTK4 on `gtk4-layer-shell`, overlay layer, namespace `layover`, holds the keyboard while open (`bar_anchor::outside`). |

### Socket protocol

One JSON object per line. Requests: `{"cmd":"status"}`, `{"cmd":"version"}`
(the reply is `{"version"}`, the daemon's build), `{"cmd":"watch"}`
(the reply stream stays open and sends a lamp on every change),
`{"cmd":"hold","secs":N}` (30 days at most), `{"cmd":"release"}`, `{"cmd":"now"}` (start the
saver now; an error says why it can't), `{"cmd":"stop"}`, `{"cmd":"toggle","anchor":A}` and
`{"cmd":"show","anchor":A}` (open the drawer from the bar, `A` being
bar-anchor's `Anchor` or absent to center it), `{"cmd":"board"}`,
`{"cmd":"line"}`, `{"cmd":"rotation","hack":ID,"weight":W}` (`W` is
`never`, `sometimes` or `often`), `{"cmd":"audition"}` (holds the line
until the connection closes), `{"cmd":"inhibit","app":NAME}` (an app keeps the
screen on: an inhibitor hold by that name until the connection closes, one
connection each; answered with one lamp), `{"cmd":"extend","secs":N}` (lengthen
your hold by `N` seconds, or shorten it with a negative `N`; one that reaches
zero is released), `{"cmd":"next","hack":ID}` (`hack` absent skips) and
`{"cmd":"warm","on":B}` (the night light: `false` turns it off until
morning, `true` back on), `{"cmd":"brightness","level":N,"until_morning":B}` (hold the monitors at `N`
percent; `{"cmd":"brightness","auto":true}` ends that and
`{"cmd":"brightness"}` only reads; each is answered with
`{"brightness":{"percent","headline","summary","held","until_morning","unavailable"}}`),
`{"cmd":"lock"}` (lock now),
`{"cmd":"dark","delay_ms":N}` (darken after `N` milliseconds, an hour at
most), `{"cmd":"picking","on":B}` (a color picker is open: hand the true
colors back) and `{"cmd":"lockstate","locked":B,"pid":P}` (from
`layover-lock`; refused when `P` isn't one). Replies
are a lamp `{"text","alt","class","tooltip"}` or `{"error"}`.

`line` keeps the connection open for the saver and sends
`{"rows":[{"what","from","status","tone"}],"cheap":bool}` now and on every
change.

`board` keeps the connection open for the drawer, which writes
`{"visible":true}` and `{"visible":false}` back on it as it opens and closes:
a snapshot first, any
show waiting for a drawer that was starting, then a line per event:
`{"event":"snapshot","snapshot":{...}}` on every change, and
`{"event":"toggle"|"show","anchor":A}` or `{"event":"hide"}`. The snapshot
(`layover_core::board::Snapshot`) carries the lamp, the state and its
headline, the reason, the timings, the stations of the rail, the loosened
values with their reasons, whether a manual hold runs, the hack on screen,
the history, the night light and the brightness (`warm` and `brightness`, each
absent while it is off in the config), every string already worded.

## The drawer

`layover menu` (the lamp's right click, `{"cmd":"menu","anchor":A}`) opens
the same panel 300 pixels wide as a quick menu: the state and how long until
the saver or left on your hold, Hold everything for 30m, 1h, 2h or 4h, Start
saver now (`n`), Audition hacks (`a`), Open the drawer (`o`) and Release
(`r`). The lamp's wheel runs `layover hold +15m` and `-15m`.

`layover toggle` asks the compositor where the click was while the cursor
is still on the moon and sends the anchor; the drawer covers the monitor
with a transparent overlay surface, places the panel next to the bar at the
click (`bar_anchor::place`) and unfolds it from there, coming from the
bar's side (`bar_anchor::drawer`). Under sway
and niri the anchor comes from waybar's config, as in Tannoy; elsewhere, or
with `--center`, it opens centered. It has the look every drawer of the
suite shares (`bar_anchor::look`): the shared palette and stylesheet, then
`~/.config/bar-anchor/style.css` (every drawer) and
`~/.config/layover/style.css` (this one) on top; an edit to either shows
at once. `theme.font` sets its font.

Escape closes the drawer. So does a click anywhere outside the panel, on any
monitor, and it still lands where it was aimed (`bar_anchor::outside`). The
surface takes the pointer on the panel only; while the drawer is open Hyprland
binds the mouse buttons to a non-consuming event, which reports presses
elsewhere, and closing gives up the keyboard and the pointer before the close
animation. Quitting (SIGTERM or SIGINT) gives them back too. A press on
the moon closes the drawer, and the toggle the bar then
sends for that press is dropped unless it asks for the other of the drawer and
the quick menu. Without Hyprland's Lua config (0.55) the surface takes the
pointer everywhere: a click on its own monitor closes it and is spent.

Three tabs:

- **Now**: the state in large type in the lamp's color (dim armed, amber
  warn, red error, frost saver) with how long the desk has been idle or the hold has left,
  the reason, and the rail: the idle line drawn to scale from the last
  input to the dark, a mark at the idle minutes, and under each station its
  time and how long until it comes (or held). Then what holds the line now,
  each with what it stops and Release on your own hold, and Hold everything
  for 30m, 1h, 2h or 4h. Up next shows the next four hacks of the run with
  Start saver now and Skip. Every value looser than shipped follows with its
  reason.
- **Hacks**: a gallery of every hack. Each shows its picture from
  `layover thumbs` (its 4 second loop plays under the pointer), its family
  (Fields, 3D, Growth, Particles, Lines or Text, from what the renderer gives
  it), passes or fails from `wear.json` (or "stale, measure again" when the
  row's `key` is not the hack's `wear_key` in the snapshot; an empty
  `wear_key` means the daemon doesn't say, and the plain verdict shows), a
  star (twice a round) and a switch (in the rotation). The controls show what
  was asked at once; a refusal puts them back and shows the daemon's words.
  Cards are updated in place, so focus and scroll stay. A search box (`/`) and chips filter it by name, in or
  out of the rotation, starred and family; Strips or List picks big pictures
  or compact rows. Measure runs `layover wear` in the background at low
  priority, counts the hacks as they finish (3 of 62) and offers Cancel;
  Audition (`a`) closes the drawer and runs `layover audition`. The drawer
  runs `layover thumbs --gentle --first=<ids>` the first time the tab opens,
  and never for the other tabs or the quick menu: at idle processor and disk
  priority, pausing between hacks to leave the GPU room, what the drawer
  shows first first. It stops when the saver, a preview or Audition takes
  the screen (the next visit to the tab goes on from there) and ends with the
  drawer. Pictures are decoded off the main thread and only a redrawn hack's
  are loaded again; after a change of desktop the old pictures stay until
  their new ones are drawn. A click, Enter or Space on a hack opens its sheet:
  the loop playing, frames at 0:30 and 2:30, what it looks like and whom it
  follows, Never, Sometimes or Often with how often that comes up, Audition
  from here, Preview
  (closes the drawer and runs `layover saver --hack <id> --for 20s`), Play it
  next time (`layover next <id>`), and its
  wear numbers as bars against your budget with the heat map. Arrows step
  through sheets, `p` previews and Escape or Backspace goes back to the gallery.
- **History**: today as a strip from midnight, each stretch in its state's
  color (armed, saver, held, dark) with a mark at now and the minutes of
  saver, held and dark, kept for two days from the lamp's changes since the
  daemon started. Then the last 50 transitions, newest first, each with its
  local time and why: a station reached or held (once per hold, not every
  retry), the saver started, dismissed or ended, locked, screens off and on,
  holds and releases. A saver run says how long it ran and shows the hacks
  it showed, small.

When the daemon's socket closes, an open drawer says so: the state reads Not
running, what needs the daemon is disabled (Audition, Preview and Measure run
without it), the hacks and the history it last knew stay to look at, and it
recovers on its own. Requests and the subscription run on their own threads
with timeouts, so a daemon that hangs never freezes the drawer. A refused
request shows the daemon's error; Start, holds and Release from the quick menu
close it only once the daemon took them.

Everything works by keyboard and screen reader: each control has a name and
says whether it is pressed, picked or on, a focused one shows an outline, and
the rail and the day strip describe what they draw. Text keeps 4.5:1 on
everything it sits on: bar-anchor's palette is held to it by its tests, and
the drawer's own colors are its tokens.

Keys follow the convention every drawer shares (`bar_anchor::keys`): Escape
steps back (out of the search, then out of a sheet) and then closes, Tab,
Shift+Tab and `1` to `3` pick a tab, and `/` finds a hack. Layover's own:
`n` starts the saver, `h` holds for an hour, `+` and `-` lengthen or shorten
a hold by 15 minutes, `r` releases, and on the Hacks tab `a` auditions. A
letter never acts with Ctrl, Alt or Super held, nor again while it is held
down. The footer lists them.

### The lamp

| Class | Shown | When |
| --- | --- | --- |
| `armed` | dim moon | waiting, and nothing `[lamp]` names is wrong |
| `warn` | amber moon | waiting or held, and the loudest `[lamp]` level of what is wrong is `warn` |
| `error` | red moon | waiting or held, and the loudest `[lamp]` level of what is wrong is `error` |
| `saver` | frost moon | a hack is running |
| `dark` | dim moon | screens are off |
| `off` | nothing | the daemon is not running |

`[lamp]` gives each thing that can be wrong a level, `off`, `warn` or
`error`, and the lamp takes the loudest of those that hold now:

| Key | Shipped | When |
| --- | --- | --- |
| `hold` | `error` | your own hold or Audition runs (it speaks for every station it holds) |
| `saver` | `warn` | a hold keeps the saver away, `line.saver` is off, or the saver keeps failing |
| `dark` | `error` | a hold keeps the dark or a still lock screen's dark away, `line.dark` or `line.locked_dark` is off, or a screen keeps waking |
| `lock` | `error` | a hold keeps the lock away, or the lock failed |
| `config` | `warn` | part of `layover.toml` can't be used |
| `loosened` | `off` | any other value looser than shipped |

The rule behind the shipped levels: what keeps only the saver away leaves
the panel resting soon, so it is amber; what keeps the screens on leaves it
lit with no end in sight, so it is red. A level below shipped for `hold`,
`saver` or `dark` is itself looser than shipped. The levels speak only
while the line waits (`armed` or `held`): a running saver or the dark keeps
its own class. `alt` carries the state (`armed`, `held`, `saver`, `dark`)
for a bar that picks icons by it; the tooltip names what is wrong in every
class.

The text is the Nerd Font moon (md-weather-night, U+F0594) in every state
but `off`: waybar hides a custom module whose text is empty. Beside it, the
lamp counts the minutes left on a hold you started ("42m"), and in the last
five minutes before the saver the minutes until it starts ("2m"), so the
saver never takes you by surprise.

## Unified UI: `layover-ui`, `layover-lock` and `layover-greeter`

`layover-lock` and `layover-greeter` share `crates/layover-ui` (zero GPU, zero
GTK, `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]`)
so both screens render identically: frosted Signal-Box card, suite theme sync
from `bar-anchor`, clock/date, `[F2]` YubiKey touch pulse, checking progress
bar, wrong-password shake with `CAPS LOCK` badge, `pam_faillock` countdown
(only a countdown: Enter still asks PAM, which may have let go sooner),
privacy-safe top Signal Rail, Switchyard-guarded Power drawer, and coprime
47m x 43m minute drift in the dimmed OLED idle state.

- **`layover-lock`** keeps `ext-session-lock-v1`, direct `libpam`, `lock.pid`
  flock, `LAYOVER_LOCK_STATUS_FD`, and logind `SetLockedHint`. When
  `lock.backdrop = "hack"`, it spawns `layover backdrop` as a separate child
  streaming bounded BGRX frames over stdout so a GPU hang never takes down the
  locker.
- **`layover-greeter`** runs under `greetd` inside a locked-down Wayland
  compositor (`niri -c /etc/greetd/niri-greeter.kdl -- /usr/bin/layover-greeter`)
  using standard protocols only (`zwlr_layer_shell_v1`,
  `zwlr_gamma_control_manager_v1`, `zwlr_output_power_manager_v1`), zero
  compositor-specific IPC, `Layer::Background` `layover-hacks` with automatic
  CPU/black fallback, and the pre-login Session & Arch Recovery picker
  (`Lamproom (Niri)`, `Safe Shell (TTY)`, `Minimal Recovery`). The session is
  read when greetd lets you in, so one picked while it waits for the password
  is the one that starts.
- **`/var/lib/lamproom/greeter/`** holds the one-way state drop written
  atomically (`0640`) by `layover sync-greeter` and the daemon: `theme.json`,
  `greeter.toml`, OLED-dimmed `plate.png`, and sanitized count/enum-only
  `signal-rail.json`. Readers use `O_NOFOLLOW` and bounded caps so `greeter`
  never touches `$HOME`.
