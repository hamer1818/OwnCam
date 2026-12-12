# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

OwnCam turns an Android phone into a Linux webcam over WiFi. Written because DroidCam
caps at 640x480/14fps and the alternatives are closed-source or need extra DKMS modules.
`telefon-kamera-plani.md` is the design plan (Turkish); `README.md` is the user-facing doc;
`YAPILACAKLAR.md` is the open-work list, including a section on what was **decided against**
— read that before proposing Phase 1, Windows support, or an inference library.

Comments, UI strings, and docs are Turkish, written without Turkish diacritics in Kotlin
source (`goruntu`, not `görüntü`). Match that style.

## Build and run

Android — the system JDK (26) does not work with AGP. Use Android Studio's bundled JBR:

```bash
cd android && JAVA_HOME=/opt/android-studio/jbr ./gradlew assembleDebug
```

APK lands at `android/app/build/outputs/apk/debug/app-debug.apk`. There is no USB device
attached in this environment, so installing requires the user (or `adb` over WiFi if they
enable it). AGP 9 provides Kotlin support natively — do **not** add the
`org.jetbrains.kotlin.android` plugin, the build fails if you do.

Desktop app — Rust + egui, **Linux only**. It replaced a GTK/Python UI that has since
been deleted; if you find references to `owncam-desktop.py`, they are stale.

```bash
cd desktop
cargo build --release          # target/release/owncam, 10.4 MB
cargo test                     # 73 tests
cargo test seg::plan           # one module
cargo test olcek_buyutme       # one test by name substring
```

The system toolchain (rustc 1.89) builds this; no nightly, no extra targets.

Windows is out of scope — no cross-compile, no DirectShow sink. Don't add them
back without being asked.

Running it without clicking through the UI (useful for end-to-end checks):

```bash
OWNCAM_EFFECT=bulanik ./target/release/owncam 192.168.1.105
# OWNCAM_EFFECT = kapali | bulanik | renk | foto
# OWNCAM_EFFECT_PHOTO=/path/to.jpg   OWNCAM_HOST=…   OWNCAM_DEVICE=/dev/videoN
```

There is one `#[ignore]`d test that writes composited frames to `/tmp` for
visual inspection — the automated tests cover numbers, not what it looks like:

```bash
OWNCAM_KARE=/tmp/frame.rgba OWNCAM_EN=1280 OWNCAM_BOY=720 \
  cargo test --release efekt_ornekleri -- --ignored --nocapture
```

See `desktop/README.md` for why egui, how the pluggable virtual-camera sink
works, and how background removal is implemented and verified. The decode path
is unchanged — ffmpeg stays a subprocess, because the Phase 0 measurements
already beat every target and no metric would improve.

Linux side is plain bash, no build step:

```bash
linux/install.sh
```

Copies scripts to `~/.local/bin` and the unit to `~/.config/systemd/user`. After editing a
script, re-run `install.sh` (or `install -m755` the single file) — the installed copy is
what `systemctl --user` runs.

The bash and Kotlin sides have no tests; verification there is measurement
(see Diagnostics). The Rust side is tested.

End-user installation and releases:

```bash
linux/kur.sh                       # one-command installer (also works via curl | bash)
OWNCAM_KEYSTORE_PAROLA=… ./yayin.sh 0.2.0 [--yayinla]   # archive + signed APK (+ gh release)
```

`kur.sh` installs packages and v4l2loopback (sudo), downloads the latest
release archive from GitHub, checks it against `SHA256SUMS`, and installs
into `~/.local` through `kur-masaustu.sh` + `install.sh`. Run from inside the
repo or an extracted archive it uses the files next to it instead of
downloading. `yayin.sh` refuses to build without the signing key and checks
the APK's certificate against the pinned fingerprint before packaging;
release notes live in `yayin-notlari/<version>.md` and `dist/` is ignored.

## Architecture

```
Camera2 ─> SurfaceTexture ─> GL ─┬─> MediaCodec ─> TCP :5299 ─> ffmpeg ─> /dev/video11
          (rotation matrix)      │   H.264 baseline                          │
                                 └─> on-screen preview                       ▼
                                                                     OBS ─> /dev/video10
```

With background removal on, the desktop app sits in the middle of the last
hop: `ffmpeg ─> full-res RGBA ─> GPU (segment + composite) ─> ffmpeg ─>
/dev/video11`. With it off, that hop is untouched — the effect costs nothing
when unused.

Four decisions drive most of the code:

**The phone is the TCP server, the PC is the client.** `ufw` is active with default-DROP
inbound. This direction means no firewall rule is ever needed on Linux. Reversing it breaks
the whole setup — this is why Iriun failed and DroidCam worked.

**The wire format is raw Annex-B, not length-prefixed.** MediaCodec already emits Annex-B,
and `ffmpeg -f h264 -i tcp://…` consumes it with zero Linux-side code. (The plan document
says "4-byte length prefix" in §5.1 and contradicts itself in §5.2 — the code follows §5.2.)

**Everything stays on the GPU.** Camera2 writes into a SurfaceTexture, GL draws that texture
twice — once into MediaCodec's input surface, once into the preview SurfaceView. Frames never
become byte arrays on the CPU. The GL pass exists only to apply rotation and to make the
preview show *exactly* what is being sent.

**Latency is defended by dropping frames, never by buffering.** The Android send queue holds
2 frames and drops the oldest when full (then requests a keyframe to recover). ffmpeg runs
with `nobuffer`, `low_delay`, `avioflags direct`, `max_delay 0`, `fps_mode passthrough`.

`probesize`/`analyzeduration` are the exception: the plan's `32`/`0` had to be raised to
`500000` in the Rust receiver. A `-vf scale` filter graph must know the frame size up front,
and with `probesize 32` ffmpeg exits with "unspecified size" before it can parse the SPS.
Those two values only affect the first moment of a connection, not steady-state latency.

### Background removal (`desktop/src/seg/`)

Two networks, one runtime. **Hizli** (default) is MediaPipe Selfie
Segmentation, Apache-2.0, 462 KB, embedded. **Kaliteli** is Robust Video
Matting — GPL-3.0, so the weights are **not in this repo and must not be**;
the code takes a path (`OWNCAM_MODEL`, or the UI's "Ag" section) to a file the
user downloads. Do not add those weights to `assets/` or `include_bytes!` them.
If the file sits at `$XDG_DATA_HOME/owncam/rvm_mobilenetv3_fp32.onnx`
(`~/.local/share/owncam/` by default) the app selects it at startup
(`app::varsayilan_model_yolu`) and sets the sharpness to `KALITELI_KESKINLIK`;
switching networks in the UI resets the slider the same way, because the
slider means different things for a probability and an alpha.

The "RVM'yi indir" button (`desktop/src/model_indir.rs`) fetches that file
from RVM's own GitHub release into the data dir — the user downloads it, we
never ship it, which is what keeps the licences apart. Transport is a `curl`
subprocess (ureq is built without TLS on purpose; same reasoning as zenity
instead of `rfd`), the SHA-256 of the v1.0.0 file is pinned in `RVM_SHA256`,
and the file is renamed into place only after the hash matches, so a partial
or tampered download can never be selected as a model. `gercek_indirme` is
an `#[ignore]`d test that does the real download; run it if the URL or the
hash ever changes.

The fast model is not good enough for a meeting from a phone lying on the
desk — a low-angle close-up against a flat ceiling leaves background-coloured
holes in the cheeks and beard (seen on the user's own frame, 2026-09-17), and
that is the net saying "not a person", which no compositing can undo. RVM on
the same kind of frame cuts cleanly. The honest default for that use is RVM.

RVM is a recurrent matting network: full-resolution alpha plus a foreground
estimate, with four hidden states carried between frames. Measured on this
system at 1280x720: 8.2 ms inference, 13.7 ms full composite, 299 MB arena,
29.5 fps live at 5% CPU. Against the same tract reference used for the small
model: max error 0.0039, mean 0.000093 — the max is exactly the fixture's u8
quantisation floor.

Its `fgr` output is what the composite blends, not the camera pixel. That is
the difference between masking and matting: at a semi-transparent edge the
camera pixel still carries the *old* background's colour.

The plan builder is general over a useful ONNX subset, not hard-wired to one
model. Two dev hooks make adding a model mechanical — `yabanci_model_plani`
names the first unsupported operator, `yabanci_model_kosusu` runs it on the
GPU and dumps the mask for comparison. Both are `#[ignore]`d and need an
external file.

Two node types produce **no dispatch at all**, and that is deliberate:
channel-axis `Split` (already contiguous in NCHW) and the hidden states'
`Expand` (the state buffer is kept full-size, so it is an alias). Hidden
states live at fixed arena offsets and `rNo` is copied into `rNi` at the end
of each frame. Verified: feeding the same frame repeatedly, the consecutive
mask delta decays 0.0060 → 0.000023; a broken feedback path would read 0 from
the start.

`downsample_ratio` is a graph *input* in the stock RVM file, which makes shape
inference dynamic. `Graph::set_input_constant` turns it into an initializer at
load, so everything resolves statically and the shipped model file needs no
patching.

Both networks run in **our own WGSL compute kernels** on a
headless wgpu device, not in an inference library. That was a measured
decision, not a preference: `tract` solves this model in **32 ms/frame** on
the CPU (the 30 fps budget is 33 ms) and adds 35 MB to the binary; the WGSL
kernels take **1.35 ms** and add 4.2 MB. The device is headless so processing
runs off the egui paint loop — minimising the window must not stall the
virtual camera.

The model is MediaPipe Selfie Segmentation (Apache-2.0, 462 KB ONNX). Two
non-obvious facts cost real debugging time and are encoded in tests:

- The ONNX build uses **half_pixel** `Resize`; the TFLite build of the *same*
  model uses asymmetric. They do not agree.
- `ConvTranspose` weights are `[C_in, C_out, kh, kw]` in ONNX and
  `[C_out, kh, kw, C_in]` in TFLite. The wrong layout yields a mask with
  vertical striping — visible, but with no obvious cause.

Correctness is not eyeballed. `desktop/tests/fixtures/` holds an input and the
mask produced by an independent ONNX runtime (`tract`); the GPU kernels are
measured against it (max error 0.0020, mean 0.00004, below the fixture's u8
quantisation floor of 1/255).

**If you change the small model or the kernels, regenerate the fixture — don't
relax the tolerance.** The oracle is a throwaway crate outside the repo: `tract-onnx`
0.23, which needs a newer rustc than the system one (`rustup toolchain install
stable`), fed the same 256x256 input. Two things it will fight you on: clear
`graph.value_info` and the output types, and pin the symbolic `batch_size`
dimension to 1, or shape inference refuses to unify.

Getting here took a long detour worth not repeating: hand-implementing the
**TFLite** build of this model produced a plausible-looking but wrong mask, and
every unit test of every operator passed. Only an independent runtime found it.
If a mask looks subtly wrong, suspect an operator convention, not arithmetic.

**The small model's scope is selfie framing** — head and shoulders with a
distinguishable background. On an extreme close-up (face filling the frame,
flat white wall behind) it returns a near-empty mask. That is the model's
limit, not a bug; do not go looking for one.

**The two networks' outputs are not the same kind of thing, and the composite
must not treat them alike.** MediaPipe emits `P(person)` — a probability;
RVM emits an alpha. Blending a probability as if it were transparency makes
every pixel the net is unsure about semi-transparent, so the background colour
bleeds *into* the subject (reported as "the black is spilling onto my head").
Sharpening the band helped (translucent share of the subject: sharpness 0.35 →
**17.3%**, 0.70 → 7%, 0.90 → 3.3% but staircased), which is where
`VARSAYILAN_KESKINLIK = 0.70` comes from — but it was not enough, and the
second report ("black covering my face") led to three changes, all in
`seg/effects.rs` + `effects.wgsl` and all measured with `kararlilik_olcumu`
on seven real portraits:

- **The transition band sits *below* 0.5 for the probability model, not around
  it.** `edge_band` returns `(0.5 − width, 0.5)` for the fast model: every pixel
  the net calls "person" (p ≥ 0.5) stays fully opaque and the feather only runs
  outward, into the old background. The symmetric band `(0.336, 0.664)` it
  replaced darkened every pixel the net was 50–66% sure about — under poor
  light that is the face itself. Subject pixels darkened, as a share of the
  silhouette: 0.27–2.10% → **0.00%**; the halo of old background outside the
  silhouette grew by 0.1–0.7 points. For RVM the band stays symmetric
  (`KALITELI_KESKINLIK = 0.15`), because there hardening destroys real hair.
  Sharpness now only sets the band's *width*.
- **The mask is stabilised across frames** (`mask_stabilize`, the formula of
  MediaPipe's own `SegmentationSmoothingCalculator`): where the new mask is
  confident it passes through unchanged; where it is uncertain (near 0.5) it
  leans on the previous mask with weight `ZAMANSAL_KARARLILIK = 0.7`.
  Confident changes propagate instantly, so motion does not lag — only flicker
  is damped. The previous mask lives at `Plan::history_off` in the arena and
  `Processor::reset` (called on every reconnect) makes the next frame ignore
  it. RVM skips this; its recurrent state already does the job.
- **The network input is downscaled by area averaging**, not bilinear
  sampling. At 1280x720 → 256 each network pixel covers 5x2.8 source pixels
  and bilinear looked at four of them, passing sensor and H.264 noise straight
  through (`alan_ortalamasi_ince_deseni_ortalar` pins this).

Together, on 16-frame sequences with sub-pixel jitter and ±2/255 noise, pixels
crossing the 0.5 threshold per frame fell about **4x** (0.31% → 0.07% on a
typical frame; the area filter alone is worth ~15%, stabilisation the rest).
The earlier "no flicker, no smoothing needed" conclusion came from a *static*
frame with noise only — a lower bound; real motion was 5–8x above it.

Neither change helps a *persistent* hole (the net simply unsure about a dark
cheek): at 0.3x brightness the hole share inside the silhouette stayed the
same across all four combinations. That is the model's limit; the answer is
RVM, not more filtering.

Raising `OWNCAM_SEG_BOYUT` also narrows the uncertain band (with the old
symmetric metric: 17.3% → 6.7% at 384 on one frame) but it is scene-dependent
and already measured as a trade — sharpness is the safe lever, so the default
input size stayed 256.

The composite writes **YUV420 directly**, not RGBA: readback drops from 4 to 1.5 bytes per
pixel and the second ffmpeg passes bytes through instead of converting. Measured A/B on the
same source: 15.5% → 9.7% total CPU. Each thread writes a whole `u32` so byte-level
read-modify-write cannot race, which requires plane lengths divisible by 4; `output_format`
falls back to RGBA when a frame size would break that.

There is no extra storage binding for it — the composite already uses the 8-buffer limit, so
YUV is written past the RGBA region of the same output buffer. The mask-coverage reduction
does the same trick, writing into a small scratch area at the end of the arena.

Coverage (the mask's mean) reaches the UI so it can say "kisi bulunamadi" instead of silently
producing a broken-looking effect. Measured: 0.56 head-and-shoulders, 0.0000 flat wall,
0.0013 on the extreme close-up; the warning threshold is 0.02.

Effects on/off switch the pipeline shape, so the receiver restarts; every
other effect setting applies live.

**The network is fully convolutional and its input size is a setting**
(`OWNCAM_SEG_BOYUT`, multiples of 32). All three `Resize` nodes are exactly 2x
and global average pooling is size-agnostic, so the plan scales the graph's
baked resize targets with the input. Bigger input ⇒ higher-resolution mask ⇒
less staircasing on the edge. **This is a trade, not a free win**: measured on
a real 720p frame, 384 helps (uncertain pixels 1.76% → 1.66%); on a low-detail
source it hurts badly (1.62% → 7.04% at 384, 18.03% at 512). The model drifts
outside its training scale. Default stays 256, which is also the only size the
reference fixture validates — `Segmenter::with_size` keeps that test immune to
the env var.

### Desktop control loop (`desktop/src/supervisor.rs`)

Status polling and the receiver's lifecycle run in **their own thread**, not in
egui's `update()`. They used to live in the paint loop, and Wayland stops
delivering frame callbacks to an invisible surface — so the moment the window
was minimised the app went **blind** to the phone. Measured: with the window
minimised the phone switched 1280x720 → 1920x1080 and the app never noticed;
restoring the window fixed it instantly. For a webcam app, which lives
minimised, that is a defect — worst case a phone rotation leaves the receiver
scaling a portrait frame into a landscape one until someone opens the window.

The frame pipeline was always independent (`Receiver` has its own thread; the
virtual camera keeps being fed while minimised). Only the control layer was
coupled.

### Android (`android/app/src/main/java/com/owncam/`)

`StreamService` is the owner: foreground service, wake lock, `WIFI_MODE_FULL_HIGH_PERF` WiFi
lock, the `/status` command handlers, auto-rotation, and it wires `CameraEncoder` to
`TcpVideoServer`.

Auto-rotation uses an `OrientationEventListener` **in the service, not the Activity**, so the
image stays upright when the phone is turned with the app screen off. The measured rule is
`imageRotation = device orientation` — the listener already reports clockwise degrees, which
is exactly what the measurement wants (see Known issues; `SENSOR_ORIENTATION` plays no part).
Readings are snapped to 90° and debounced before they take effect.

`ORIENTATION_UNKNOWN` (phone lying flat) is **ignored, not treated as zero** — the last known
orientation is deliberately kept stale, because lying flat on a desk is exactly how a webcam
sits and there is no meaningful "up" to read.

`CameraEncoder` opens the camera, configures MediaCodec, and owns both frame sizes
(`captureSize` / `frameSize`). `gl/FrameRenderer` owns the GL thread and both output
surfaces; `gl/EglCore` and `gl/TextureRenderer` are the EGL/shader plumbing.

`MainActivity` builds its UI programmatically (no XML layouts) and polls
`StreamService`'s companion-object state every 700 ms.

`StatusServer` is a tiny HTTP endpoint on :5300 — see Diagnostics.

### Android 10 constraints

`minSdk = 29`. `MediaFormat.KEY_LOW_LATENCY` is API 30 and unavailable on the target phone.
Low latency instead comes from `KEY_PRIORITY = 0` (realtime) plus **Baseline profile** — no
B-frames means the encoder cannot accumulate frames. API 30+ keys are set behind a
`Build.VERSION.SDK_INT` guard. If `configure()` rejects the explicit profile/level, the code
retries without them.

### Linux (`linux/`)

`owncam-receive.sh` is the headless receiver: ffmpeg with the low-latency flags and
exponential-backoff reconnect. It finds the phone by shelling out to `owncam-discover.sh`,
which is the only remaining **avahi** dependency — the Rust app uses the `mdns-sd` crate and
needs no avahi.

Raw Annex-B carries no timestamps, so the input is tagged `-r $OWNCAM_FPS` — without it
ffmpeg emits ~30 `Non-monotonic DTS` warnings per second. `OWNCAM_FPS` must match the
phone's frame rate.

The bash receiver and the desktop app are alternatives, not layers: both write to the same
`/dev/video11`, so running them together makes one of them fail. Stop the systemd unit before
using the app.

## Rotation and frame geometry

**The camera always produces a landscape buffer and that cannot be changed.** The sensor is
fixed to the phone body, `SCALER_STREAM_CONFIGURATION_MAP` offers only landscape sizes, and
Camera2 never rotates. When the phone is mounted upright, that landscape buffer depicts a
*portrait* slice of the world. So "it comes out landscape" is a fact about the buffer's
shape, not about the framing — and no amount of code changes it.

The only real question is how a portrait-looking view should sit inside the frame. There are
exactly two sane answers, and `StreamConfig.FrameMode` names them. **Neither produces black
bars** — bars were the symptom of never having made this choice.

| Mode | Wire key | Frame | Behaviour |
|---|---|---|---|
| `FILL` (default) | `telefona-uy` | follows the phone's physical orientation: upright → 720x1280, sideways → 1280x720 | content covers the frame, overflow cropped |
| `FIT` | `tam-kadraj` | transposed at 90/270 → 720x1280 | nothing cropped, receiver gets portrait video |

The wire keys are duplicated in `desktop/src/app.rs` (`FRAME_MODES`) and must match
`StreamConfig.FrameMode` exactly — a test asserts the FILL key.

`CameraEncoder` keeps two sizes: `captureSize` (from the camera, always landscape) and
`frameSize` (what the encoder emits, per the table). `FrameRenderer.crop` picks `coverScale`
vs `fitScale` in `buildMatrix`; everything else about the GL path is unchanged.

Two non-obvious details:

- **FILL + 90/270 selects a 4:3 capture size, not 16:9.** The output width then comes from
  the camera's *short* axis, so a 16:9 request throws it away: source region 720x405 versus
  1080x608 from a 4:3 capture at the same output. `selectCaptureSize` maximises the short
  axis within `MAX_CAPTURE_AREA_FACTOR`.
- **FIT falls back gracefully.** If the encoder rejects the transposed size — many hardware
  encoders demand width ≡ 0 mod 16, and 1920x1080 transposed gives width 1080 — the code
  rounds down to the reported alignment (1072x1920, 99.3% coverage), and only then falls
  back to a pillarboxed landscape frame. `pillarboxed` is true only in that last case.

Rotation changes take the cheap path when they can: `CameraEncoder.applyOrientation(degrees,
device)` returns `true` and just updates the GL matrix when neither the quarter-turn parity
nor `frameSize` changes; on `false`, `StreamService.setRotation` restarts the stream.
`presetOrientation` seeds both values before `start()` so the first frame is already correct.

The rotation and the device orientation are **two separate inputs** and both are needed:
rotation orients the content, device orientation decides the frame's shape. Collapsing them
was the bug that produced portrait video in a landscape frame.

`config.mirror` flips the image horizontally, also in the GL matrix. It is written into the
matrix **first** so it lands in output space (after the rotation) — `scaleM` post-multiplies,
so the first call in code is the last operation applied. Mirroring before the rotation gives
a vertically flipped result at 90/270.

One trap, already sprung once: the GL layer is skipped entirely when rotation is 0 and
preview is off (camera feeds the encoder directly). Mirroring lives in GL, so that shortcut
also has to check `!config.mirror`.

The default is **off**: Camera2 hands back the true scene, so text on a shirt reads correctly
for the viewer even though it feels backwards to the person on camera. Which one is wanted
depends on use, so it is a setting rather than a constant.

There is exactly one rotation knob, `config.imageRotation`, and it is persisted. An earlier
design added a second `manualOffset` on top of it; the sum was untrackable and the three
status fields (`imageRotation` / `manualOffset` / `appliedRotation`) disagreed with each
other. `/rotate` and `/config?rotation=` now both write the same field.

**The angle is measured, not derived** — see Known issues.

## Diagnostics

The phone exposes its live state so the PC can read it without touching the phone:

```bash
owncam-status.sh              # summary table
owncam-status.sh --json
owncam-status.sh --rotate 90  # set and persist the rotation remotely
owncam-snapshot.sh            # grab one frame from /dev/video11 to a PNG
owncam-calibrate.sh           # sweep all four angles, contact sheet, save the pick
```

`owncam-snapshot.sh` matters: reading the PNG is how you check orientation and framing
yourself instead of asking the user. Stage counters in the status output
(`cameraFrames` → `glDraws` → `encoderOutputs` → `framesSent`) localize a stall to a
specific link in the chain.

Performance measurement (plan §9):

```bash
owncam-measure.sh 15
```

Measured baseline on this system, 1080p: 29.6 fps, 3 ms jitter, 0 gaps over 100 ms,
receiver at 6% of one core (720p) / 13% (1080p). Phase 0 exit criteria and the plan's
*final* targets were both met without building the Phase 1 Rust receiver — see the
"Neden burada duruyoruz" section of README.md before proposing to build it.

## Environment facts

- `/dev/video11` is the source device (phone → here), `/dev/video10` is OBS's virtual camera
  output. `/etc/modprobe.d/v4l2loopback.conf` defines both with `exclusive_caps=1`, so a
  device looks unreadable until a producer writes to it — that is normal, not a bug.
- A stale `ffmpeg` capture holding `/dev/video11` makes later opens fail with
  "Not a video capture device". Kill leftovers before diagnosing.
- Killing processes with `pkill -f owncam…` also matches the shell running the command.
  Resolve PIDs first, then `kill` by number.
- Reloading the v4l2loopback module requires OBS closed and the owncam service stopped;
  `relabel-v4l2loopback.sh` handles both.

## Known issues

**RESOLVED by measurement (2026-08-07). On the target phone the correct rotation is 0.**

Measured over adb with two independent ground truths at once: the accelerometer read
`(-0.95, 8.85, 3.44)` — +Y ≈ 1g, so the phone was physically upright in its natural portrait
orientation (`Display.getRotation()` = 0) — and the captured frame contained a person, giving
an unambiguous "up". The stream was at rotation 90 and needed a further 270° to stand
upright, so the correct value is `(90 + 270) % 360 = 0`.

**`SENSOR_ORIENTATION` on this device is not usable.** It reports 270, but the buffer is
already upright when the device is in its natural orientation. Every textbook formula
(CameraX `CameraOrientationUtil` and both variants) predicts 270 and is therefore wrong here
by a constant −270. This is why three separate derivation attempts failed; it was never an
algebra mistake.

Consequences, both of which were real bugs:

- Do not derive the rotation from `sensorOrientation`. It is kept in the status JSON for
  diagnostics only.
- **Do not derive the phone's physical mounting from `imageRotation` either.** Here upright
  mounting means rotation 0, so "rotation 0 ⇒ mounted landscape" is exactly backwards.
  `MainActivity` used that inference to lock the screen and forced landscape while the phone
  was held upright; it now uses `SCREEN_ORIENTATION_FULL_SENSOR` and lets the phone decide.

For a different device or mounting, `owncam-calibrate.sh` sweeps 0/90/180/270, grabs a frame
at each, builds a contact sheet, and saves the chosen angle. Point the camera at something
with a clear "up" — a person or a room, never the ceiling.

**Endurance is measured, not assumed.** 30 minutes on the phone with the screen off,
the app backgrounded and a real consumer attached: 48 812 frames, 0 dropped, 28.00 fps
average, first-five-minutes 28.03 vs last-five 28.15, battery 37→39 °C. No thermal
throttling. Steady state is **28 fps, not 30** — that is the device's rate, not a defect.

A soak with no consumer measures the wrong thing: the encoder runs but the TCP path is
never loaded. Attach a reader (`ffmpeg … -f null -`) before drawing conclusions.

**Long calls drop the connection (investigated 2026-12-12).** The desktop
journal (`journalctl --user | grep owncam`) of a 1 h 40 min call on 2026-12-11
shows the phone's service dying roughly every 30 minutes — 16:56, 17:31, 18:03
— seen from the PC as `Connection refused` on :5300 (phone on the network, no
process listening); once the phone was unreachable for 6 minutes. Conditions:
phone **charging, screen off, getting hot**, no battery-optimisation
exemption. The 30-minute endurance test above ran just under that interval.
Logcat on the phone shows Huawei's **PowerGenie** acting in exactly those
conditions (`PG_ENABLE_FAST_SLEEP` on screen-off, `thermal app_action step`
from 37 °C). The cause was not caught in the act — the measurement was cut
short at the user's request — so the fixes cover every candidate:

- Phone killed by PowerGenie: `MainActivity.requestBatteryExemption`, wake lock
  tagged `LocationManagerService` on Huawei/Honor (dontkillmyapp.com trick),
  and the user must set Ayarlar > Pil > Uygulama baslatma > OwnCam to manual
  with all three switches on. `adb shell dumpsys deviceidle whitelist +com.owncam`
  was applied to the user's phone directly.
- Camera/codec dying under heat with the service alive ("notification stays,
  no picture"): `StreamService.recover` restarts the stream with 2 → 30 s
  backoff, and `checkHealth` treats 8 s without encoder output as a failure.
  `recoveries` in the status JSON counts these.
- Silent dead TCP connection: ffmpeg's `tcp://` read had **no timeout** and hung
  forever (measured against a fake server that sends then goes silent: still
  hung after 20 s; with `-rw_timeout 5000000` it exits in 5 s). Both receivers
  now pass it.
- Phone changing IP: the supervisor follows mDNS to a new address after
  `FOLLOW_AFTER_FAILURES` failed polls (`follow_target`).
- Every service start used to emit one wrong-orientation frame size and
  restart 2 s later; `deviceOrientation` is now seeded from the saved rotation.

Verified on the phone (2026-12-12, release build): taking the camera away with
the system camera app triggers one recovery and the **same PC connection keeps
receiving frames** (`restartEncoder` touches only camera + codec; the first
version restarted the TCP server too and dropped the client). Not yet verified:
a full-length call — run a ≥ 60 min soak in the call conditions (charging,
screen off) and watch `recoveries`, the pid and `batteryTemp`.

**Power, measured with `batteryCurrent` (mA, net; negative = draining) on PC
USB charging, screen off:** streaming ≈ −20…−150 mA, idle (`paused`) ≈ +250…+420 mA
— the stream costs ~400 mA, so on a PC port the phone drains slowly even while
plugged in. **Bitrate does not change it**: 8 / 4 / 2.5 Mbit gave −146 / −137 /
−144 mA over 80 s each, i.e. noise. The cost is camera + ISP + encoder, not
WiFi, so do not lower quality to save heat. What does help: idle mode (camera
off when no PC for `IDLE_AFTER_MS` and the phone UI is not visible; wake-up to
first frame 1.8 s), and not fast-charging during a call.

**Browsers only see OwnCam if it started first — fixed by `duyuru.rs`.** With
`exclusive_caps=1` the device turns into a capture device when a producer
starts, but nothing announces it: Firefox/Zen rescan cameras only on inotify
events in **`/dev/v4l/by-path/`** (`device_info_v4l2.cc`), Chrome on udev
video4linux add/remove, and udev puts no by-path link for virtual devices.
After the first frame the app adds and removes a temporary loopback device
named `OwnCam-duyuru` via `/dev/v4l2loopback`; the udev rule `kur.sh` writes
(`/etc/udev/rules.d/70-owncam-v4l2loopback.rules`) opens the control device to
the `video` group and gives that name a by-path link. Measured with a headless
Zen on a throwaway profile polling `enumerateDevices`: producer alone, list
stays at 1 camera for 20 s; with the announcement, 1 → 2 within a second.
Without the rule the only symptom is a one-time warning in the log.
`gercek_duyuru` is the `#[ignore]`d test that exercises the real driver.

**The pipeline can wedge — but no longer reproduces.** Frame production once stopped at ~10
frames while the app process stayed alive. Suspected cause: the preview EGL surface is
vsync-locked, so `eglSwapBuffers` blocks indefinitely once the SurfaceView is destroyed
(app backgrounded / screen off), stalling the GL thread and starving the encoder.
`EglCore.setSwapInterval(0)` was added for this.

Retested **on the phone** (CLT-L09, Android 10) and it holds: 29.3 fps in the foreground,
28.3 backgrounded, 28.1 with the screen off, all three stages in lockstep, 0 dropped.

Verify the state transitions actually happened (`dumpsys window` for focus, `dumpsys power`
for `mWakefulness`) — the first attempt looked like a pass but the adb connection had
silently dropped, so the keyevents never reached the phone and the app never left the
foreground. Advancing counters proved nothing.

If it ever recurs, the stage counters (`cameraFrames` → `glDraws` → `encoderOutputs` →
`framesSent`) localize it.
