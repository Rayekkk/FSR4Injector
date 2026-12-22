// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! FSR4Injector - official AMD FSR 4.1 (Lite model) for RDNA 3.5 APUs under Proton.
//!
//! Two files go next to a game's FidelityFX DLL: AMD's own amdxcffx64.dll (fetched from AMD, see dll.rs) and our
//! amdxc64.dll shim (shim/, LGPL), which tells the AMD DLL the GPU family Wine cannot provide. Launch options are
//! applied by the panel through SteamClient; this backend computes them so they can be undone exactly, and the panel
//! reports back what Steam kept. Every RPC answers {ok, error?, state?} (DeckyKit D2, dk::rpc). Answers and files
//! keep the form of FSR4Injector 1.x (Python), so the games set up and the settings carry over; what differs is in
//! tests/diff/README.md.

mod dll;
mod env;
mod games;
#[cfg(test)]
mod golden;
mod gpu;
mod install;
mod paths;
mod service;
mod values;

use std::path::PathBuf;
use std::rc::Rc;

use dk::json;
use dk::plugin::{Plugin, error, info};
use dk::rpc::{Boundary, Methods, Ready, ok, with};
use serde_json::Value;

use service::{Fsr4, Paths, pairs};

fn plugin(fsr4: Rc<Fsr4>, ready: Ready) -> Plugin {
    let rpc = Boundary::new(Some(ready.clone()));
    let s = || fsr4.clone();
    let optional_options = [("launch_options", json!(""))];
    let (s1, s2, s3, s4, s5, s6, s7, s8, s9, s10) =
        (s(), s(), s(), s(), s(), s(), s(), s(), s(), s());
    let (s11, s12, s13, s14, s15, s16, s17, s18, s19) =
        (s(), s(), s(), s(), s(), s(), s(), s(), s());
    Plugin::new()
        .rpc(&rpc, "get_state", &[], &[], move |[]| {
            let s = s1.clone();
            async move { Ok(ok(Some(s.state()?))) }
        })
        .rpc(
            &rpc,
            "set_setting",
            &["key", "value"],
            &[],
            move |[key, value]| {
                let s = s2.clone();
                async move { s.set_setting(&key, &value).await }
            },
        )
        .rpc(
            &rpc,
            "apply_watermark",
            &["appid", "launch_options"],
            &[],
            move |[appid, options]| {
                let s = s3.clone();
                async move { s.apply_watermark(&appid, &options).await }
            },
        )
        .rpc(&rpc, "check_for_updates", &[], &[], move |[]| {
            let s = s4.clone();
            async move { Ok(s.updates.check(true).await) }
        })
        .rpc(
            &rpc,
            "perform_update",
            &["expected_version"],
            &[],
            move |[expected]| {
                let s = s5.clone();
                async move { Ok(s.updates.download(&values::str_of(&expected)).await) }
            },
        )
        .rpc(&rpc, "scan_games", &[], &[], move |[]| {
            let s = s6.clone();
            async move { s.scan_games().await }
        })
        .rpc(&rpc, "startup_notice", &[], &[], move |[]| {
            let s = s7.clone();
            async move { s.startup_notice().await }
        })
        .rpc(&rpc, "download_dll", &[], &[], move |[]| {
            let s = s8.clone();
            async move { s.download_dll().await }
        })
        .rpc(&rpc, "download_progress", &[], &[], move |[]| {
            let s = s9.clone();
            async move {
                // what the panel polls during the download: no file is read
                let download = Value::Object(s.download.borrow().clone());
                Ok(with(
                    ok(None),
                    &pairs([("download", download), ("dll_ready", json!(s.dll_ok.get()))]),
                ))
            }
        })
        .rpc(&rpc, "verify_library", &[], &[], move |[]| {
            let s = s10.clone();
            async move { s.verify_library().await }
        })
        .rpc(&rpc, "cancel_download", &[], &[], move |[]| {
            let s = s11.clone();
            async move {
                s.cancel.borrow().cancel();
                info!("download cancel requested");
                Ok(ok(Some(s.state()?)))
            }
        })
        .rpc(
            &rpc,
            "enable_game",
            &["appid", "launch_options"],
            &[],
            move |[appid, options]| {
                let s = s12.clone();
                async move { s.enable_game(&appid, &options).await }
            },
        )
        .rpc(
            &rpc,
            "disable_game",
            &["appid", "launch_options"],
            &[],
            move |[appid, options]| {
                let s = s13.clone();
                async move { s.disable_game(&appid, &options).await }
            },
        )
        .rpc(
            &rpc,
            "launch_options_saved",
            &["appid", "saved"],
            &[],
            move |[appid, saved]| {
                let s = s14.clone();
                async move { s.launch_options_saved(&appid, &saved).await }
            },
        )
        .rpc(&rpc, "session_started", &["appid"], &[], move |[appid]| {
            let s = s15.clone();
            async move { s.session_started(&appid) }
        })
        .rpc(&rpc, "session_check", &["appid"], &[], move |[appid]| {
            let s = s16.clone();
            async move { s.session_check(&appid) }
        })
        .rpc(
            &rpc,
            "session_ended",
            &["appid"],
            &optional_options,
            move |[appid, options]| {
                let s = s17.clone();
                async move { s.session_ended(&appid, &options).await }
            },
        )
        .on_main(move || async move {
            if let Err(e) = s18.start().await {
                error!("start: {e}");
            } else {
                // the first panel open should not wait for a library walk
                s18.startup_scan.send_replace(false);
                let s = s18.clone();
                tokio::task::spawn_local(async move {
                    if let Err(e) = s.scan().await {
                        error!("startup scan: {e}");
                    }
                    // before the scan counts as done, so the first panel already sees clean folders; under the lock,
                    // so a turn-on never loses its temp link to it
                    let _lock = s.lock.lock().await;
                    Fsr4::remove_leftovers(s.game_folders()).await;
                    let finished = s.change(install::finish_pending).await;
                    if finished > 0 {
                        info!(
                            "took out {finished} game(s) whose turn-on or turn-off did not finish"
                        );
                    }
                    s.startup_scan.send_replace(true);
                });
            }
            ready.set(); // also after a failure: the calls then answer instead of hanging
        })
        .on_unload(move || async move { s19.unload() })
        // Decky runs this on every plugin *update* too (an update is uninstall + install), so tearing games down here
        // would switch FSR4 off everywhere on each update. Games stay as they are and the manifest survives in the
        // settings folder; "Turn off FSR4 and restore all games" in the panel is the full cleanup before an uninstall.
        .on_uninstall(move || async move {
            info!(
                "uninstall/update: leaving {} game(s) configured",
                fsr4.manifest.borrow().entries.len()
            );
        })
}

fn main() {
    // without these folders every path would be relative to wherever the process was started
    let folders = (
        dk::user_home(),
        dk::plugin::plugin_dir(),
        dk::plugin::settings_dir(),
        dk::plugin::runtime_dir(),
    );
    let (Ok(home), Some(plugin_dir), Some(settings_dir), Some(data_dir)) = folders else {
        eprintln!(
            "FSR4 Injector cannot start: Decky did not say where the home, plugin, settings and data folders are"
        );
        std::process::exit(1);
    };
    let paths = Paths {
        home,
        plugin_dir,
        settings_dir,
        data_dir,
        os_release: PathBuf::from(env::OS_RELEASE),
        dri: PathBuf::from(gpu::DRI),
        sysfs: PathBuf::from(gpu::SYSFS),
    };
    plugin(Rc::new(Fsr4::new(paths)), Ready::new()).run()
}
