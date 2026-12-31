# R11 offline snapshot-retention regression

## Fix

Offline demo rewriting previously could prune all initial full snapshots for an early end-of-round replay. The game could then attempt an initial seek from a future full packet rather than the original bootstrap anchor. Some classes acquire their baselines only in later ordinary packets. In this state the engine may report `GetClassBaseline` (for example `CFlashbang`).

R11 keeps the first observed full snapshot unconditionally, including duplicate/earlier ticks. It retains the existing selective pruning of only later eligible snapshots in the documented end-of-round replay window. This does not fabricate baseline entries, disable skin replacements, or change ordinary no-seek recording behavior.

## Targeted tests

The isolated harness includes the real application `skins.rs`, `skins_legacy.rs` and the vendored Source2 writer. It runs only on disposable file copies, with a Temp fixture guard, and does not launch or connect to a game.

```powershell
cargo build --offline --release --manifest-path tools/qa/r11/rewrite-harness/Cargo.toml
cargo test --offline --release --manifest-path tools/qa/r11/rewrite-harness/Cargo.toml snapshot
```

All three focused snapshot-policy tests passed. Seven structural file regression cases also passed on a disposable local demo: early first-round replay with two compatible knife-paint variants; no-skin and end-screen variants; a no-seek rewrite; and later/last-round seeks with actual selective pruning. Every retained baseline key order and unrelated CFlashbang baseline matched the source, including its later normal-packet update. The demo parser read the same death-event ticks in all cases. Existing generic automatic demo repair was not needed. Original data remained unchanged.

The harness expects `input output plan full|none|knife|variant1479 seek[,seek...]|- [no-end]`. The input copy, plan JSON and new output must be in a uniquely named Temp fixture directory prefixed `fraglight-r11-rewrite-`. It deliberately refuses the real application profile or an existing output. The fixture data and the supplied demo are not part of this source repository.

## Limits

The observed failure was reproduced structurally. File tests are not a substitute for an in-engine playback comparison; CS2/HLAE, actual recording and multiplayer were not launched during this acceptance. R10 released source and binaries remain intact.
## Updater and portable package acceptance

Seven pure tests of the exact R11 updater module passed: full release version comparison including R revision, invalid/duplicate/missing digest metadata rejection, exact GitHub redirect host rules, local file SHA-256/size rejection, private/public metadata routing, nonce acknowledgement validation and preserved historical signature rejection. These tests invoke no network or installation.

The outer-launcher guard suite passed 22 checks, including invalid identity/session/path/tag/hash/size/newer-version request rejection, and a harmless live wrapper fixture rejected a deliberately invalid repository request. No real update replacement was executed. The final standalone package was verified against its full 208-file manifest in a clean one-EXE launch directory, with bundled Node/native parser loaded, repeat extraction unchanged and a synthetic invalid demo rejected. The isolated native R11 GUI smoke exited normally; no real user profile, game or network updater was launched.
