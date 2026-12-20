# Benchmark capture and analysis

`proton-bench` analyzes externally captured frame-time samples. It is not a
scene runner, recorder, GPU-memory profiler, thermal controller or proof of
visual equivalence. There are no recorded Proton, MobileGlues or LTW results in
this repository. The host/launcher must capture data from real devices first.
Do not treat the illustrative values below as measured results.

## Capture protocol

On each physical device, record precise renderer and launcher revisions,
Minecraft build, GPU/driver and OS. Use the same world, deterministic camera
path, render distance, resolution, graphics/shader settings, VSync/FPS cap,
capture method, thermal and power conditions across renderers. Verify equivalent
visual output before comparisons. Record raw monotonic per-present frame intervals
in milliseconds; do not silently omit stutters. Separate warm-up from measured
frames and document the boundary; for cold startup, clear relevant caches and
record the exact starting and ending events. Repeat and randomize trial order,
monitor clock throttling and battery conditions, and retain all raw runs.

Peak VRAM is optional and must be captured using the same counter/method for
compared runs. Mobile GPU memory counters can differ or be unavailable: leave
missing data absent, never use zero as an estimate. Record context and GPU memory
measurement scope externally. One optional cold-start value per file is merely a
reported observation, not a distribution. Statistical comparisons and confidence
intervals require multiple independent runs; analyze them separately and retain
metadata. Never infer the requested speedup or memory targets from this tool
without an appropriate controlled experiment.

## Input format

UTF-8, one `# key=value` per line before an exact `frame_ms` header, then one
positive finite number at most 1,000,000,000 ms per line. Blank lines are ignored. Metadata may not be
repeated. Example (synthetic values, **not a benchmark**):

```text
# renderer=Proton
# renderer_revision=example-revision
# device=example-device
# driver=example-driver
# minecraft=example-version
# world=example-world
# camera_path=example-path
# resolution=1280x720
# render_distance=8
# quality=example-preset
# capture_method=example-frame-present-intervals
# thermal_state=example-stable
# peak_vram_bytes=123456
# vram_method=example-counter
# cold_start_ms=234.5
frame_ms
16.0
17.0
18.0
```

All metadata shown above is required except `peak_vram_bytes`, `vram_method`
(required when VRAM is provided), and `cold_start_ms`. Any additional metadata is
preserved when parsing but not used in comparisons. Supply one file per renderer
per invocation:

```sh
cargo run --release -p proton-bench -- proton.csv mobileglues.csv ltw.csv
```

The tool rejects duplicate renderer names and differing device, driver, version,
world, camera path, resolution, render distance, quality, capture method or
thermal state. If multiple inputs have VRAM, their method labels must match.
Matching labels cannot prove actual equivalence: the experimenter must verify
settings and methodology. The tool prints a tab-separated table with arithmetic
mean FPS (1000 / mean frame milliseconds), nearest-rank p50/p95/p99 frame times,
population standard deviation in milliseconds, 1% and 0.1% low FPS, percentages
of frames over 1000/30 ms and 50 ms, and optional VRAM/startup numbers. The low
FPS values are 1000 divided by the mean duration of the slowest ceil(1%) or
ceil(0.1%) frames, respectively—not averages of instantaneous FPS. A short run
may have only one frame in either group; collect enough frames for meaningful
results. Thresholds are strictly greater than the stated duration.
Standard deviation is not variance; the original <2 ms target needs a precisely
defined metric before it can be assessed. Runs with different frame counts or
lengths can still be passed in; check duration, warmup and sample size yourself.
