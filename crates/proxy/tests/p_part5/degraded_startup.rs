use crate::support::*;

#[test]
fn test_load_startup_config_degrades_instead_of_failing() {
    let temp = TempConfigDir::new("");
    let broken = temp.write_named(
        "broken.json",
        "{\n\t\t\"listen\": \"127.0.0.1:19192\",\n\t\t\"lazyApply\": {\"totallyUnknownKey\": 1}\n\t}",
    );
    let (c, warns, degraded) = load_startup_config(&broken);
    assert!(
        !degraded.is_empty(),
        "a rejected file must report a degraded reason"
    );
    assert_eq!(
        c.listen, "127.0.0.1:19192",
        "listen = {:?}, want the salvaged address so the console lands where the user expects",
        c.listen
    );
    assert!(
        warns.is_empty(),
        "a rejected file yields no key warnings, got {:?}",
        warns
    );
    assert!(
        c.upstream.is_empty() && c.routes.is_empty(),
        "degraded startup must not forward traffic"
    );

    let good = temp.write_named(
        "good.json",
        r#"{"listen": "127.0.0.1:19193", "upstream": "http://u"}"#,
    );
    let (c, _warns, degraded) = load_startup_config(&good);
    assert_eq!(
        degraded, "",
        "a loadable file must not degrade: {:?}",
        degraded
    );
    assert!(
        c.listen == "127.0.0.1:19193" && c.upstream == "http://u",
        "normal load altered: {:?}",
        c
    );

    // A file that is missing entirely: the path is still reported, and the config still runs the console.
    let (c, _warns, degraded) = load_startup_config(temp.path().join("absent.json"));
    assert!(
        !degraded.is_empty() && !c.listen.is_empty(),
        "missing file must degrade with a usable address: degraded={:?} listen={:?}",
        degraded,
        c.listen
    );
}

#[test]
fn test_degraded_reload_recovers() {
    let rig = ProxyRig::new();
    let path = rig.temp.write_named(
        "cfg.json",
        r#"{"upstream":"http://u","lazyApply":{"totallyUnknownKey":1}}"#,
    );
    rig.app.config.set_current_path(&path);

    assert!(
        reload_config(&rig.app).is_err(),
        "the broken file must fail to reload"
    );
    assert!(
        !rig.app.config.config_load_error().is_empty(),
        "a failed reload must leave the reason visible"
    );

    rig.temp.write_named(
        "cfg.json",
        r#"{"upstream":"http://u","listen":"127.0.0.1:19194"}"#,
    );
    if let Err(e) = reload_config(&rig.app) {
        panic!("the fixed file must reload: {e}");
    }
    let got = rig.app.config.config_load_error();
    assert_eq!(
        got, "",
        "a successful reload must clear the error, got {:?}",
        got
    );
    let cur = rig.app.config.current();
    assert!(
        cur.as_ref()
            .map_or(false, |c| c.listen == "127.0.0.1:19194"),
        "fixed config not applied: {:?}",
        cur
    );
}
