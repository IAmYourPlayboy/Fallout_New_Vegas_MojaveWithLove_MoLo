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
        .invoke_handler(tauri::generate_handler![
            commands::discover_installations,
            commands::add_custom_installation,
            commands::remove_custom_installation,
            commands::get_social_profile,
            commands::save_social_profile,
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
