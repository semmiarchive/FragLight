# FragLight Custom ReShade — R11

**Version 0.32.1-R11 · Windows 10/11 x64**

A native application for selecting memorable moments from local Counter-Strike 2 demos and recording them as clips. This custom edition includes a clip basket, moment ranking, configurable recording and a new Custom ReShade workflow.

[Русский](README.ru.md) · [R11 release notes](release-notes/0.32.1.md) · [R10 release notes](release-notes/0.32.0.md)

## R11 bug fix

Retains the initial full-packet bootstrap anchor during offline demo rewriting, so an early replay seek is not forced to start from a future snapshot with classes absent from the initial baseline. Later round-replay snapshot pruning remains limited to its intended window.

## What you can do

- Open local `.dem` files, review rounds and select highlights. Keep selected clips in the basket across sessions.
- Configure resolution, aspect ratio, frame rate, camera, HUD, game audio and editing effects separately from recording graphics.
- Choose an existing recording look or the new Custom ReShade option. Your selected preset is retained after restarting the application.
- Record authorized local demos offline, and export finished clips to the chosen output folder.

## Quick start

1. Open `FragLight Custom ReShade 0.32.1-R11.exe` on Windows. The portable release contains its parser and runtime resources; it extracts a verified, versioned cache on first launch, so no adjacent parser directory is needed.
2. In Settings, specify the installed CS2 path and the output folder. HLAE, FFmpeg and, for ReShade modes, the supported ReShade and qUINT runtime are recording prerequisites. Follow the application's normal setup if a component is missing.
3. Open a local CS2 demo, pick the moments and configure the video and effects. Start the recording only for offline demo playback; do not use recording integrations in online matches.
4. Open the saved clips in the selected output directory.

## Custom ReShade

In **Effects → Recording look → Custom ReShade**, select one of the prepared looks:

| Preset | Description |
| --- | --- |
| Ice (Ледяной свет) | Cooler color grade and gentle detail. |
| Amber (Тёплая плёнка) | Warmer film color, restrained bloom and vignette. |
| Arena (Арена) | Crisp, clean contrast and more saturated colors. |
| My preset (Свой пресет) | Import your own compatible local `.ini` file. |

The preset list is visible only in Custom ReShade mode. Your original INI is never overwritten: the application validates and stores a separate snapshot, then uses a dedicated active copy for recording. Import the file again to apply changes you make outside the app.

Imports support UTF-8 ReShade presets for the supported qUINT effects (MXAO, SSR, Bloom, Lightroom and DELC_Sharpen). Global ReShade configuration files, external shader/add-on/texture paths and unsupported techniques are rejected. The Custom setting does not automatically enable double resolution. The previous As in game, Cinematic, Max quality and Potato modes remain available, as do the separate Edit effects.

## Updates

The release channel is the owner's GitHub repository `semmiarchive/FragLight`, not the original upstream update service. R11 checks complete release tags, and accepts only its exact Windows portable asset name from that repository with the published SHA-256 digest and expected byte length. It never schedules a download from a background check: the user must press the update button.

The repository currently remains private. An authorized account can use the installed official GitHub CLI after signing in normally; no authentication token is embedded in the application. When repository access is unavailable, the manual update check explains the need for authorized access. A verified downloaded portable update is handled by the R11 launcher for its own outer executable, or kept in Downloads for manual opening when the launcher is not available. The immutable extracted native cache is not replaced.

## Build and package

Use Windows x64, a current Rust toolchain compatible with edition 2024, Node.js (the tested packaged parser uses v24.22.1), npm, and the normal Windows Rust build prerequisites. From the repository directory:

```powershell
npm ci
npm run parser
cargo build --release --locked --package clipforge-native
```

This produces the native application under `target/release`; the parser bundle is generated separately. The one-file R11 package is built by [`packaging/r11`](packaging/r11), using the previously verified local R10 resource stage and its manifest, plus the bundled font license notices. Generated R11 installers, EXEs, build outputs, personal profiles, match demos and recordings are not included in the source commit.

## Verification

The R10 single-file executable was tested from an otherwise empty directory, including bundled parser startup and integrity verification. The UI was tested for all four preset choices, valid/invalid/cancelled imports, switching older modes and restoring the selected file on restart. The offline integration test covers validated local imports and persistence:

```powershell
powershell -File tools/qa/r10/run-core.ps1
```

Use the isolated fixture runner, not your personal profile. [R11 snapshot-retention acceptance](tools/qa/r11/ACCEPTANCE.md) records the focused offline demo tests; [R10 acceptance](tools/qa/r10/ACCEPTANCE.md) records the inherited UI/parser checks. R11 file acceptance did not launch CS2/HLAE or actual recording, so in-engine playback remains unverified.

## License

This customized edition derives from the original MIT-licensed project; this repository contains the selected native release source snapshots. Original copyright and permission notices remain in [LICENSE](LICENSE). Third-party licenses are preserved in their respective source directories, [packaging/r11/licenses](packaging/r11/licenses), and the [font notices](fonts).
