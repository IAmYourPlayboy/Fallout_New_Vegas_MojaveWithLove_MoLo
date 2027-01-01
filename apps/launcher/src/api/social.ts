import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime } from "./game";
import type { SocialProfileConfig } from "./types";

export async function getSocialProfile(): Promise<SocialProfileConfig> {
  if (!isTauriRuntime()) {
    return {
      callsign: "Курьер",
      share_game_activity: true,
      share_save_location: false,
      allow_invites: true,
      net_enabled: true,
      server_url: null,
      fos_encoding: null,
      ignore_list: [],
    };
  }
  return invoke<SocialProfileConfig>("get_social_profile");
}

export async function saveSocialProfile(
  profile: SocialProfileConfig,
): Promise<SocialProfileConfig> {
  if (!isTauriRuntime()) {
    return profile;
  }
  return invoke<SocialProfileConfig>("save_social_profile", { profile });
}
