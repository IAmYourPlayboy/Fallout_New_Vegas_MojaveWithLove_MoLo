use std::sync::atomic::AtomicBool;

use bytes::Bytes;
use molo_net_proto::frame::{
    encode_live_msg_template, patch_live_msg_seq_ts, AckKind, AckStatus, ChannelMeta, ClientFrame,
    ServerFrame, SignalKind, OP_LIVE_MSG, OP_PING, OP_PONG, OP_WELCOME,
};
use molo_net_proto::sanitize::{
    normalize_for_dedup, sanitize_optional_location, sanitize_text, validate_callsign, SanitizeKind,
};
use molo_net_proto::token::{
    decode_mac_b64, decode_token_b64, encode_mac_b64, encode_token_b64, solve_pow_cancellable,
    verify_pow_solution, KeyRing,
};
use molo_net_proto::{
    format_peer_tag, is_valid_builtin_channel, peer_discriminator, ProtoError, MAX_TOKEN_TTL_SEC,
    PROTO_VERSION, SERVER_FLAG_READ_ONLY, TOKEN_B64_LEN, TOKEN_RAW_LEN,
};

#[test]
fn discriminator_matches_xor_fold_formula() {
    let peer_id = 0x1122_3344_5566_7788u64;
    let expected = ((0x1122 ^ 0x3344 ^ 0x5566 ^ 0x7788) & 0xFFFF) as u16;
    assert_eq!(peer_discriminator(peer_id), expected);
    assert_eq!(
        format_peer_tag("Курьер", peer_id),
        format!("Курьер#{expected:04X}")
    );
    assert!(is_valid_builtin_channel(0));
    assert!(is_valid_builtin_channel(2));
    assert!(!is_valid_builtin_channel(3));
}

#[test]
fn sanitizer_enforces_url_bidi_control_zw_combining_and_limits() {
    assert_eq!(validate_callsign("  Курьер_NV  ").unwrap(), "Курьер_NV");
    assert!(validate_callsign("А").is_err());
    assert!(validate_callsign(&"Я".repeat(25)).is_err());
    assert!(validate_callsign("https://evil.ru").is_err());
    assert!(validate_callsign("t.me/spam").is_err());
    assert!(validate_callsign("bad\u{202E}bidi").is_err());
    assert!(validate_callsign("a\u{0301}\u{0302}\u{0303}b").is_err());
    assert!(validate_callsign("a\u{0301}\u{0302}b").is_ok());
    assert!(validate_callsign("\u{200B}\u{FEFF} ").is_err());

    assert_eq!(sanitize_optional_location("  ").unwrap(), "");
    assert_eq!(
        sanitize_optional_location("РЕПКОНН - офисы 1-го этажа").unwrap(),
        "РЕПКОНН - офисы 1-го этажа"
    );
    assert!(sanitize_optional_location("www.site.com").is_err());
    assert!(sanitize_optional_location("discord.gg/abc").is_err());
    assert!(sanitize_optional_location(&"Л".repeat(49)).is_err());

    assert!(sanitize_text(
        SanitizeKind::ChatBody,
        "Глянь https://www.example.com/path тут"
    )
    .is_ok());
    assert!(sanitize_text(SanitizeKind::ChatBody, "https://spam.example").is_err());
    assert!(sanitize_text(
        SanitizeKind::ChatBody,
        "Две ссылки https://a.com и http://b.com"
    )
    .is_err());
    assert!(sanitize_text(SanitizeKind::ChatBody, "текст https://a.com,https://b.com").is_err());
    assert!(sanitize_text(
        SanitizeKind::ChatBody,
        "текст https://a.com\u{00A0}https://b.com"
    )
    .is_err());
    assert!(sanitize_text(SanitizeKind::ChatBody, "текст https://a.com)www.b.com").is_err());
    assert!(sanitize_text(SanitizeKind::ChatBody, &"Ф".repeat(280)).is_ok());
    assert!(sanitize_text(SanitizeKind::ChatBody, &"Ф".repeat(281)).is_err());
    assert!(sanitize_text(SanitizeKind::ChatBody, &"😀".repeat(257)).is_err());

    assert_eq!(normalize_for_dedup("  ПрИвЕт!!!  ").chars().count(), 6);
    assert_eq!(normalize_for_dedup("+"), "+");
}

#[test]
fn token_roundtrip_refresh_rotation_and_pow_cancellable() {
    let k1 = [0x11u8; 32];
    let k2 = [0x22u8; 32];
    let ring_v1 = KeyRing::new(1, vec![(1, k1)]).unwrap();
    let now = 1_800_000_000u32;

    assert!(ring_v1.mint_token(0, now, MAX_TOKEN_TTL_SEC).is_err());
    assert!(ring_v1.mint_token(1, now, MAX_TOKEN_TTL_SEC + 1).is_err());

    let raw = ring_v1.mint_token(42, now, MAX_TOKEN_TTL_SEC).unwrap();
    assert_eq!(raw.len(), TOKEN_RAW_LEN);
    let b64 = encode_token_b64(&raw);
    assert_eq!(b64.len(), TOKEN_B64_LEN);
    assert_eq!(decode_token_b64(&b64).unwrap(), raw);

    let claims = ring_v1.verify_token(&raw, now + 100).unwrap();
    assert_eq!(claims.peer_id, 42);
    assert_eq!(claims.kid, 1);
    assert!(!ring_v1.needs_refresh(&claims, now + 100));
    assert!(ring_v1.needs_refresh(&claims, now + MAX_TOKEN_TTL_SEC - 1000));
    assert_eq!(
        ring_v1.verify_token(&raw, now + MAX_TOKEN_TTL_SEC + 1),
        Err(ProtoError::TokenExpired)
    );

    let mut tampered = raw;
    tampered[20] ^= 0xFF;
    assert!(ring_v1.verify_token(&tampered, now + 10).is_err());

    // Key rotation: old kid=1 still verifies, triggers refresh
    let ring_v2 = KeyRing::new(2, vec![(1, k1), (2, k2)]).unwrap();
    let old_claims = ring_v2.verify_token(&raw, now + 100).unwrap();
    assert!(ring_v2.needs_refresh(&old_claims, now + 100));

    // PoW challenge + mac b64 + cancel + solve
    let ch = ring_v2.issue_challenge(999, now, 18).unwrap();
    assert_eq!(decode_mac_b64(&encode_mac_b64(&ch.mac)).unwrap(), ch.mac);
    let pre_cancelled = AtomicBool::new(true);
    assert_eq!(solve_pow_cancellable(&ch, &pre_cancelled), None);

    let active = AtomicBool::new(false);
    let nonce = solve_pow_cancellable(&ch, &active).expect("must solve diff 18");
    assert!(verify_pow_solution(&ch, nonce));
    assert!(ring_v2
        .verify_challenge_and_pow(&ch, nonce, now + 5)
        .is_ok());
    assert!(ring_v2
        .verify_challenge_and_pow(&ch, nonce, now + 61)
        .is_err());
}

#[test]
fn all_10_opcodes_roundtrip_truncation_fuzz_and_live_msg_patch() {
    let tok = [0xABu8; TOKEN_RAW_LEN];
    let client_frames = vec![
        ClientFrame::Hello {
            proto_v: PROTO_VERSION,
            token: tok,
            callsign: "Курьер".into(),
            edition: 1,
            in_game: true,
            allow_invites: true,
            location: "Гудспрингс".into(),
            channel_id: 0,
            last_applied_seq: 123,
        },
        ClientFrame::SendMsg {
            channel_id: 1,
            client_msg_id: 777,
            body: "Привет, Мохаве!".into(),
        },
        ClientFrame::SetActivity {
            req_id: 5,
            callsign: "Курьер".into(),
            edition: 1,
            in_game: false,
            allow_invites: true,
            location: String::new(),
            active_channel_id: 2,
        },
        ClientFrame::Ping { nonce: 0x1234_5678 },
        ClientFrame::SignalSend {
            signal_id: 88,
            target_peer_id: 99,
            kind: SignalKind::Wave,
            payload: Bytes::from_static(b"hi"),
        },
    ];

    for frame in client_frames {
        let encoded = frame.encode().unwrap();
        let decoded = ClientFrame::decode(&encoded).unwrap();
        assert_eq!(decoded, frame);
        for cut in 0..encoded.len() {
            assert!(
                ClientFrame::decode(&encoded[..cut]).is_err(),
                "truncated client frame at cut={cut} must fail"
            );
        }
    }

    let server_frames = vec![
        ServerFrame::Welcome {
            session_id: 10,
            peer_id: 20,
            server_epoch: 30,
            server_ts_ms: 40,
            head_seq: 50,
            earliest_seq: 1,
            inline_count: 2,
            online_total: 100,
            in_game_total: 42,
            heartbeat_s: 35,
            refreshed_token: Some(tok),
            server_flags: SERVER_FLAG_READ_ONLY,
            min_client_ver: 300,
            channel_meta: vec![
                ChannelMeta {
                    channel_id: 0,
                    head_seq: 50,
                    slowmode_s: 0,
                },
                ChannelMeta {
                    channel_id: 1,
                    head_seq: 12,
                    slowmode_s: 5,
                },
            ],
            motd: "Добро пожаловать в Мохаве!".into(),
        },
        ServerFrame::Ack {
            ack_kind: AckKind::Chat,
            ref_id: 777,
            seq: 51,
            ts_ms: 9999,
            status: AckStatus::Muted,
        },
        ServerFrame::LiveMsg {
            channel_id: 0,
            seq: 51,
            ts_ms: 9999,
            author_id: 20,
            edition: 1,
            callsign: "Курьер".into(),
            body: "Привет!".into(),
        },
        ServerFrame::Drain {
            reconnect_min_ms: 500,
            reconnect_max_ms: 10_000,
        },
        ServerFrame::Pong {
            nonce: 0xDEAD_BEEF,
            online_total: 55,
            in_game_total: 12,
            server_flags: 0,
            ch_heads: vec![(0, 51), (1, 12), (2, 0)],
        },
        ServerFrame::SignalDeliver {
            signal_id: 88,
            from_peer_id: 20,
            from_callsign: "Курьер".into(),
            from_edition: 1,
            kind: SignalKind::PartyInvite,
            payload: Bytes::from_static(b"party"),
            ts_ms: 123456,
        },
    ];

    for frame in server_frames {
        let encoded = frame.encode().unwrap();
        let decoded = ServerFrame::decode(&encoded).unwrap();
        assert_eq!(decoded, frame);
        for cut in 0..encoded.len() {
            assert!(
                ServerFrame::decode(&encoded[..cut]).is_err(),
                "truncated server frame at cut={cut} must fail"
            );
        }
    }

    let mut tpl = encode_live_msg_template(2, 555, 1, "Курьер", "Тест патча").unwrap();
    patch_live_msg_seq_ts(&mut tpl, 9001, 1_777_000_000_000).unwrap();
    assert_eq!(tpl[0], (PROTO_VERSION << 6) | OP_LIVE_MSG);
    let parsed = ServerFrame::decode(&tpl).unwrap();
    assert_eq!(
        parsed,
        ServerFrame::LiveMsg {
            channel_id: 2,
            seq: 9001,
            ts_ms: 1_777_000_000_000,
            author_id: 555,
            edition: 1,
            callsign: "Курьер".into(),
            body: "Тест патча".into(),
        }
    );
}

#[test]
fn trailing_bytes_allowed_only_in_welcome_and_pong_and_corpus_rejects_malformed() {
    let mut welcome_bytes = ServerFrame::Welcome {
        session_id: 1,
        peer_id: 2,
        server_epoch: 3,
        server_ts_ms: 4,
        head_seq: 5,
        earliest_seq: 1,
        inline_count: 0,
        online_total: 1,
        in_game_total: 0,
        heartbeat_s: 35,
        refreshed_token: None,
        server_flags: 0,
        min_client_ver: 0,
        channel_meta: vec![],
        motd: String::new(),
    }
    .encode()
    .unwrap()
    .to_vec();
    welcome_bytes.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    assert!(matches!(
        ServerFrame::decode(&welcome_bytes),
        Ok(ServerFrame::Welcome { .. })
    ));

    let mut pong_bytes = ServerFrame::Pong {
        nonce: 7,
        online_total: 1,
        in_game_total: 0,
        server_flags: 0,
        ch_heads: vec![(0, 1)],
    }
    .encode()
    .unwrap()
    .to_vec();
    pong_bytes.extend_from_slice(&[1, 2, 3]);
    assert!(matches!(
        ServerFrame::decode(&pong_bytes),
        Ok(ServerFrame::Pong { .. })
    ));

    let mut ping_bytes = ClientFrame::Ping { nonce: 1 }.encode().unwrap().to_vec();
    ping_bytes.push(0x99);
    assert_eq!(
        ClientFrame::decode(&ping_bytes),
        Err(ProtoError::TrailingBytes)
    );

    let mut drain_bytes = ServerFrame::Drain {
        reconnect_min_ms: 500,
        reconnect_max_ms: 1000,
    }
    .encode()
    .unwrap()
    .to_vec();
    drain_bytes.push(0x00);
    assert_eq!(
        ServerFrame::decode(&drain_bytes),
        Err(ProtoError::TrailingBytes)
    );

    assert_eq!(
        ClientFrame::decode(&[(2 << 6) | OP_PING, 0, 0, 0, 0]),
        Err(ProtoError::UnsupportedVersion(2))
    );
    assert_eq!(
        ServerFrame::decode(&[(3 << 6) | OP_PONG, 0, 0, 0, 0]),
        Err(ProtoError::UnsupportedVersion(3))
    );

    let malicious_send = [
        (PROTO_VERSION << 6) | 0x03,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0xFF,
        0xFF,
        b'a',
    ];
    assert!(ClientFrame::decode(&malicious_send).is_err());

    let bad_utf8 = [
        (PROTO_VERSION << 6) | 0x03,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        2,
        0,
        0xFF,
        0xFE,
    ];
    assert_eq!(ClientFrame::decode(&bad_utf8), Err(ProtoError::InvalidUtf8));

    let trunc_welcome = [(PROTO_VERSION << 6) | OP_WELCOME, 1, 2, 3];
    assert!(ServerFrame::decode(&trunc_welcome).is_err());
}
