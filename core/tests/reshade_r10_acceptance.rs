use clipforge_core::{
    clip::{self, ClipSettings},
    rec::reshade,
    settings::VideoDefault,
};
use std::fs;
use std::path::{Path, PathBuf};

const VALID: &str = "Techniques=Lightroom@qUINT_lightroom.fx\r\nTechniqueSorting=Lightroom@qUINT_lightroom.fx\r\n\r\n[qUINT_lightroom.fx]\r\nLIGHTROOM_GLOBAL_CONTRAST=0.1\r\n";

/// Script sets a disposable, uniquely named data directory and an explicit
/// sentinel. Refuse to run if configured against normal user application data.
fn owned_fixture_root() -> PathBuf {
    let path =
        PathBuf::from(std::env::var_os("CLIPFORGE_DATA").expect("Use the R10 isolated QA runner"));
    assert!(
        path.is_absolute(),
        "QA must have an absolute data directory"
    );
    assert!(
        path.join(".fraglight-r10-qa").is_file(),
        "Missing fixture safety marker"
    );
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("r10-qa-data-")
    );
    path
}

fn assert_valid_import(source: &Path) -> PathBuf {
    let original = fs::read(source).expect("fixture exists");
    let display = source.file_name().unwrap().to_owned();
    reshade::validate_custom_preset(source).expect("known numerical preset is valid");
    let managed = PathBuf::from(reshade::import_custom_preset(source).expect("import local copy"));
    assert!(managed.is_absolute());
    assert!(managed.is_file());
    assert_ne!(
        source.canonicalize().unwrap(),
        managed.canonicalize().unwrap()
    );
    assert_eq!(
        fs::read(source).unwrap(),
        original,
        "must not rewrite source"
    );
    assert_eq!(source.file_name().unwrap(), display);
    reshade::validate_custom_preset(&managed).expect("managed copy remains valid");
    assert!(
        managed.canonicalize().unwrap().starts_with(
            owned_fixture_root()
                .canonicalize()
                .unwrap()
                .join("reshade-presets")
        )
    );
    managed
}

#[test]
fn r10_acceptance_local_preset_and_saved_modes() {
    let data = owned_fixture_root();
    let fixtures = data.join("originals with spaces");
    fs::create_dir_all(&fixtures).unwrap();
    let source = fixtures.join("мой пресет.ini");
    fs::write(&source, VALID).unwrap();
    let mut read_only = fs::metadata(&source).unwrap().permissions();
    read_only.set_readonly(true);
    fs::set_permissions(&source, read_only).unwrap();
    let managed = assert_valid_import(&source);
    let managed_again = assert_valid_import(&source);
    assert_eq!(
        managed, managed_again,
        "same content import should be idempotent"
    );
    let snapshot = fs::read(&managed).unwrap();
    let mut writable = fs::metadata(&source).unwrap().permissions();
    writable.set_readonly(false);
    fs::set_permissions(&source, writable).unwrap();
    fs::write(&source, VALID.replace("0.1", "0.2")).unwrap();
    let updated = assert_valid_import(&source);
    assert_ne!(
        managed, updated,
        "changed source must produce independent snapshot"
    );
    assert_eq!(
        fs::read(&managed).unwrap(),
        snapshot,
        "first import snapshot unchanged"
    );
    let bom_fixture = fixtures.join("Windows BOM sample.INI");
    fs::write(
        &bom_fixture,
        format!("\u{feff}; local test preset\r\n{VALID}"),
    )
    .unwrap();
    assert_valid_import(&bom_fixture);
    // ReShade can save duplicated technique identifiers. Import must keep the
    // original file intact and hash the canonical, strictly valid managed copy.
    let duplicate_source = fixtures.join("duplicate-techniques.ini");
    let duplicate_text = "Techniques=MXAO@qUINT_mxao.fx,MXAO@qUINT_mxao.fx,Lightroom@qUINT_lightroom.fx\r\nTechniqueSorting=Lightroom@qUINT_lightroom.fx,MXAO@qUINT_mxao.fx,Lightroom@qUINT_lightroom.fx\r\n[qUINT_mxao.fx]\r\nMXAO_SAMPLE_RADIUS=3.0\r\n";
    let canonical_text = "Techniques=MXAO@qUINT_mxao.fx,Lightroom@qUINT_lightroom.fx\r\nTechniqueSorting=Lightroom@qUINT_lightroom.fx,MXAO@qUINT_mxao.fx\r\n[qUINT_mxao.fx]\r\nMXAO_SAMPLE_RADIUS=3.0\r\n";
    fs::write(&duplicate_source, duplicate_text).unwrap();
    assert!(reshade::validate_custom_preset(&duplicate_source).is_ok());
    let duplicate_managed = PathBuf::from(reshade::import_custom_preset(&duplicate_source).unwrap());
    assert_eq!(fs::read(&duplicate_source).unwrap(), duplicate_text.as_bytes());
    assert_eq!(fs::read(&duplicate_managed).unwrap(), canonical_text.as_bytes());
    assert_eq!(PathBuf::from(reshade::import_custom_preset(&duplicate_source).unwrap()), duplicate_managed);
    assert!(reshade::validate_selection(true, false, true, "imported", &duplicate_managed.to_string_lossy()).is_ok());
    // Even introducing only repeated names into an already-managed snapshot
    // must not evade its strict read/hash guard. This is a QA fixture only.
    fs::write(&duplicate_managed, duplicate_text).unwrap();
    assert!(reshade::validate_selection(true, false, true, "imported", &duplicate_managed.to_string_lossy()).is_err());
    assert!(reshade::import_custom_preset(&duplicate_source).is_err());
    fs::write(&duplicate_managed, canonical_text).unwrap();
    assert!(reshade::validate_selection(true, false, true, "imported", &duplicate_managed.to_string_lossy()).is_ok());
    let oversize = fixtures.join("oversized.ini");
    fs::write(&oversize, [b' '; 131_073]).unwrap();
    assert!(reshade::validate_custom_preset(&oversize).is_err());
    assert!(reshade::import_custom_preset(&oversize).is_err());
    // Selection preflight must only accept an ordinary local .dem file.
    // The fixture is a text sentinel and never opened by the actual parser.
    let demo_fixture = fixtures.join("synthetic-demo.dem");
    fs::write(&demo_fixture, b"QA only, not a game demo").unwrap();
    assert!(reshade::validate_local_demo(&demo_fixture.to_string_lossy()).is_ok());
    assert!(reshade::validate_local_demo(&bom_fixture.to_string_lossy()).is_err());
    assert!(reshade::validate_local_demo("no-file.dem").is_err());

    let invalid_cases: &[(&str,&[u8])] = &[
        ("empty.ini",b""),
        ("not-utf8.ini",b"\x00\xff\xfe\xff"),
        ("arbitrary.ini",b"plain text without a preset"),
        ("config-not-preset.ini",b"[GENERAL]\nEffectSearchPaths=C:/Example\n"),
        ("unknown-effect.ini",b"Techniques=Unknown@Unknown.fx\n"),
        ("wrong-technique.ini",b"Techniques=Bloom@qUINT_lightroom.fx\n"),
        ("wrong-uniform.ini",b"Techniques=Lightroom@qUINT_lightroom.fx\n[qUINT_lightroom.fx]\nLIGHTROOM_GLOBAL_CONTRAST=word\n"),
        ("wrong-extension.txt",VALID.as_bytes()),
    ];
    let managed_root = data.join("reshade-presets");
    let before = fs::read_dir(&managed_root).unwrap().count();
    for (name, bytes) in invalid_cases {
        let path = fixtures.join(name);
        fs::write(&path, bytes).unwrap();
        assert!(
            reshade::validate_custom_preset(&path).is_err(),
            "unexpected valid: {name}"
        );
        assert!(
            reshade::import_custom_preset(&path).is_err(),
            "unexpected import: {name}"
        );
        assert_eq!(
            fs::read(&path).unwrap(),
            *bytes,
            "invalid source must stay unchanged: {name}"
        );
    }
    assert!(reshade::import_custom_preset(&fixtures.join("does-not-exist.ini")).is_err());
    let dir_like_file = fixtures.join("directory.ini");
    fs::create_dir_all(&dir_like_file).unwrap();
    assert!(reshade::import_custom_preset(&dir_like_file).is_err());
    assert_eq!(
        fs::read_dir(&managed_root).unwrap().count(),
        before,
        "rejected imports must not create managed files"
    );

    let managed_text = managed.to_string_lossy();
    for id in ["ice", "amber", "arena"] {
        assert!(
            reshade::validate_selection(true, false, true, id, "").is_ok(),
            "built-in {id}"
        );
        assert!(reshade::custom_fingerprint(true, id, "").is_some());
    }
    assert!(reshade::validate_selection(true, false, true, "imported", &managed_text).is_ok());
    assert!(reshade::custom_fingerprint(true, "imported", &managed_text).is_some());
    assert_ne!(
        reshade::custom_fingerprint(true, "ice", ""),
        reshade::custom_fingerprint(true, "amber", "")
    );
    assert!(reshade::validate_selection(true, false, true, "not-a-preset", "").is_err());
    assert!(
        reshade::validate_selection(true, false, true, "imported", &source.to_string_lossy())
            .is_err(),
        "a selected import must be the managed copy, not the original"
    );
    assert!(reshade::validate_selection(true, false, true, "imported", "").is_err());
    assert!(reshade::validate_selection(false, false, true, "ice", "").is_err());
    assert!(reshade::validate_selection(true, true, true, "ice", "").is_err());
    let updated_before = fs::read(&updated).unwrap();
    // Tamper only a QA-owned imported copy, never the source. Its name no
    // longer matches the digest; it cannot be selected for recording.
    fs::write(&updated, VALID).unwrap();
    assert!(
        reshade::validate_selection(true, false, true, "imported", &updated.to_string_lossy())
            .is_err()
    );
    fs::write(&updated, updated_before).unwrap();
    assert!(
        reshade::validate_selection(true, false, true, "imported", &updated.to_string_lossy())
            .is_ok()
    );
    for (rtx, ultra) in [(false, false), (true, false), (true, true)] {
        assert!(
            reshade::validate_selection(rtx, ultra, false, "not-a-preset", "missing.ini").is_ok(),
            "old modes must ignore stale custom fields"
        );
        assert_eq!(
            reshade::custom_fingerprint(false, "imported", "missing.ini"),
            None
        );
    }

    let defaults = ClipSettings::default();
    assert!(!defaults.fx.reshade_custom);
    assert_eq!(defaults.fx.reshade_preset, "ice");
    let v = VideoDefault::default();
    let mut c = defaults;
    c.fps = 60;
    c.res_id = "2560x1440".into();
    c.fx.rtx = true;
    c.fx.reshade_custom = true;
    c.fx.reshade_custom_path = managed.to_string_lossy().into_owned();
    c.fx.reshade_custom_name = "мой пресет.ini".into();
    for id in ["ice", "amber", "arena", "imported"] {
        c.fx.reshade_preset = id.into();
        clip::save(&c).expect("save clip settings");
        let reloaded = clip::load(&v);
        assert!(reloaded.fx.reshade_custom);
        assert_eq!(reloaded.fx.reshade_preset, id);
        assert_eq!(reloaded.fx.reshade_custom_path, c.fx.reshade_custom_path);
        assert_eq!(reloaded.fx.reshade_custom_name, c.fx.reshade_custom_name);
        assert_eq!(reloaded.fps, 60);
        assert_eq!(reloaded.res_id, "2560x1440");
        c = reloaded;
    }
    // Preserve legacy mode flags and custom snapshot after switching away.
    c.fx.reshade_custom = false;
    for (rtx, ultra, potato) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
    ] {
        c.fx.rtx = rtx;
        c.fx.ultra = ultra;
        c.fx.potato = potato;
        clip::save(&c).unwrap();
        let reread = clip::load(&v);
        assert_eq!(
            (reread.fx.rtx, reread.fx.ultra, reread.fx.potato),
            (rtx, ultra, potato)
        );
        assert!(!reread.fx.reshade_custom);
        assert_eq!(reread.fx.reshade_custom_path, c.fx.reshade_custom_path);
    }
    // Simulate older R9 actually saving clip.json without any R10 keys.
    // R10 must preserve the separate custom selection but never enable it
    // while restoring old graphics flags.
    assert!(data.join("reshade-custom-r10.json").is_file());
    let old_data = serde_json::json!({"fx":{"rtx":true,"ultra":true,"potato":false},"fps":120,"resId":"1920x1080"});
    fs::write(
        data.join("clip.json"),
        serde_json::to_vec(&old_data).unwrap(),
    )
    .unwrap();
    let migrated = clip::load(&v);
    assert!(!migrated.fx.reshade_custom);
    assert!(migrated.fx.rtx && migrated.fx.ultra && !migrated.fx.potato);
    assert_eq!(migrated.fx.reshade_preset, "imported");
    assert_eq!(migrated.fx.reshade_custom_path, c.fx.reshade_custom_path);
    assert_eq!(migrated.fx.reshade_custom_name, c.fx.reshade_custom_name);
    let explicit = serde_json::json!({"fx":{"rtx":true,"ultra":false,"potato":false,
       "reshadeCustom":true,"reshadePreset":"amber","reshadeCustomPath":"","reshadeCustomName":""}});
    fs::write(
        data.join("clip.json"),
        serde_json::to_vec(&explicit).unwrap(),
    )
    .unwrap();
    let explicit_reloaded = clip::load(&v);
    assert!(explicit_reloaded.fx.reshade_custom);
    assert_eq!(
        explicit_reloaded.fx.reshade_preset, "amber",
        "explicit R10 fields win over stale sidecar"
    );
    assert!(explicit_reloaded.fx.reshade_custom_path.is_empty());

    // R9 serialized format lacks all four new keys; it must deserialize
    // without enabling a custom mode or changing graphics flags.
    for (rtx, ultra, potato) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
    ] {
        let old = serde_json::json!({"fx":{"rtx":rtx,"ultra":ultra,"potato":potato},"fps":120,"resId":"1920x1080"});
        let o: ClipSettings = serde_json::from_value(old).unwrap();
        assert!(!o.fx.reshade_custom);
        assert_eq!(o.fx.reshade_preset, "ice");
        assert_eq!((o.fx.rtx, o.fx.ultra, o.fx.potato), (rtx, ultra, potato));
    }
}
