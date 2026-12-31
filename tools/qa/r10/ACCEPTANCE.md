# R10 quality gate (offline, no gameplay or render)

Scope: Custom ReShade settings, three original built-ins and import from an existing user-local INI, persistence, the old recording looks, standalone delivery. Original R9 checkout and existing user settings stay untouched. Do not start CS2, install or load graphics hooks, connect to multiplayer or download any tools/shaders. A real offline in-game rendering comparison is a separate, unverified acceptance step.

## Automated acceptance

Run run-core.ps1. It creates a new disposable data directory with a guard file, sets CLIPFORGE_DATA only for its child, and runs a single offline Cargo integration test. Every fixture is synthetic. The test verifies:

- Read-only user source under a Unicode/space path imports without a write to the source.
- Imported managed path is separate, in the intended storage root. Re-importing identical bytes is deterministic; changing source creates independent snapshot.
- Empty, non-UTF8, malformed, incompatible, wrong-extension, missing and directory inputs are rejected without creating managed artifacts.
- Three built-ins (ice, amber, arena) and imported selection survive save and reload; unrelated resolution/FPS values retained.
- All four R9 graphics-mode tuples can still be saved; custom disabled by default on old JSON.

## Additional implementation checks

- UI lists exactly the three built-in presets and the own-file option in Custom mode. Cancel file picker or reject an invalid file without erasing a valid prior choice.
- Old recording looks and engine quality remain independent; old flags preserve meaning. Verify through pure effective-mode resolver/job shape, with actual render prohibited for test.
- The recording preflight uses managed file only, validates missing/tampered file, does not reinterpret arbitrary INI into ReShade global settings and does not change originals. No remote dependencies introduced.
- Standalone EXE launched from clean path: no required sidecar next to EXE, payload extracts only to intended cache, supports paths with spaces, does not overwrite unrelated data, exits correctly on self-test, parser module available.
- UI smoke only on an explicit inert startup path (no game settings recovery, no external updates, no GSI/live mode); no window duplication. Confirm actual visible UI if a safe smoke exists; otherwise state static-only verification.
- Do not claim real shader compile or appearance in a recording unless explicitly authorized and actually verified later.

## Scope of path safety

Validation fixtures use harmless preset content. No unauthorized filesystem targets, malicious archive payloads, injection operations or network traffic are tested. Packaging extraction tests use only the QA scratch directory with synthetic files. All test output stays in R10.

## Completed independent acceptance: PASS

Candidate wrapper SHA256: bf54091eeec08abbe42241820b7a9f1e412f9c61631bb0d48c31fe3db839664d.

- R10 isolated release integration: 1/1 test passed (local read-only Unicode/space source, valid source snapshots and hashes, invalid cases including oversize, BOM, tampered managed copy, local .dem-path preflight, all four legacy flags, restored R9 sidecar selection, explicit R10 values winning). Test source: core/tests/reshade_r10_acceptance.rs.
- Actual standalone wrapper smoke-ui method: synchronous Start-Process -Wait, isolated test CLIPFORGE_DATA. The previous attempts with a detached launcher disappeared when the executor command ended. The synchronous launch and actual UI click paths were stable.
- All three original preset choices visible and switchable: Ледяной свет, Тёплая плёнка, Арена. Fourth choice Свой пресет opens native INI picker. Import fixture succeeds. Invalid fixture displays Russian error and keeps prior imported selection. Cancel keeps valid file. Switch all original styles (game, cine, ultra, potato), Custom remains available; selected imported name reappears when returned to Custom.
- Real persist: exit 0, same isolated test profile relaunched, Custom ReShade / Свой пресет / Original sample.ini visibly present before selecting anything. Exit 0 again. No smoke process intentionally left running.
- On-disk fixture clip flags: rtx true, ultra false, potato false, custom true, preset imported. Resolution and FPS 2560x1440/60 unchanged. Original sample SHA256 9b40688a87f403e77b9a8e680f17063045f485814b5bacf5fd7601ff77903d42 before and after; managed file same hash. Invalid sample SHA256 463e75a7667b69bcfac35aad6a4db1c3012d89d309d437f6e0272fa19d625b30 before and after.
- Standalone extraction/parser smoke performed by packaging agent passed; no actual gameplay, online mode, shader download, rendering, or game hooks initiated. Visual shader result in a genuine recorded demo remains unverified.

QA verdict applies to the exact candidate SHA above; an altered binary requires appropriate retest.