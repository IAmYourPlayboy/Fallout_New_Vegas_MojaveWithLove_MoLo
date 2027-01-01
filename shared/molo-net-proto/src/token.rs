use std::sync::atomic::{AtomicBool, Ordering};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::{
    ProtoError, CHALLENGE_TTL_SEC, MAX_POW_DIFFICULTY, MAX_TOKEN_TTL_SEC, MIN_POW_DIFFICULTY,
    TOKEN_B64_LEN, TOKEN_RAW_LEN, TOKEN_REFRESH_WINDOW_SEC,
};

type HmacSha256 = Hmac<Sha256>;

pub const MAX_KEYRING_KEYS: usize = 4;
const TOKEN_VER_V1: u8 = 1;
const POW_CHALLENGE_DOMAIN: &[u8] = b"molo-pow-v1:";
const POW_SOLUTION_DOMAIN: &[u8] = b"molo-pow-sol-v1:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenClaims {
    pub ver: u8,
    pub peer_id: u64,
    pub issued_at: u32,
    pub exp: u32,
    pub kid: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowChallenge {
    pub challenge_id: u64,
    pub ts_sec: u32,
    pub difficulty: u8,
    pub mac: [u8; 16],
}

#[derive(Clone)]
pub struct KeyRing {
    primary_kid: u8,
    keys: Vec<(u8, [u8; 32])>,
}

impl std::fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyRing")
            .field("primary_kid", &self.primary_kid)
            .field("key_count", &self.keys.len())
            .finish()
    }
}

impl KeyRing {
    pub fn new(primary_kid: u8, keys: Vec<(u8, [u8; 32])>) -> Result<Self, ProtoError> {
        if keys.is_empty() || keys.len() > MAX_KEYRING_KEYS {
            return Err(ProtoError::InvalidToken("keyring must contain 1..=4 keys"));
        }
        if !keys.iter().any(|(k, _)| *k == primary_kid) {
            return Err(ProtoError::InvalidToken("primary_kid not found in keyring"));
        }
        Ok(Self { primary_kid, keys })
    }

    pub fn primary_kid(&self) -> u8 {
        self.primary_kid
    }

    fn key_for(&self, kid: u8) -> Option<&[u8; 32]> {
        self.keys.iter().find(|(k, _)| *k == kid).map(|(_, s)| s)
    }

    pub fn mint_token(
        &self,
        peer_id: u64,
        now_sec: u32,
        ttl_sec: u32,
    ) -> Result<[u8; TOKEN_RAW_LEN], ProtoError> {
        if peer_id == 0 {
            return Err(ProtoError::InvalidToken("peer_id must be non-zero"));
        }
        if ttl_sec == 0 || ttl_sec > MAX_TOKEN_TTL_SEC {
            return Err(ProtoError::InvalidToken("invalid token ttl"));
        }
        let exp = now_sec
            .checked_add(ttl_sec)
            .ok_or(ProtoError::InvalidToken("token exp overflow"))?;
        let secret = self
            .key_for(self.primary_kid)
            .ok_or(ProtoError::InvalidToken("missing primary key"))?;

        let mut out = [0u8; TOKEN_RAW_LEN];
        out[0] = TOKEN_VER_V1;
        out[1..9].copy_from_slice(&peer_id.to_le_bytes());
        out[9..13].copy_from_slice(&now_sec.to_le_bytes());
        out[13..17].copy_from_slice(&exp.to_le_bytes());
        out[17] = self.primary_kid;

        let mut mac = HmacSha256::new_from_slice(secret)
            .map_err(|_| ProtoError::InvalidToken("hmac key error"))?;
        mac.update(&out[0..18]);
        let tag = mac.finalize().into_bytes();
        out[18..34].copy_from_slice(&tag[0..16]);
        Ok(out)
    }

    pub fn verify_token(
        &self,
        raw: &[u8; TOKEN_RAW_LEN],
        now_sec: u32,
    ) -> Result<TokenClaims, ProtoError> {
        let ver = raw[0];
        if ver != TOKEN_VER_V1 {
            return Err(ProtoError::InvalidToken("unsupported token version"));
        }
        let peer_id = u64::from_le_bytes(
            raw[1..9]
                .try_into()
                .map_err(|_| ProtoError::InvalidToken("peer_id slice"))?,
        );
        if peer_id == 0 {
            return Err(ProtoError::InvalidToken("zero peer_id"));
        }
        let issued_at = u32::from_le_bytes(
            raw[9..13]
                .try_into()
                .map_err(|_| ProtoError::InvalidToken("issued_at slice"))?,
        );
        let exp = u32::from_le_bytes(
            raw[13..17]
                .try_into()
                .map_err(|_| ProtoError::InvalidToken("exp slice"))?,
        );
        let kid = raw[17];

        let secret = self
            .key_for(kid)
            .ok_or(ProtoError::InvalidToken("unknown kid"))?;

        let mut mac = HmacSha256::new_from_slice(secret)
            .map_err(|_| ProtoError::InvalidToken("hmac key error"))?;
        mac.update(&raw[0..18]);
        mac.verify_truncated_left(&raw[18..34])
            .map_err(|_| ProtoError::InvalidToken("mac verification failed"))?;

        if issued_at > now_sec.saturating_add(60) {
            return Err(ProtoError::InvalidToken("token issued in the future"));
        }
        if exp > issued_at.saturating_add(MAX_TOKEN_TTL_SEC) {
            return Err(ProtoError::InvalidToken("token ttl exceeds max"));
        }
        if exp <= now_sec {
            return Err(ProtoError::TokenExpired);
        }

        Ok(TokenClaims {
            ver,
            peer_id,
            issued_at,
            exp,
            kid,
        })
    }

    pub fn needs_refresh(&self, claims: &TokenClaims, now_sec: u32) -> bool {
        claims.kid != self.primary_kid
            || claims.exp.saturating_sub(now_sec) < TOKEN_REFRESH_WINDOW_SEC
    }

    fn compute_challenge_mac(
        secret: &[u8; 32],
        challenge_id: u64,
        ts_sec: u32,
        difficulty: u8,
    ) -> Result<[u8; 16], ProtoError> {
        let mut mac = HmacSha256::new_from_slice(secret)
            .map_err(|_| ProtoError::InvalidChallenge("hmac key error"))?;
        mac.update(POW_CHALLENGE_DOMAIN);
        mac.update(&challenge_id.to_le_bytes());
        mac.update(&ts_sec.to_le_bytes());
        mac.update(&[difficulty]);
        let full = mac.finalize().into_bytes();
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&full[0..16]);
        Ok(tag)
    }

    pub fn issue_challenge(
        &self,
        challenge_id: u64,
        now_sec: u32,
        difficulty: u8,
    ) -> Result<PowChallenge, ProtoError> {
        if !(MIN_POW_DIFFICULTY..=MAX_POW_DIFFICULTY).contains(&difficulty) {
            return Err(ProtoError::InvalidChallenge("difficulty out of 18..=24"));
        }
        let secret = self
            .key_for(self.primary_kid)
            .ok_or(ProtoError::InvalidChallenge("missing primary key"))?;
        let mac = Self::compute_challenge_mac(secret, challenge_id, now_sec, difficulty)?;
        Ok(PowChallenge {
            challenge_id,
            ts_sec: now_sec,
            difficulty,
            mac,
        })
    }

    pub fn verify_challenge_and_pow(
        &self,
        ch: &PowChallenge,
        nonce: u64,
        now_sec: u32,
    ) -> Result<(), ProtoError> {
        if !(MIN_POW_DIFFICULTY..=MAX_POW_DIFFICULTY).contains(&ch.difficulty) {
            return Err(ProtoError::InvalidChallenge("difficulty out of 18..=24"));
        }
        if ch.ts_sec > now_sec.saturating_add(5) {
            return Err(ProtoError::InvalidChallenge("challenge ts in the future"));
        }
        if now_sec.saturating_sub(ch.ts_sec) > CHALLENGE_TTL_SEC {
            return Err(ProtoError::InvalidChallenge("challenge expired"));
        }
        let mut mac_ok = false;
        for (_, secret) in &self.keys {
            let mut mac = HmacSha256::new_from_slice(secret)
                .map_err(|_| ProtoError::InvalidChallenge("hmac key error"))?;
            mac.update(POW_CHALLENGE_DOMAIN);
            mac.update(&ch.challenge_id.to_le_bytes());
            mac.update(&ch.ts_sec.to_le_bytes());
            mac.update(&[ch.difficulty]);
            if mac.verify_truncated_left(&ch.mac).is_ok() {
                mac_ok = true;
                break;
            }
        }
        if !mac_ok {
            return Err(ProtoError::InvalidChallenge("challenge mac mismatch"));
        }
        if !verify_pow_solution(ch, nonce) {
            return Err(ProtoError::InvalidChallenge("invalid PoW nonce"));
        }
        Ok(())
    }
}

pub fn encode_token_b64(raw: &[u8; TOKEN_RAW_LEN]) -> String {
    URL_SAFE_NO_PAD.encode(raw)
}

pub fn decode_token_b64(encoded: &str) -> Result<[u8; TOKEN_RAW_LEN], ProtoError> {
    if encoded.len() != TOKEN_B64_LEN {
        return Err(ProtoError::InvalidToken("unexpected base64 token length"));
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded.as_bytes())
        .map_err(|_| ProtoError::InvalidToken("invalid base64url token"))?;
    let raw: [u8; TOKEN_RAW_LEN] = decoded
        .try_into()
        .map_err(|_| ProtoError::InvalidToken("decoded token length mismatch"))?;
    Ok(raw)
}

pub fn encode_mac_b64(mac: &[u8; 16]) -> String {
    URL_SAFE_NO_PAD.encode(mac)
}

pub fn decode_mac_b64(encoded: &str) -> Result<[u8; 16], ProtoError> {
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded.as_bytes())
        .map_err(|_| ProtoError::InvalidChallenge("invalid base64url mac"))?;
    let mac: [u8; 16] = decoded
        .try_into()
        .map_err(|_| ProtoError::InvalidChallenge("decoded mac length mismatch"))?;
    Ok(mac)
}

fn leading_zero_bits(hash: &[u8; 32]) -> u32 {
    let mut total = 0u32;
    for &b in hash {
        if b == 0 {
            total += 8;
        } else {
            total += b.leading_zeros();
            break;
        }
    }
    total
}

pub fn verify_pow_solution(ch: &PowChallenge, nonce: u64) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(POW_SOLUTION_DOMAIN);
    hasher.update(ch.challenge_id.to_le_bytes());
    hasher.update(ch.ts_sec.to_le_bytes());
    hasher.update([ch.difficulty]);
    hasher.update(ch.mac);
    hasher.update(nonce.to_le_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    leading_zero_bits(&digest) >= u32::from(ch.difficulty)
}

pub fn solve_pow_cancellable(ch: &PowChallenge, cancel: &AtomicBool) -> Option<u64> {
    let mut prefix = Sha256::new();
    prefix.update(POW_SOLUTION_DOMAIN);
    prefix.update(ch.challenge_id.to_le_bytes());
    prefix.update(ch.ts_sec.to_le_bytes());
    prefix.update([ch.difficulty]);
    prefix.update(ch.mac);

    let target = u32::from(ch.difficulty);
    let mut nonce = 0u64;
    loop {
        if (nonce & 4095) == 0 && cancel.load(Ordering::Relaxed) {
            return None;
        }
        let mut h = prefix.clone();
        h.update(nonce.to_le_bytes());
        let digest: [u8; 32] = h.finalize().into();
        if leading_zero_bits(&digest) >= target {
            return Some(nonce);
        }
        nonce = nonce.checked_add(1)?;
    }
}
