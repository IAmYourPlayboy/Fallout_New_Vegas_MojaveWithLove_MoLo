pub mod commands;
pub mod config;
pub mod discovery;
pub mod error;
pub mod ini;
pub mod ipc;
pub mod launcher;
pub mod profiles;

use commands::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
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

    if let Err(err) = builder.run(tauri::generate_context!()) {
        eprintln!("MoLo launcher error: {err}");
    }
}
