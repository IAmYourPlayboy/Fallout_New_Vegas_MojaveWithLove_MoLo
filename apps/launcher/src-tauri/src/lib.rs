pub mod bridges;
pub mod commands;
pub mod config;
pub mod discovery;
pub mod error;
pub mod fos;
pub mod ini;
pub mod ipc;
pub mod launcher;
pub mod net;
pub mod profiles;
pub mod state;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use config::load_config;
use net::actor::{spawn_net_actor, NetActorConfig};
use net::ui_gate::spawn_ui_gate;
use state::{AppState, EXIT_CLEANING_UP, EXIT_READY, EXIT_RUNNING};
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app_state = AppState::new();
    let in_game_single = Arc::clone(&app_state.in_game);
    let exit_state = Arc::clone(&app_state.exit_state);
    let pow_cancel = Arc::clone(&app_state.pow_cancel);

    let builder = tauri::Builder::default()
        // Single-instance MUST be registered first; lock-free in_game check prevents D3D9 focus theft
        .plugin(tauri_plugin_single_instance::init(
            move |app, _args, _cwd| {
                if in_game_single.load(Ordering::Acquire) {
                    return;
                }
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            },
        ))
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .setup(|app| {
            let st = app.state::<AppState>();
            let initial_social = load_config(&st.data_dir)
                .map(|c| c.social)
                .unwrap_or_default();
            let fos_encoding_pref = initial_social.fos_encoding.clone();
            let activity_arc = Arc::clone(&st.bridge_activity);
            let net_cfg = NetActorConfig::production(
                st.data_dir.clone(),
                initial_social,
                activity_arc,
                Arc::clone(&st.pow_cancel),
            );
            let net_handle = tauri::async_runtime::block_on(async { spawn_net_actor(net_cfg) });
            let net_rx = net_handle.subscribe();

            // Unconditional UiGate: initialized even when net_enabled = false so ALL bridge:* and net:* flow here
            let ui_gate = spawn_ui_gate(app.handle().clone(), Arc::clone(&st.in_game), net_rx);
            let _ = st.ui_gate.set(ui_gate);
            let _ = st.net.set(net_handle.clone());

            // Debounced ReadDirectoryChangesW watcher for molo_save_atlas (ignores *.tmp & self-restored names)
            if let Some(saves_dir) = fos::default_saves_dir() {
                let cp = fos::codepage_from_pref(fos_encoding_pref.as_deref());
                bridges::save_atlas::spawn_saves_directory_watcher(
                    Arc::clone(&st.save_atlas),
                    saves_dir,
                    cp,
                );
            }

            // Lazy 20s FOS refresh poller (strictly no-op when !in_game; reads <= 4KB via spawn_blocking)
            let fos_bg = Arc::clone(&st.fos_source);
            let net_bg = net_handle;
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(20));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    ticker.tick().await;
                    if fos_bg.refresh_if_due(false).await {
                        net_bg.notify_activity_changed().await;
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::discover_installations,
            commands::add_custom_installation,
            commands::remove_custom_installation,
            commands::get_social_profile,
            commands::save_social_profile,
            commands::net_sync_state,
            commands::net_switch_channel,
            commands::net_mark_read,
            commands::net_send_message,
            commands::net_retry_outbox,
            commands::net_load_older,
            commands::net_fetch_presence,
            commands::net_send_signal,
            commands::net_dismiss_invite,
            commands::net_manual_reconnect,
            commands::list_profiles,
            commands::create_profile,
            commands::update_profile,
            commands::delete_profile,
            commands::set_active_profile,
            commands::get_bridge_state,
            commands::launch_game,
            commands::ping_engine,
            commands::read_game_ini,
            commands::save_game_ini,
            commands::list_ini_backups,
            commands::restore_ini_backup,
            commands::list_installation_plugins,
            commands::list_sdk_plugins,
            commands::trust_sdk_plugin,
            commands::set_profile_dev_mode,
            commands::get_save_atlas,
            commands::tag_save_branch,
            commands::restore_save_branch,
            commands::open_logs_dir,
        ]);

    let app = match builder.build(tauri::generate_context!()) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("MoLo launcher build error: {err}");
            return;
        }
    };

    app.run(move |app_handle, event| {
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            let cur = exit_state.load(Ordering::Acquire);
            if cur == EXIT_READY {
                return;
            }
            api.prevent_exit();
            if exit_state
                .compare_exchange(
                    EXIT_RUNNING,
                    EXIT_CLEANING_UP,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                pow_cancel.store(true, Ordering::Release);
                let handle_clone = app_handle.clone();
                let exit_clone = Arc::clone(&exit_state);
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(2), async {
                        if let Some(st) = handle_clone.try_state::<AppState>() {
                            let pipe = st.active_pipe.lock().await.take();
                            if let Some(p) = pipe {
                                p.shutdown();
                            }
                            if let Some(net) = st.net.get() {
                                net.flush_and_shutdown().await;
                            }
                        }
                    })
                    .await;
                    exit_clone.store(EXIT_READY, Ordering::Release);
                    handle_clone.exit(0);
                });
            }
        }
    });
}
