//! 英雄 / 地图 / 模式 → 中文名。改编自 v0.26 mapping.py（其表源自 MIT 项目 717cc-chen/valorant-moments）。
// 本文件由脚本从 v0.26 mapping.py 生成，勿手改表。

pub const AGENTS: &[(&str, &str)] = &[
    ("Breach", "铁臂"),
    ("Jett", "婕风"),
    ("Raze", "雷兹"),
    ("Omen", "幽影"),
    ("Brimstone", "炼狱"),
    ("Phoenix", "不死鸟"),
    ("Sage", "贤者"),
    ("Sova", "猎枭"),
    ("Viper", "蝰蛇"),
    ("Cypher", "零"),
    ("Reyna", "芮娜"),
    ("Killjoy", "奇乐"),
    ("Skye", "斯凯"),
    ("Yoru", "夜露"),
    ("Astra", "星礈"),
    ("KAY/O", "K/O"),
    ("KAYO", "K/O"),
    ("Chamber", "尚勃勒"),
    ("Neon", "霓虹"),
    ("Fade", "黑梦"),
    ("Harbor", "海神"),
    ("Gekko", "盖可"),
    ("Deadlock", "钢锁"),
    ("Iso", "壹决"),
    ("Clove", "暮蝶"),
    ("Vyse", "维斯"),
    ("Tejo", "钛狐"),
    ("Waylay", "幻棱"),
    ("Veto", "禁灭"),
    ("Miks", "迷核"),
    ("Hush", "遐思"),
];
pub const MAPS: &[(&str, &str)] = &[
    ("duality", "源工重镇"),
    ("triad", "隐世修所"),
    ("bonsai", "霓虹町"),
    ("ascent", "亚海悬城"),
    ("port", "森寒冬港"),
    ("foxtrot", "微风岛屿"),
    ("canyon", "裂变峡谷"),
    ("pitt", "深海明珠"),
    ("jam", "莲华古城"),
    ("hurm_yard", "小镇"),
    ("hurm_alley", "商街"),
    ("hurm_bowl", "古城"),
    ("juliett", "日落之城"),
    ("hurm_helix", "渔市"),
    ("infinity", "幽邃地窟"),
    ("hurm_hightide", "乱次元"),
    ("hurm_hightide", "乱次元"),
    ("rook", "盐海矿镇"),
    ("plummet", "天枢云阙"),
    ("rangev2", "射击场"),
    ("range", "射击场"),
    ("skirmish_a", "遭遇战"),
    ("skirmish_b", "遭遇战"),
    ("duel_1", "遭遇战"),
    ("duel_2", "遭遇战"),
];
pub const MODE_KEYS: &[(&str, &str)] = &[
    ("/gamemodes/bomb/competitive", "竞技模式"),
    ("/gamemodes/bomb/unrated", "普通模式"),
    ("/gamemodes/swiftplay", "极速模式"),
    ("/gamemodes/spikerush", "爆能快攻"),
    ("/gamemodes/deathmatch", "死斗模式"),
    ("/gamemodes/teamdeathmatch", "团队乱斗"),
    ("/gamemodes/ggteam", "武装升级"),
    ("/gamemodes/hurm", "团队乱斗"),
    ("/gamemodes/snowball", "雪球大战"),
    ("/gamemodes/oneforall", "全员一心"),
    ("/gamemodes/retakematch", "回防模式"),
    ("/gamemodes/duel", "遭遇战"),
    ("/gamemodes/skirmish", "遭遇战"),
    ("/gamemodes/practice", "基础训练"),
    ("/gamemodes/shootingrange", "射击场"),
    ("/gamemodes/training", "基础训练"),
];
pub const MODE_FALLBACK: &[(&str, &str)] = &[
    ("gungame", "武装升级"),
    ("ggteam", "武装升级"),
    ("/gamemodes/bomb/bombgamemode", "普通模式"),
    ("/gamemodes/bomb", "普通模式"),
    ("competitive", "竞技模式"),
    ("swiftplay", "极速模式"),
    ("unrated", "普通模式"),
    ("deathmatch", "乱斗模式"),
    ("spikerush", "爆能快攻"),
    ("oneforall", "全员一心"),
    ("skirmish", "遭遇战"),
    ("premier", "冠军之旅"),
    ("snowball", "雪球大战"),
    ("range", "射击场"),
    ("training", "训练场"),
];

pub fn agent_cn(name: &str) -> String {
    AGENTS.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string()).unwrap_or_else(|| name.to_string())
}

pub fn map_cn(map_id: &str, map_name: &str) -> String {
    if !map_name.is_empty() {
        return map_name.to_string();
    }
    if map_id.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = map_id.trim_matches('/').split('/').filter(|p| !p.is_empty()).collect();
    for p in parts.iter().rev() {
        let low = p.to_lowercase();
        if let Some((_, v)) = MAPS.iter().find(|(k, _)| *k == low) {
            return v.to_string();
        }
    }
    parts.last().map(|s| s.to_string()).unwrap_or_default()
}

pub fn mode_cn(mode: &str) -> String {
    let hay = mode.to_lowercase().replace('\\', "/");
    if hay.is_empty() {
        return String::new();
    }
    for (k, v) in MODE_KEYS {
        if hay.starts_with(k) || hay.contains(&format!("/{}", k.trim_start_matches('/'))) {
            return v.to_string();
        }
    }
    for (k, v) in MODE_FALLBACK {
        if hay.contains(k) {
            return v.to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(agent_cn("Reyna"), "芮娜");
        assert_eq!(map_cn("/Game/Maps/Juliett/Juliett", ""), "日落之城");
        assert_eq!(mode_cn("/Game/GameModes/Bomb/Competitive"), "竞技模式");
    }
}
