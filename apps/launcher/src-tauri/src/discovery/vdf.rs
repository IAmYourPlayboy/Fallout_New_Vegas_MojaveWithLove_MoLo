use std::path::PathBuf;

use serde_json::Value;

fn extract_quoted_pair(line: &str) -> Option<(String, String)> {
    let mut parts = Vec::with_capacity(2);
    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '"' {
            let mut buf = String::new();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(next_ch) = chars.next() {
                        match next_ch {
                            '\\' => buf.push('\\'),
                            '"' => buf.push('"'),
                            other => {
                                buf.push('\\');
                                buf.push(other);
                            }
                        }
                    }
                } else if ch == '"' {
                    break;
                } else {
                    buf.push(ch);
                }
            }
            parts.push(buf);
            if parts.len() == 2 {
                break;
            }
        }
    }

    if parts.len() == 2 {
        let val = parts.pop()?;
        let key = parts.pop()?;
        Some((key, val))
    } else {
        None
    }
}

pub fn parse_library_folders_vdf(content: &str) -> Vec<PathBuf> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut libs = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = extract_quoted_pair(trimmed) {
            let is_modern_path = key.eq_ignore_ascii_case("path");
            let is_legacy_numeric_path = !key.is_empty()
                && key.chars().all(|c| c.is_ascii_digit())
                && (val.contains('\\') || val.contains('/') || val.contains(':'));
            if (is_modern_path || is_legacy_numeric_path) && !val.is_empty() {
                libs.push(PathBuf::from(val));
            }
        }
    }
    libs
}

pub fn parse_appmanifest_installdir(content: &str) -> Option<String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    for line in content.lines() {
        if let Some((key, val)) = extract_quoted_pair(line.trim()) {
            if key.eq_ignore_ascii_case("installdir") && !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

pub fn parse_epic_manifest_install_location(json_content: &str) -> Option<PathBuf> {
    let json_content = json_content
        .strip_prefix('\u{feff}')
        .unwrap_or(json_content);
    let doc: Value = serde_json::from_str(json_content).ok()?;
    let display = doc.get("DisplayName")?.as_str()?;
    let lower = display.to_ascii_lowercase();
    if !(lower.contains("fallout") && lower.contains("new vegas")) {
        return None;
    }
    let loc = doc.get("InstallLocation")?.as_str()?;
    if loc.is_empty() {
        None
    } else {
        Some(PathBuf::from(loc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_and_legacy_steam_libraryfolders_vdf() {
        let vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
        "label"     ""
    }
    "1"
    {
        "path"      "D:\\SteamLibrary"
    }
    "2"             "E:\\Games\\SteamLib"
}
"#;
        let libs = parse_library_folders_vdf(vdf);
        assert_eq!(
            libs,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary"),
                PathBuf::from(r"E:\Games\SteamLib"),
            ]
        );
    }

    #[test]
    fn parses_steam_appmanifest_installdir() {
        let acf_pcr = r#"
"AppState"
{
    "appid"         "22490"
    "name"          "Fallout: New Vegas PCR"
    "installdir"    "Fallout New Vegas enplczru"
}
"#;
        assert_eq!(
            parse_appmanifest_installdir(acf_pcr).as_deref(),
            Some("Fallout New Vegas enplczru")
        );

        let acf_ww = r#"
"AppState"
{
    "appid"         "22380"
    "installdir"    "Fallout New Vegas"
}
"#;
        assert_eq!(
            parse_appmanifest_installdir(acf_ww).as_deref(),
            Some("Fallout New Vegas")
        );
    }

    #[test]
    fn parses_epic_item_manifest_for_fnv_only() {
        let epic_fnv = r#"{
            "DisplayName": "Fallout: New Vegas",
            "InstallLocation": "D:\\EpicGames\\FalloutNewVegas"
        }"#;
        assert_eq!(
            parse_epic_manifest_install_location(epic_fnv),
            Some(PathBuf::from(r"D:\EpicGames\FalloutNewVegas"))
        );

        let epic_other = r#"{
            "DisplayName": "Rocket League",
            "InstallLocation": "D:\\EpicGames\\RocketLeague"
        }"#;
        assert_eq!(parse_epic_manifest_install_location(epic_other), None);
    }

    #[test]
    fn parses_epic_manifest_with_utf8_bom() {
        let with_bom = "\u{feff}{\"DisplayName\":\"Fallout: New Vegas\",\"InstallLocation\":\"D:\\\\Epic\\\\FNV\"}";
        assert_eq!(
            parse_epic_manifest_install_location(with_bom),
            Some(PathBuf::from(r"D:\Epic\FNV"))
        );
    }
}
