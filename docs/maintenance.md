# Delulu maintenance record

Delulu is the app. **Talks** is its dictation page. **Assistant** takes explicit requests and **Tasks** follows their progress. **Computer** lists and previews Niri windows. See the [task contract](assistant.md), [dictation setup](niri-dictation.md) and [input boundary](niri-computer.md).

## Compatibility

- The launcher, native window, tray, setup and UI use Delulu. Existing settings, models, history, voice, FM, queue and socket locations retain `delulu-talks`. The app and portal ID remains `com.joran.delulu-talks`. No database migration or filesystem rename is needed.
- The Linux override keeps the package name `delulu-talks`. Trial builds without it changed both DEB and RPM ownership to `delulu`, which would conflict with existing installs. The Arch package remains `delulu-talks-bin`. The `delulu` executable is still the voice CLI, `delulud` handles tasks, and the GUI executable remains `delulu-talks`. Autostart writes the original filename with the new display name to avoid duplicate launches.
- New DMGs target `Delulu.app`. The signed update archive retains the original directory name because already-installed update helpers look for it. The updater accepts either specific system installation path. No Mac build or runtime testing was performed on Boran. Historical screenshots, release notes, recordings and the remote repository keep their original names.

## Measurements on Boran

Synthetic fixtures compared with the pre-maintenance implementation in `f8b448c`. Each row times one operation. These timings exclude model inference and physical microphone latency. Timings are local medians and may vary.

| Operation | Before | After |
| --- | ---: | ---: |
| First Tasks list after starting the daemon, 100 × 32 KiB | 430.83 ms | 9.73 ms |
| Change and sync the worker count on that queue | 5.56 ms | 3.78 ms |
| Collect enabled vocabulary, 32 shelves × 200 distinct names | 456.88 ms | 0.54 ms |
| Build prompt vocabulary, 6,400 duplicate-heavy terms | 9.94 ms | 0.28 ms |
| Build prompt vocabulary, 99 distinct terms | 77.3 µs | 9.0 µs |
| Convert and meter 30 seconds of 48 kHz stereo samples | 2.41 ms | 0.96 ms |
| Convert and meter 30 seconds of 16 kHz mono samples | 725 µs | 208 µs |
| History page, mixed search `team te` | 10.23 ms | 5.38 ms |
| History page, indexed search `team` | 6.81 ms | 4.75 ms |
| History page, short miss `xy` | 3.18 ms | 3.24 ms |
| History entries without a count, `te` | 3.36 ms | 0.036 ms |

The queue timings include CLI startup and local IPC, with both builds pinned to the same pair of cores. Buffered reads avoid a system call per byte. Buffered writes flush before the file and directory syncs.

The store benchmarks used optimized builds with LTO off and 16 codegen units. The shelf check used seven trials. History used 15 warm trials on 12,000 entries and 50-row pages. The short miss was slightly slower. Indexed pages share a single set of matching keys for count and pagination. Short terms retain Unicode substring matching. Vocabulary keeps the first spelling in shelf order and uses lowercase keys for membership. The audio and prompt benchmarks used 21 trials on a single core. Native-rate recordings keep their sample buffer, and little-endian hosts write PCM directly from it.

The isolated production UI check used synthetic IPC, 50 history rows and 40 alternating microphone events at 20 Hz. App, History and dictation settings each went from 40 renders to zero during that interval. The pearl still updated 40 times. Device scans fell from seven to two on startup followed by Assistant → Tasks → Computer → Tasks → Assistant → Talks.

## Reproducing the checks

Run these from the project root after building the release binaries. The queue benchmark starts five isolated daemons with 100 synthetic 32 KiB results each. The native window test uses Xvfb, xprop and a private D-Bus session. The [speech workflow check](assistant.md#verification-on-boran) needs installed voice and speech models.

```sh
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --release --locked -p delulu-store history_timings -- --ignored --nocapture
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --release --locked -p delulu-store --test shelves -- --ignored --nocapture
cargo test --release --locked -p delulu-audio -p delulu-cleanup --lib cost -- --ignored --nocapture
python3 scripts/bench-queue.py
python3 scripts/test-native-assistant.py
DELULU_BIN_DIR=target/release python3 scripts/test-assistant.py
```
