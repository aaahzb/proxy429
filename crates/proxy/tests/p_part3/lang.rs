use crate::support::*;

// Ported from Go internal/proxy/lang_test.go.

/// `TestResolveProgramUILangMigration` (lang_test.go:16-55).
#[test]
fn test_resolve_program_ui_lang_migration() {
    let rig = ProxyRig::new();
    let path = rig.temp.config_path.clone();
    let orig = "{\n  \"max_retries\": 3,\n  \"upstream\": \"http://x\",\n  \"ui_lang\": \"zh\"\n}\n";
    rig.temp.write_config(orig);
    rig.app.config.set_current_path(&rig.temp.config_path);

    resolve_program_ui_lang(&rig.app);
    assert_eq!(
        rig.app.platform.current_ui_lang(),
        "zh",
        "迁移后 currentUILang={:?}, want zh",
        rig.app.platform.current_ui_lang()
    );
    assert_eq!(
        rig.app.config.read_program_setting("ui-lang"),
        "zh",
        "program-settings ui-lang={:?}, want zh",
        rig.app.config.read_program_setting("ui-lang")
    );
    let want = "{\n  \"max_retries\": 3,\n  \"upstream\": \"http://x\"\n}\n";
    let data = std::fs::read_to_string(&path).expect("read migrated config");
    assert_eq!(
        data, want,
        "迁移后配置应为:\n{:?}\ngot:\n{:?}",
        want, data
    );

    // An existing value in program-settings.txt wins: even if the config still carries ui_lang it
    // neither overrides the program setting nor gets modified.
    rig.temp.write_config(orig);
    rig.app
        .config
        .write_program_setting("ui-lang", "en")
        .expect("write program setting");
    resolve_program_ui_lang(&rig.app);
    assert_eq!(
        rig.app.platform.current_ui_lang(),
        "en",
        "program-settings 优先: currentUILang={:?}, want en",
        rig.app.platform.current_ui_lang()
    );
    let data = std::fs::read_to_string(&path).expect("read config");
    assert_eq!(
        data, orig,
        "program-settings 已有值时不应再动配置:\n{:?}",
        data
    );
}
