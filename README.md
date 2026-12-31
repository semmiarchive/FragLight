# FragLight Custom ReShade — R10

**Version 0.32.0-R10 · Windows 10/11 x64**

A native application for selecting memorable moments from local Counter-Strike 2 demos and recording them as clips. This custom edition includes a clip basket, moment ranking, configurable recording and a new Custom ReShade workflow.

[Русский](README.ru.md) · [R10 release notes](release-notes/0.32.0.md)

## What you can do

- Open local `.dem` files, review rounds and select highlights. Keep selected clips in the basket across sessions.
- Configure resolution, aspect ratio, frame rate, camera, HUD, game audio and editing effects separately from recording graphics.
- Choose an existing recording look or the new Custom ReShade option. Your selected preset is retained after restarting the application.
- Record authorized local demos offline, and export finished clips to the chosen output folder.

## Quick start

1. Open `FragLight Custom ReShade 0.32.0-R10.exe` on Windows. The portable release contains its parser and runtime resources; it extracts a verified, versioned cache on first launch, so no adjacent parser directory is needed.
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

## Build and package

Use Windows x64, a current Rust toolchain compatible with edition 2024, Node.js (the tested packaged parser uses v24.22.1), npm, and the normal Windows Rust build prerequisites. From the repository directory:

```powershell
npm ci
npm run parser
cargo build --release --locked --package clipforge-native
```

This produces the native application under `target/release`; the parser bundle is generated separately. The one-file R10 package is built by the scripts in [`packaging/r10`](packaging/r10), which use an audited local resource stage and licenses. The provided stage-preparation helper refers to the original local R9 package and matching manifest; adapt the input paths to your own verified resource inventory. Generated R10 installers, EXEs, build outputs, personal profiles, match demos and recordings are not included in this release commit.

## Verification

The R10 single-file executable was tested from an otherwise empty directory, including bundled parser startup and integrity verification. The UI was tested for all four preset choices, valid/invalid/cancelled imports, switching older modes and restoring the selected file on restart. The offline integration test covers validated local imports and persistence:

```powershell
powershell -File tools/qa/r10/run-core.ps1
```

Use the isolated fixture runner, not your personal profile. See [R10 acceptance](tools/qa/r10/ACCEPTANCE.md) for scope and limitations; the release acceptance did not run a real CS2 render or evaluate the shaders in-game.

## License

This customized edition retains the original project history and MIT license. Original copyright and permission notices remain in [LICENSE](LICENSE). Third-party licenses are preserved in their respective source directories and in [packaging/r10/licenses](packaging/r10/licenses).
