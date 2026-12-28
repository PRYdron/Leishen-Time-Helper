use std::collections::HashSet;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    REG_SZ,
};

#[derive(Debug, Clone)]
pub struct BuiltinGameRule {
    pub aliases: &'static [&'static str],
    pub platform: &'static str,
    pub steam_appid: &'static str,
    pub epic_namespace: &'static str,
    pub exe_names: &'static [&'static str],
}

/// Known launcher / helper processes that must NEVER be mistaken for an actual running game.
pub const LAUNCHER_BLACKLIST: &[&str] = &[
    "steam",
    "steamservice",
    "steamwebhelper",
    "gameoverlayui",
    "epicgameslauncher",
    "epicwebhelper",
    "eosoverlayrenderer-win64-shipping",
    "wegame",
    "tgp_daemon",
    "rail",
    "railbrowser",
    "crossproxy",
    "riotclientservices",
    "riotclientux",
    "riotclientuxrender",
    "riotclientcrashhandler",
    "eadesktop",
    "eabackgroundservice",
    "ealauncher",
    "link2ea",
    "ubisoftconnect",
    "upc",
    "ubisoftgamelauncher",
    "battle.net",
    "agent",
    "leigod",
    "leigod_launcher",
    "hyp",
    "launcher",
    "crashreportclient",
    "easyanticheat",
    "easyanticheat_eos",
    "beservice",
    "vgc",
    "vgtray",
    "rockstarlauncher",
    "socialclubhelper",
    "goggalaxy",
    "playnite.desktopapp",
    "5eclient",
    "perfectworldarena",
];

pub const BUILTIN_RULES: &[BuiltinGameRule] = &[
    BuiltinGameRule { aliases: &["星露谷物语", "Stardew Valley"], platform: "Steam", steam_appid: "413150", epic_namespace: "", exe_names: &["Stardew Valley", "StardewModdingAPI", "StardewValley"] },
    BuiltinGameRule { aliases: &["文明6", "文明VI", "文明Ⅵ", "Civilization VI"], platform: "Steam/Epic", steam_appid: "289070", epic_namespace: "SidMeiersCivilizationVI", exe_names: &["CivilizationVI", "CivilizationVI_DX12"] },
    BuiltinGameRule { aliases: &["猛兽派对", "动物派对", "Party Animals"], platform: "Steam", steam_appid: "1260320", epic_namespace: "", exe_names: &["PartyAnimals"] },
    BuiltinGameRule { aliases: &["鹅鸭杀", "鹅鹅鸭", "Goose Goose Duck"], platform: "Steam", steam_appid: "1568590", epic_namespace: "", exe_names: &["Goose Goose Duck"] },
    BuiltinGameRule { aliases: &["双影奇境", "Split Fiction"], platform: "Steam/EA", steam_appid: "2001120", epic_namespace: "", exe_names: &["SplitFiction", "SplitFiction-Win64-Shipping"] },
    BuiltinGameRule { aliases: &["Stuck On Me"], platform: "Steam", steam_appid: "5596180", epic_namespace: "", exe_names: &["StuckOnMe-Win64-Shipping", "StuckOnMe"] },
    BuiltinGameRule { aliases: &["双人成行", "It Takes Two"], platform: "Steam/EA", steam_appid: "1426210", epic_namespace: "", exe_names: &["ItTakesTwo"] },
    BuiltinGameRule { aliases: &["绝地求生", "PUBG", "PUBG: BATTLEGROUNDS"], platform: "Steam", steam_appid: "578080", epic_namespace: "", exe_names: &["TslGame"] },
    BuiltinGameRule { aliases: &["反恐精英2", "CS2", "CSGO", "Counter-Strike 2"], platform: "Steam", steam_appid: "730", epic_namespace: "", exe_names: &["cs2"] },
    BuiltinGameRule { aliases: &["三角洲行动", "Delta Force"], platform: "Steam/WeGame", steam_appid: "2507950", epic_namespace: "", exe_names: &["DeltaForceClient-Win64-Shipping", "DeltaForceClient"] },
    BuiltinGameRule { aliases: &["Apex英雄", "Apex Legends"], platform: "Steam/EA", steam_appid: "1172470", epic_namespace: "", exe_names: &["r5apex", "r5apex_dx12"] },
    BuiltinGameRule { aliases: &["无畏契约", "Valorant"], platform: "WeGame/Riot", steam_appid: "", epic_namespace: "", exe_names: &["VALORANT-Win64-Shipping"] },
    BuiltinGameRule { aliases: &["英雄联盟", "League of Legends", "LOL"], platform: "WeGame/Riot", steam_appid: "", epic_namespace: "", exe_names: &["League of Legends", "LeagueClientUx"] },
    BuiltinGameRule { aliases: &["守望先锋", "Overwatch", "Overwatch 2"], platform: "Steam/Battle.net", steam_appid: "2357570", epic_namespace: "", exe_names: &["Overwatch"] },
    BuiltinGameRule { aliases: &["艾尔登法环", "Elden Ring"], platform: "Steam", steam_appid: "1245620", epic_namespace: "", exe_names: &["eldenring"] },
    BuiltinGameRule { aliases: &["永劫无间", "NARAKA", "NARAKA: BLADEPOINT"], platform: "Steam/Epic", steam_appid: "1203220", epic_namespace: "NarakaBladepoint", exe_names: &["NarakaBladepoint"] },
    BuiltinGameRule { aliases: &["堡垒之夜", "Fortnite"], platform: "Epic", steam_appid: "", epic_namespace: "Fortnite", exe_names: &["FortniteClient-Win64-Shipping"] },
    BuiltinGameRule { aliases: &["幻兽帕鲁", "Palworld"], platform: "Steam", steam_appid: "1623730", epic_namespace: "", exe_names: &["Palworld-Win64-Shipping"] },
    BuiltinGameRule { aliases: &["饥荒联机版", "Don't Starve Together"], platform: "Steam/WeGame", steam_appid: "322330", epic_namespace: "", exe_names: &["dontstarve_steam", "dontstarve_steam_x64"] },
    BuiltinGameRule { aliases: &["赛博朋克2077", "Cyberpunk 2077"], platform: "Steam/Epic", steam_appid: "1091500", epic_namespace: "Cyberpunk2077", exe_names: &["Cyberpunk2077"] },
    BuiltinGameRule { aliases: &["DOTA2", "刀塔2", "Dota 2"], platform: "Steam", steam_appid: "570", epic_namespace: "", exe_names: &["dota2"] },
    BuiltinGameRule { aliases: &["战地6", "Battlefield 6"], platform: "Steam/EA", steam_appid: "2807960", epic_namespace: "", exe_names: &["bf6"] },
    BuiltinGameRule { aliases: &["战地2042", "Battlefield 2042"], platform: "Steam/EA", steam_appid: "1517290", epic_namespace: "", exe_names: &["BF2042"] },
    BuiltinGameRule { aliases: &["战地5", "战地V", "Battlefield V"], platform: "Steam/EA", steam_appid: "1238810", epic_namespace: "", exe_names: &["bfv"] },
    BuiltinGameRule { aliases: &["战地1", "Battlefield 1"], platform: "Steam/EA", steam_appid: "1238840", epic_namespace: "", exe_names: &["bf1"] },
    BuiltinGameRule { aliases: &["原神", "Genshin Impact"], platform: "HoYoverse", steam_appid: "", epic_namespace: "GenshinImpact", exe_names: &["YuanShen", "GenshinImpact"] },
    BuiltinGameRule { aliases: &["崩坏：星穹铁道", "星穹铁道", "Honkai: Star Rail"], platform: "HoYoverse", steam_appid: "", epic_namespace: "", exe_names: &["StarRail"] },
    BuiltinGameRule { aliases: &["绝区零", "Zenless Zone Zero"], platform: "HoYoverse", steam_appid: "", epic_namespace: "", exe_names: &["ZenlessZoneZero"] },
    BuiltinGameRule { aliases: &["鸣潮", "Wuthering Waves"], platform: "Kuro/WeGame", steam_appid: "", epic_namespace: "", exe_names: &["Client-Win64-Shipping"] },
    BuiltinGameRule { aliases: &["逃离塔科夫", "Escape from Tarkov"], platform: "Standalone", steam_appid: "", epic_namespace: "", exe_names: &["EscapeFromTarkov"] },
    BuiltinGameRule { aliases: &["彩虹六号围攻", "彩虹六号", "Rainbow Six Siege"], platform: "Steam/Ubisoft", steam_appid: "359550", epic_namespace: "", exe_names: &["RainbowSix", "RainbowSix_Vulkan", "RainbowSix_DX11", "RainbowSix_BE"] },
    BuiltinGameRule { aliases: &["怪物猎人：荒野", "怪物猎人荒野", "Monster Hunter Wilds"], platform: "Steam", steam_appid: "2246340", epic_namespace: "", exe_names: &["MonsterHunterWilds"] },
    BuiltinGameRule { aliases: &["怪物猎人：世界", "怪物猎人世界", "Monster Hunter: World"], platform: "Steam", steam_appid: "582010", epic_namespace: "", exe_names: &["MonsterHunterWorld"] },
    BuiltinGameRule { aliases: &["黑神话：悟空", "黑神话悟空", "Black Myth: Wukong"], platform: "Steam/WeGame", steam_appid: "2358720", epic_namespace: "", exe_names: &["b1-Win64-Shipping"] },
    BuiltinGameRule { aliases: &["侠盗猎车手5", "GTA5", "GTA V", "Grand Theft Auto V"], platform: "Steam/Epic", steam_appid: "271590", epic_namespace: "GTAV", exe_names: &["GTA5", "GTA5_Enhanced"] },
    BuiltinGameRule { aliases: &["荒野大镖客2", "Red Dead Redemption 2", "RDR2"], platform: "Steam/Epic", steam_appid: "1174180", epic_namespace: "", exe_names: &["RDR2"] },
    BuiltinGameRule { aliases: &["使命召唤", "Call of Duty", "战区", "Warzone"], platform: "Steam/Battle.net", steam_appid: "1938090", epic_namespace: "", exe_names: &["cod"] },
    BuiltinGameRule { aliases: &["漫威争锋", "Marvel Rivals"], platform: "Steam/Epic", steam_appid: "2767030", epic_namespace: "", exe_names: &["Marvel-Win64-Shipping"] },
    BuiltinGameRule { aliases: &["流放之路2", "Path of Exile 2"], platform: "Steam/WeGame", steam_appid: "2694490", epic_namespace: "", exe_names: &["PathOfExileSteam", "PathOfExile_x64Steam", "PathOfExile"] },
    BuiltinGameRule { aliases: &["博德之门3", "Baldur's Gate 3"], platform: "Steam", steam_appid: "1086940", epic_namespace: "", exe_names: &["bg3", "bg3_dx11"] },
    BuiltinGameRule { aliases: &["地狱潜者2", "绝地潜兵2", "HELLDIVERS 2"], platform: "Steam", steam_appid: "553850", epic_namespace: "", exe_names: &["helldivers2"] },
    BuiltinGameRule { aliases: &["暗黑破坏神4", "Diablo IV"], platform: "Steam/Battle.net", steam_appid: "2344520", epic_namespace: "", exe_names: &["Diablo IV"] },
    BuiltinGameRule { aliases: &["魔兽世界", "World of Warcraft"], platform: "Battle.net", steam_appid: "", epic_namespace: "", exe_names: &["Wow", "WowClassic"] },
    BuiltinGameRule { aliases: &["火箭联盟", "Rocket League"], platform: "Epic/Steam", steam_appid: "252950", epic_namespace: "RocketLeague", exe_names: &["RocketLeague"] },
    BuiltinGameRule { aliases: &["糖豆人", "Fall Guys"], platform: "Epic/Steam", steam_appid: "1097150", epic_namespace: "FallGuys", exe_names: &["FallGuys_client_game"] },
];

pub fn normalize_name(input: &str) -> String {
    let stripped = strip_bracketed_suffix(input);
    stripped
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn strip_bracketed_suffix(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        match ch {
            '(' | '（' | '[' | '【' => depth += 1,
            ')' | '）' | ']' | '】' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

pub fn is_launcher_process(proc_name: &str) -> bool {
    let clean = proc_name
        .trim()
        .trim_end_matches(".exe")
        .trim_end_matches(".EXE")
        .to_ascii_lowercase();
    LAUNCHER_BLACKLIST.iter().any(|b| *b == clean)
}

pub fn find_rule(game_name: &str) -> Option<&'static BuiltinGameRule> {
    let n1 = normalize_name(game_name);
    let n_raw: String = game_name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect();
    if n1.is_empty() && n_raw.is_empty() {
        return None;
    }
    for rule in BUILTIN_RULES {
        for alias in rule.aliases {
            let a = normalize_name(alias);
            if a == n1 || a == n_raw {
                return Some(rule);
            }
        }
    }
    None
}

pub fn detect_platform(game_name: &str) -> &'static str {
    if let Some(r) = find_rule(game_name) {
        return r.platform;
    }
    let lower = game_name.to_lowercase();
    if lower.contains("steam") {
        "Steam"
    } else if lower.contains("epic") {
        "Epic"
    } else if lower.contains("wegame") || lower.contains("国服") {
        "WeGame"
    } else {
        "PC"
    }
}

/// Match a running game process from a set of active process base names (without `.exe`).
/// Launchers in `LAUNCHER_BLACKLIST` are explicitly excluded unless manually bound by the user.
pub fn match_game_process(
    game_name: &str,
    bound_exe: Option<&str>,
    running_procs: &HashSet<String>,
    allow_steam_registry: bool,
) -> Option<String> {
    if let Some(bound) = bound_exe {
        let b = bound.trim().trim_end_matches(".exe").trim_end_matches(".EXE");
        if !b.is_empty() {
            if let Some(hit) = running_procs.iter().find(|p| p.eq_ignore_ascii_case(b)) {
                return Some(hit.clone());
            }
            return None;
        }
    }

    if let Some(rule) = find_rule(game_name) {
        for candidate in rule.exe_names {
            if let Some(hit) = running_procs
                .iter()
                .find(|p| p.eq_ignore_ascii_case(candidate) && !is_launcher_process(p))
            {
                return Some(hit.clone());
            }
        }
        if allow_steam_registry && !rule.steam_appid.is_empty() && is_steam_app_running(rule.steam_appid) {
            return Some("Steam 运行状态".to_string());
        }
    }

    // Epic manifest match (checks installed Epic LaunchExecutable names)
    if let Some(epic_exe) = find_epic_executable_for_game(game_name) {
        if let Some(hit) = running_procs
            .iter()
            .find(|p| p.eq_ignore_ascii_case(&epic_exe) && !is_launcher_process(p))
        {
            return Some(hit.clone());
        }
    }

    // Safe normalized fuzzy fallback (never matches launchers)
    let title = normalize_name(game_name);
    if title.len() >= 4 {
        for p in running_procs {
            if is_launcher_process(p) {
                continue;
            }
            let pn = normalize_name(p);
            if pn == title || pn == format!("{}win64shipping", title) {
                return Some(p.clone());
            }
        }
    }

    None
}

fn read_hkcu_string(subkey: &str, value_name: &str) -> Option<String> {
    unsafe {
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let val: Vec<u16> = value_name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut reg_type = REG_SZ;
        let mut buf = vec![0u8; 1024];
        let mut len = buf.len() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok || len < 2 {
            return None;
        }
        let wide: Vec<u16> = buf[..(len as usize)]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&wide))
    }
}

fn is_steam_app_running(app_id: &str) -> bool {
    unsafe {
        let subkey = format!("Software\\Valve\\Steam\\Apps\\{}", app_id);
        let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let val: Vec<u16> = "Running\0".encode_utf16().collect();
        let mut reg_type = REG_DWORD;
        let mut data = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && data == 1
    }
}

fn find_epic_executable_for_game(game_name: &str) -> Option<String> {
    let manifest_dir = Path::new(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests");
    if !manifest_dir.is_dir() {
        return None;
    }
    let target = normalize_name(game_name);
    let entries = std::fs::read_dir(manifest_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("item") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else { continue };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else { continue };
        let disp = json.get("DisplayName").and_then(|v| v.as_str()).unwrap_or("");
        if normalize_name(disp) == target {
            if let Some(exe) = json.get("LaunchExecutable").and_then(|v| v.as_str()) {
                let stem = Path::new(exe).file_stem()?.to_str()?;
                if !is_launcher_process(stem) {
                    return Some(stem.to_string());
                }
            }
        }
    }
    None
}

pub fn steam_path() -> Option<PathBuf> {
    read_hkcu_string(r"Software\Valve\Steam", "SteamPath").map(PathBuf::from)
}

/// Find local cover artwork for a game from Steam library cache (hero/header/portrait).
pub fn find_game_cover(game_name: &str) -> Option<String> {
    let steam = steam_path()?;
    let cache = steam.join("appcache").join("librarycache");
    if !cache.is_dir() {
        return None;
    }
    let app_id = find_rule(game_name)
        .map(|r| r.steam_appid)
        .filter(|id| !id.is_empty());

    let candidate_ids: Vec<&str> = if let Some(id) = app_id {
        vec![id]
    } else if game_name.is_empty() {
        vec!["413150", "2001120", "1260320", "1568590", "289070", "730"]
    } else {
        vec![]
    };

    for id in candidate_ids {
        for part in ["library_hero.jpg", "header.jpg", "library_600x900.jpg"] {
            let p1 = cache.join(id).join(part);
            if p1.is_file() {
                return Some(p1.to_string_lossy().to_string());
            }
            let p2 = cache.join(format!("{}_{}", id, part));
            if p2.is_file() {
                return Some(p2.to_string_lossy().to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_is_excluded_from_auto_match() {
        assert!(is_launcher_process("Steam"));
        assert!(is_launcher_process("RiotClientServices.exe"));
        assert!(is_launcher_process("EpicGamesLauncher"));
        assert!(is_launcher_process("WeGame"));
        assert!(!is_launcher_process("VALORANT-Win64-Shipping"));
        assert!(!is_launcher_process("Stardew Valley"));
    }

    #[test]
    fn matches_builtin_and_manual_bound_games() {
        let mut procs = HashSet::new();
        procs.insert("RiotClientServices".to_string());
        procs.insert("VALORANT-Win64-Shipping".to_string());
        assert_eq!(
            match_game_process("无畏契约(国服)", None, &procs, false),
            Some("VALORANT-Win64-Shipping".to_string())
        );

        let mut only_launcher = HashSet::new();
        only_launcher.insert("RiotClientServices".to_string());
        assert_eq!(match_game_process("无畏契约", None, &only_launcher, false), None);

        let mut custom = HashSet::new();
        custom.insert("MyCustomGame".to_string());
        assert_eq!(
            match_game_process("未知测试游戏", Some("MyCustomGame.exe"), &custom, false),
            Some("MyCustomGame".to_string())
        );
    }
}
