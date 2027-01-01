use molo_net_proto::frame::SignalKind;
use tauri::State;

use crate::config::{load_config, save_config, validate_social_profile, SocialProfileConfig};
use crate::net::actor::{NetSnapshot, UiPresenceResponse};
use crate::state::AppState;

fn parse_u64_id(raw: &str, label: &str) -> Result<u64, String> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| format!("Некорректный идентификатор {label}."))
}

#[tauri::command]
pub fn get_social_profile(state: State<'_, AppState>) -> Result<SocialProfileConfig, String> {
    let _lock = state
        .config_mu
        .lock()
        .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
    let cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
    Ok(cfg.social)
}

#[tauri::command]
pub async fn save_social_profile(
    profile: SocialProfileConfig,
    state: State<'_, AppState>,
) -> Result<SocialProfileConfig, String> {
    let validated = validate_social_profile(&profile).map_err(|e| e.to_string())?;
    {
        let _lock = state
            .config_mu
            .lock()
            .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
        let mut cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
        cfg.social = validated.clone();
        save_config(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    }
    state
        .fos_source
        .set_encoding_pref(validated.fos_encoding.clone());
    if state.in_game.load(std::sync::atomic::Ordering::Acquire) {
        let _ = state.fos_source.refresh_if_due(true).await;
    }
    if let Some(net) = state.net.get() {
        net.update_profile(validated.clone()).await;
    }
    Ok(validated)
}

#[tauri::command]
pub fn net_sync_state(state: State<'_, AppState>) -> Result<NetSnapshot, String> {
    let Some(net) = state.net.get() else {
        return Ok(NetSnapshot::default());
    };
    Ok(net.snapshot())
}

#[tauri::command]
pub async fn net_switch_channel(channel_id: u16, state: State<'_, AppState>) -> Result<(), String> {
    if let Some(net) = state.net.get() {
        net.switch_channel(channel_id).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn net_mark_read(channel_id: u16, state: State<'_, AppState>) -> Result<(), String> {
    if let Some(net) = state.net.get() {
        net.mark_channel_read(channel_id).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn net_send_message(
    channel_id: u16,
    body: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let net = state
        .net
        .get()
        .ok_or_else(|| "Сетевой модуль ещё не инициализирован.".to_string())?;
    let id = net.send_message(channel_id, body).await?;
    Ok(id.to_string())
}

#[tauri::command]
pub async fn net_retry_outbox(
    client_msg_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let id = parse_u64_id(&client_msg_id, "client_msg_id")?;
    let net = state
        .net
        .get()
        .ok_or_else(|| "Сетевой модуль ещё не инициализирован.".to_string())?;
    net.retry_outbox(id).await
}

#[tauri::command]
pub async fn net_load_older(
    channel_id: u16,
    before_seq: String,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let seq = parse_u64_id(&before_seq, "before_seq")?;
    let net = state
        .net
        .get()
        .ok_or_else(|| "Сетевой модуль ещё не инициализирован.".to_string())?;
    net.load_older_history(channel_id, seq).await
}

#[tauri::command]
pub async fn net_fetch_presence(
    page: u32,
    limit: u32,
    in_game_only: bool,
    state: State<'_, AppState>,
) -> Result<UiPresenceResponse, String> {
    let net = state
        .net
        .get()
        .ok_or_else(|| "Сетевой модуль ещё не инициализирован.".to_string())?;
    let resp = net.fetch_presence(page, limit, in_game_only).await?;
    Ok(UiPresenceResponse::from(resp))
}

#[tauri::command]
pub async fn net_send_signal(
    target_peer_id: String,
    kind: u8,
    payload: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let target = parse_u64_id(&target_peer_id, "target_peer_id")?;
    let sig_kind = SignalKind::from_u8(kind)
        .map_err(|_| "Неизвестный тип сигнала (ожидается PartyInvite=1 или Wave=2).".to_string())?;
    let bytes = payload.unwrap_or_default().into_bytes();
    let net = state
        .net
        .get()
        .ok_or_else(|| "Сетевой модуль ещё не инициализирован.".to_string())?;
    net.send_signal(target, sig_kind, bytes).await
}

#[tauri::command]
pub async fn net_dismiss_invite(
    signal_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let id = parse_u64_id(&signal_id, "signal_id")?;
    if let Some(net) = state.net.get() {
        net.dismiss_invite(id).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn net_manual_reconnect(state: State<'_, AppState>) -> Result<(), String> {
    if let Some(net) = state.net.get() {
        net.manual_reconnect().await;
    }
    Ok(())
}
