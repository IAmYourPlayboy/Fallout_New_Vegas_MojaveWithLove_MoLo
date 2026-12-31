pub mod discovery;
pub mod error;
pub mod ipc;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    if let Err(err) = builder.run(tauri::generate_context!()) {
        eprintln!("MoLo launcher error: {err}");
    }
}
