//! 人工标记：收藏、人工击杀数（0 有效，NULL 恢复自动）、锚点、备注、标签。独立于探测与同步数据。

use crate::db::now_ms;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub favorite: bool,
    pub kills_override: Option<i64>,
    pub anchor_ms: Option<i64>,
    pub anchor_source: Option<String>,
    pub note: Option<String>,
}

/// 变更：外层 None = 不改；kills_override: Some(None) = 清除覆盖恢复自动值。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnnotationChange {
    #[serde(default)]
    pub favorite: Option<bool>,
    #[serde(default, with = "double_opt")]
    pub kills_override: Option<Option<i64>>,
    #[serde(default, with = "double_opt")]
    pub anchor_ms: Option<Option<i64>>,
    #[serde(default, with = "double_opt")]
    pub note: Option<Option<String>>,
}

mod double_opt {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer, T: Serialize>(v: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            None => s.serialize_none(),
            Some(x) => x.serialize(s),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Ok(Some(Option::<T>::deserialize(d)?))
    }
}

pub fn get(c: &Connection, clip: &str) -> rusqlite::Result<Annotation> {
    Ok(c.query_row(
        "SELECT favorite, kills_override, anchor_ms, anchor_source, note FROM annotations WHERE clip_id=?1",
        params![clip],
        |r| {
            Ok(Annotation {
                favorite: r.get::<_, i64>(0)? != 0,
                kills_override: r.get(1)?,
                anchor_ms: r.get(2)?,
                anchor_source: r.get(3)?,
                note: r.get(4)?,
            })
        },
    )
    .optional()?
    .unwrap_or_default())
}

pub fn set(c: &Connection, clip: &str, ch: &AnnotationChange) -> rusqlite::Result<Annotation> {
    let mut a = get(c, clip)?;
    if let Some(f) = ch.favorite {
        a.favorite = f;
    }
    if let Some(k) = ch.kills_override {
        a.kills_override = k;
    }
    if let Some(an) = ch.anchor_ms {
        a.anchor_ms = an;
        a.anchor_source = an.map(|_| "manual".into());
    }
    if let Some(n) = &ch.note {
        a.note = n.clone();
    }
    c.execute(
        "INSERT INTO annotations(clip_id, favorite, kills_override, anchor_ms, anchor_source, note, updated_ms) VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(clip_id) DO UPDATE SET favorite=excluded.favorite, kills_override=excluded.kills_override, anchor_ms=excluded.anchor_ms,
           anchor_source=excluded.anchor_source, note=excluded.note, updated_ms=excluded.updated_ms",
        params![clip, a.favorite as i64, a.kills_override, a.anchor_ms, a.anchor_source, a.note, now_ms()],
    )?;
    Ok(a)
}

pub fn add_tag(c: &Connection, clip: &str, tag: &str) -> rusqlite::Result<()> {
    let tag = tag.trim();
    if tag.is_empty() {
        return Ok(());
    }
    c.execute("INSERT OR IGNORE INTO tags(name) VALUES(?1)", params![tag])?;
    c.execute("INSERT OR IGNORE INTO clip_tags(clip_id, tag_id) SELECT ?1, id FROM tags WHERE name=?2", params![clip, tag])?;
    Ok(())
}

pub fn remove_tag(c: &Connection, clip: &str, tag: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM clip_tags WHERE clip_id=?1 AND tag_id=(SELECT id FROM tags WHERE name=?2)", params![clip, tag])?;
    Ok(())
}

pub fn tags(c: &Connection, clip: &str) -> rusqlite::Result<Vec<String>> {
    let mut st = c.prepare("SELECT t.name FROM clip_tags ct JOIN tags t ON t.id=ct.tag_id WHERE ct.clip_id=?1 ORDER BY t.name")?;
    let v = st.query_map(params![clip], |r| r.get(0))?.filter_map(|x| x.ok()).collect();
    Ok(v)
}

/// 显示击杀数：人工覆盖（含 0）> 来源记录 > 文件名推断。
pub fn display_kills(c: &Connection, clip: &str) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT COALESCE(a.kills_override, cm.kills_auto, cl.name_kills, 0) FROM clips cl
         LEFT JOIN annotations a ON a.clip_id=cl.id LEFT JOIN clip_matches cm ON cm.clip_id=cl.id WHERE cl.id=?1",
        params![clip],
        |r| r.get(0),
    )
}
