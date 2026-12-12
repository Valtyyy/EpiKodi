//! Alone in its binary: it points mpv's configuration folder elsewhere
//! through environment variables, which are process-wide.

use std::time::{Duration, Instant};

use libmpv2::Mpv;
use player_mpv::{MpvEngine, MpvOptions};

const PROBE_WAIT: Duration = Duration::from_secs(2);

/// Polls `user-data/om-probe`, which the user script sets when it runs.
fn probe_set(read: impl Fn() -> Option<String>) -> bool {
    let start = Instant::now();
    while start.elapsed() < PROBE_WAIT {
        if read().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn mpv_reads_no_user_configuration_and_runs_no_script() {
    let home = tempfile::tempdir().unwrap();
    let mpv_dir = home.path().join("mpv");
    std::fs::create_dir_all(mpv_dir.join("scripts")).unwrap();
    std::fs::write(mpv_dir.join("mpv.conf"), "volume=13\n").unwrap();
    std::fs::write(
        mpv_dir.join("scripts/probe.lua"),
        "mp.set_property('user-data/om-probe', '1')\n",
    )
    .unwrap();
    // SAFETY: single test in this binary, set before any thread is started.
    unsafe {
        std::env::set_var("MPV_HOME", &mpv_dir);
        std::env::set_var("XDG_CONFIG_HOME", home.path());
    }

    let engine = MpvEngine::start(MpvOptions::default()).expect("mpv starts");
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let property = |name: &str| rt.block_on(engine.property(name));

    let volume: f64 = property("volume").unwrap().parse().unwrap();
    assert_eq!(volume, 100.0, "mpv.conf was read");
    for option in [
        "config",
        "load-scripts",
        "ytdl",
        "input-default-bindings",
        "input-vo-keyboard",
        "osc",
        "access-references",
        "load-unsafe-playlists",
    ] {
        assert_eq!(property(&format!("options/{option}")).unwrap(), "no");
    }

    // Control: the same folder, opened by an mpv with its configuration on,
    // proves the files sit where mpv looks for them.
    let control = Mpv::with_initializer(|init| {
        init.set_property("config", "yes")?;
        init.set_property("load-scripts", "yes")?;
        init.set_property("vo", "null")?;
        init.set_property("ao", "null")
    })
    .expect("control mpv starts");
    assert_eq!(control.get_property::<f64>("volume").unwrap(), 13.0);

    if probe_set(|| control.get_property::<String>("user-data/om-probe").ok()) {
        assert!(
            !probe_set(|| property("user-data/om-probe").ok()),
            "a user script ran"
        );
    } else {
        eprintln!("this libmpv runs no Lua script: script check skipped");
    }
}
