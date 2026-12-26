//! 持久化抽象：大缓存优先落 `host::fs::plugin_dir()`（免授权、跨重启、无 storage 64MiB 限制），
//! 小状态与回退走 `storage`。读取时把 storage 旧数据一次性迁入 plugin_dir，之后不再回写 storage。

use openidea_plugin::host;

/// plugin_dir 文件前缀；storage 键直接沿用，文件名为 `kv-<key>`。
const FILE_PREFIX: &str = "kv-";

fn file_name(key: &str) -> String {
    let safe: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    format!("{FILE_PREFIX}{safe}")
}

fn plugin_path(key: &str) -> Option<String> {
    host::fs::plugin_dir().ok().map(|dir| format!("{dir}/{}", file_name(key)))
}

/// 读持久化值：plugin_dir 优先；缺失时回退 storage 并一次性迁入 plugin_dir。
/// 约定：plugin_dir 内空文件视为已删除（fs 无删除接口）。
pub(crate) fn persist_get(key: &str) -> Option<String> {
    if let Some(path) = plugin_path(key) {
        match host::fs::read_file(&path) {
            Ok(body) if !body.is_empty() => return Some(body),
            Ok(_) => return None,
            Err(_) => {
                // plugin_dir 无此文件：看 storage 是否有旧数据（一次性迁移）。
                if let Ok(Some(body)) = host::storage::get(key)
                    && !body.is_empty() {
                        let _ = host::fs::write_file(&path, &body);
                        let _ = host::storage::delete(key);
                        return Some(body);
                    }
                return None;
            }
        }
    }
    host::storage::get(key).ok().flatten()
}

/// 写持久化值：plugin_dir 优先，失败回退 storage。
pub(crate) fn persist_set(key: &str, body: &str) {
    if let Some(path) = plugin_path(key)
        && host::fs::write_file(&path, body).is_ok() {
            let _ = host::storage::delete(key);
            return;
        }
    let _ = host::storage::set(key, body);
}

/// 枚举前缀匹配的键（plugin_dir 与 storage 合并，去重）。
pub(crate) fn persist_keys(prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(dir) = host::fs::plugin_dir()
        && let Ok(entries) = host::fs::read_dir(&dir) {
            for entry in entries {
                if let Some(key) = entry.name.strip_prefix(FILE_PREFIX)
                    && key.starts_with(prefix) && !out.iter().any(|k| k == key) {
                        out.push(key.to_string());
                    }
            }
        }
    if let Ok(keys) = host::storage::keys(prefix) {
        for key in keys {
            if !out.iter().any(|k| k == &key) {
                out.push(key);
            }
        }
    }
    out
}

/// 删除前缀匹配的全部键（两介质）。
pub(crate) fn persist_delete_prefix(prefix: &str) {
    for key in persist_keys(prefix) {
        if let Some(path) = plugin_path(&key) {
            let _ = host::fs::write_file(&path, "");
        }
        let _ = host::storage::delete(&key);
    }
}



// ===== 持久化格式层（0.6.0 自 app.rs 迁出）：键常量与 save/load =====

use crate::app::{NavStore, UsageSample};
/// storage 键与格式版本：`v1 <generation>\n<name>\t<count>`。
pub(crate) const NAV_COUNTS_KEY: &str = "nav-counts";

/// 当前项目的索引代数（缓存键的一部分；项目重建后丢弃旧持久化数据）。
pub(crate) fn project_generation_tag() -> u64 {
    host::projects()
        .ok()
        .and_then(|projects| projects.into_iter().next())
        .and_then(|project| project.generation().ok())
        .unwrap_or(0)
}

/// 把用法计数写入持久化存储（轻量：只存计数，行文本样例由重索引自愈）。
pub(crate) fn save_nav_counts(counts: &[(String, usize)]) {
    let mut body = format!("v1 {}\n", project_generation_tag());
    for (name, count) in counts {
        body.push_str(&format!("{name}\t{count}\n"));
    }
    crate::support::persist::persist_set(NAV_COUNTS_KEY, &body);
}

/// 读取持久化计数；代数不符或格式不对则丢弃。
pub(crate) fn load_nav_counts() -> std::collections::HashMap<String, usize> {
    let Some(body) = crate::support::persist::persist_get(NAV_COUNTS_KEY) else {
        return std::collections::HashMap::new();
    };
    let mut lines = body.lines();
    let Some(header) = lines.next() else {
        return std::collections::HashMap::new();
    };
    let Some(tag) = header.strip_prefix("v1 ") else {
        return std::collections::HashMap::new();
    };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return std::collections::HashMap::new();
    }
    let mut out = std::collections::HashMap::new();
    for line in lines {
        if let Some((name, count)) = line.split_once('\t')
            && !name.is_empty()
            && let Ok(count) = count.parse::<usize>()
        {
            out.insert(name.to_ascii_lowercase(), count);
        }
    }
    out
}

/// 定义卡持久化：帧格式 `\u{2}键\u{3}定义文件\u{3}卡片`，64KB 分块 + meta 头（代数一致性）。
pub(crate) const NAV_CARDS_META_KEY: &str = "nav-cards-meta";
pub(crate) const NAV_CARDS_PREFIX: &str = "nav-cards-";
pub(crate) const NAV_CARDS_CHUNK: usize = 64 * 1024;
/// 单卡落盘上限与总预算：超预算丢卡（预热自愈），不做无谓膨胀。
/// 0.6.0 起落 plugin_dir（无 storage 64MiB 限制），预算相应放宽。
pub(crate) const NAV_CARD_MAX: usize = 32 * 1024;
pub(crate) const NAV_CARDS_BUDGET: usize = 8 * 1024 * 1024;

/// 事实持久化（0.5.28 用户方案1「索引持久化」）：defs + classes 落盘，
/// 重启后 activate 恢复 → 跨文件悬停首见即有卡，无需等待任何扫描。
/// 格式：每行一条记录，字段用 \x1f 分隔（PHP 源码不含该控制字符）；
/// D=定义事实、C=类。0.6.0 起落 plugin_dir，上限较 0.5.x 放宽一倍。
pub(crate) const FACTS_META_KEY: &str = "facts-store-meta";
pub(crate) const FACTS_PREFIX: &str = "facts-store-";
pub(crate) const FACTS_CHUNK: usize = 64 * 1024;
pub(crate) const FACTS_BUDGET: usize = 4 * 1024 * 1024;
pub(crate) const FACTS_MAX_DEFS: usize = 16384;
pub(crate) const FACTS_MAX_CLASSES: usize = 8000;
/// 用法样例持久化：R=引用、D=定义，每行「侧\x1f键\x1f路径\x1f行号\x1f行文本」。
pub(crate) const NAV_SAMPLES_KEY: &str = "nav-samples";
pub(crate) const NAV_SAMPLES_MAX: usize = 1500;
pub(crate) const NAV_SAMPLE_LINE_MAX: usize = 120;

/// 字段分隔（单元分隔符）：PHP 源码文本不会出现。
pub(crate) const FS: char = '\u{1f}';

pub(crate) fn sanitize_field(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// 把定义事实与类写入持久化存储（有界 + 分块 + 代数标记）。
pub(crate) fn save_facts(facts: &crate::parse::facts::FactStore) {
    let mut body = format!("v1 {}\n", project_generation_tag());
    let mut used = 0usize;
    let mut def_count = 0usize;
    for (name, fact) in facts.export_defs() {
        if def_count >= FACTS_MAX_DEFS || used >= FACTS_BUDGET {
            break;
        }
        let range = format!(
            "{}:{}:{}:{}",
            fact.range.start.line, fact.range.start.character, fact.range.end.line, fact.range.end.character
        );
        let summary = fact
            .definition
            .doc
            .as_ref()
            .map(|d| sanitize_field(&d.summary))
            .unwrap_or_default();
        let deprecated = fact.definition.deprecated.clone().unwrap_or_default();
        let line = format!(
            "D{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}",
            sanitize_field(&name),
            fact.container.clone().unwrap_or_default(),
            sanitize_field(&fact.path),
            sanitize_field(&fact.relative),
            range,
            sanitize_field(&fact.definition.signature),
            summary,
            sanitize_field(&deprecated),
        );
        used += line.len() + 1;
        body.push_str(&line);
        body.push('\n');
        def_count += 1;
    }
    let mut class_count = 0usize;
    for info in facts.export_classes() {
        if class_count >= FACTS_MAX_CLASSES || used >= FACTS_BUDGET {
            break;
        }
        let range = format!(
            "{}:{}:{}:{}",
            info.range.start.line, info.range.start.character, info.range.end.line, info.range.end.character
        );
        let line = format!(
            "C{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}{FS}{}",
            sanitize_field(&info.fqn),
            sanitize_field(&info.path),
            range,
            sanitize_field(&info.doc),
            u8::from(info.is_annotation),
            u8::from(info.is_enum),
        );
        used += line.len() + 1;
        body.push_str(&line);
        body.push('\n');
        class_count += 1;
    }
    if def_count == 0 && class_count == 0 {
        return;
    }
    crate::support::persist::persist_delete_prefix(FACTS_PREFIX);
    let bytes = body.as_bytes();
    let mut chunks: Vec<String> = Vec::new();
    let mut start = 0usize;
    while start < bytes.len() {
        let mut end = (start + FACTS_CHUNK).min(bytes.len());
        while end > start && !body.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            break;
        }
        chunks.push(body[start..end].to_string());
        start = end;
    }
    for (i, chunk) in chunks.iter().enumerate() {
        crate::support::persist::persist_set(&format!("{FACTS_PREFIX}{i}"), chunk);
    }
    crate::support::persist::persist_set(
        FACTS_META_KEY,
        &format!("v1 {}\n{}", project_generation_tag(), chunks.len()),
    );
}

/// 读取持久化事实并合并进事实表（代数不符则丢弃）。
pub(crate) fn load_facts(facts: &mut crate::parse::facts::FactStore) {
    use crate::parse::facts::{ClassInfo, DefFact};
    use crate::parse::source_docs::{Definition, DocComment};
    let Some(meta) = crate::support::persist::persist_get(FACTS_META_KEY) else { return };
    let mut lines = meta.lines();
    let Some(header) = lines.next() else { return };
    let Some(tag) = header.strip_prefix("v1 ") else { return };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return;
    }
    let chunks: usize = lines.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let mut body = String::new();
    for i in 0..chunks {
        if let Some(chunk) = crate::support::persist::persist_get(&format!("{FACTS_PREFIX}{i}")) {
            body.push_str(&chunk);
        }
    }
    let mut defs: Vec<(String, DefFact)> = Vec::new();
    let mut classes: Vec<ClassInfo> = Vec::new();
    for line in body.lines().skip(1) {
        let mut fields = line.split(FS);
        let Some(kind) = fields.next() else { continue };
        if kind == "D" {
            let (Some(name), Some(container), Some(path), Some(relative), Some(range), Some(sig), Some(summary), Some(deprecated)) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            let Some(rng) = parse_range(range) else { continue };
            defs.push((
                name.to_string(),
                DefFact {
                    owner: path.to_string(),
                    container: (!container.is_empty()).then(|| container.to_string()),
                    path: path.to_string(),
                    relative: relative.to_string(),
                    range: rng,
                    definition: Definition {
                        signature: sig.to_string(),
                        doc: (!summary.is_empty()).then(|| DocComment {
                            summary: summary.to_string(),
                            params: Vec::new(),
                            returns: None,
                            extra: Vec::new(),
                        }),
                        deprecated: (!deprecated.is_empty()).then(|| deprecated.to_string()),
                    },
                },
            ));
        } else if kind == "C" {
            let (Some(fqn), Some(path), Some(range), Some(doc), Some(annotation), is_enum) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next() == Some("1"),
            ) else {
                continue;
            };
            let Some(rng) = parse_range(range) else { continue };
            classes.push(ClassInfo {
                fqn: fqn.to_string(),
                path: path.to_string(),
                range: rng,
                doc: doc.to_string(),
                is_annotation: annotation == "1",
                is_enum,
            });
        }
    }
    if !defs.is_empty() {
        // 同 owner 换血：文件若已在本会话重新索引，持久化旧记录让位。
        let mut by_path: std::collections::HashMap<String, Vec<(String, DefFact)>> = std::collections::HashMap::new();
        for (name, fact) in defs {
            by_path.entry(fact.owner.clone()).or_default().push((name, fact));
        }
        for (path, entries) in by_path {
            let mut facts_clone = Vec::new();
            for (name, fact) in entries {
                // 只在文件尚无新记录时恢复（避免旧数据覆盖新鲜索引）。
                if facts.defs_of(&name).iter().all(|f| f.owner != path) {
                    facts_clone.push((name, fact));
                }
            }
            if !facts_clone.is_empty() {
                facts.merge_defs(&path, facts_clone);
            }
        }
    }
    if !classes.is_empty() {
        for info in classes {
            let path = info.path.clone();
            if facts.classes_named(crate::parse::receiver::short_name(&info.fqn)).is_empty() {
                facts.merge_classes(&path, vec![info]);
            }
        }
    }
}

/// `l1:c1:l2:c2` → Range。
pub(crate) fn parse_range(s: &str) -> Option<openidea_plugin::Range> {
    let mut it = s.split(':');
    let l1 = it.next()?.parse().ok()?;
    let c1 = it.next()?.parse().ok()?;
    let l2 = it.next()?.parse().ok()?;
    let c2 = it.next()?.parse().ok()?;
    Some(openidea_plugin::Range {
        start: openidea_plugin::Position::new(l1, c1),
        end: openidea_plugin::Position::new(l2, c2),
    })
}

/// 把用法样例写入持久化存储（有界）。
pub(crate) fn save_nav_samples(nav: &NavStore) {
    let samples = nav.export_samples(NAV_SAMPLES_MAX);
    if samples.is_empty() {
        return;
    }
    let mut body = format!("v1 {}\n", project_generation_tag());
    for (is_def, key, sample) in samples {
        let line = sanitize_field(&sample.line);
        let line = if line.chars().count() > NAV_SAMPLE_LINE_MAX {
            let cut: String = line.chars().take(NAV_SAMPLE_LINE_MAX).collect();
            format!("{cut}…")
        } else {
            line
        };
        body.push_str(&format!(
            "{}{FS}{}{FS}{}{FS}{}{FS}{}\n",
            if is_def { "D" } else { "R" },
            sanitize_field(&key),
            sanitize_field(&sample.path),
            sample.line_no,
            line
        ));
    }
    crate::support::persist::persist_set(NAV_SAMPLES_KEY, &body);
}

/// 读取持久化用法样例（代数不符则丢弃）。
pub(crate) fn load_nav_samples() -> Vec<(bool, String, UsageSample)> {
    let Some(body) = crate::support::persist::persist_get(NAV_SAMPLES_KEY) else {
        return Vec::new();
    };
    let mut lines = body.lines();
    let Some(header) = lines.next() else { return Vec::new() };
    let Some(tag) = header.strip_prefix("v1 ") else { return Vec::new() };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for line in lines {
        let mut fields = line.split(FS);
        let (Some(side), Some(key), Some(path), Some(line_no), Some(text)) =
            (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(line_no) = line_no.parse::<u32>() else { continue };
        out.push((
            side == "D",
            key.to_string(),
            UsageSample { path: path.to_string(), line_no, line: text.to_string() },
        ));
    }
    out
}

/// 把定义卡写入持久化存储（帧 + 64KB 分块）；先清旧块防残块错拼。
pub(crate) fn save_nav_cards(cards: &[(String, String, String)]) {
    let mut frames: Vec<String> = Vec::new();
    let mut used = 0usize;
    for (key, owner, card) in cards {
        let clipped;
        let mut body = card.as_str();
        if body.len() > NAV_CARD_MAX {
            let mut cut = NAV_CARD_MAX;
            while cut > 0 && !body.is_char_boundary(cut) {
                cut -= 1;
            }
            clipped = format!("{}\n\n…（落盘截断）", &body[..cut]);
            body = &clipped;
        }
        let frame = format!("\u{2}{key}\u{3}{owner}\u{3}{body}");
        if used + frame.len() > NAV_CARDS_BUDGET {
            break;
        }
        used += frame.len();
        frames.push(frame);
    }
    crate::support::persist::persist_delete_prefix(NAV_CARDS_PREFIX);
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for frame in frames {
        if !cur.is_empty() && cur.len() + frame.len() > NAV_CARDS_CHUNK {
            chunks.push(std::mem::take(&mut cur));
        }
        cur.push_str(&frame);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    for (i, chunk) in chunks.iter().enumerate() {
        crate::support::persist::persist_set(&format!("{NAV_CARDS_PREFIX}{i}"), chunk);
    }
    crate::support::persist::persist_set(
        NAV_CARDS_META_KEY,
        &format!("v1 {}\n{}", project_generation_tag(), chunks.len()),
    );
}

/// 读取持久化定义卡；代数不符或格式不对则整批丢弃（宁缺勿错拼）。
pub(crate) fn load_nav_cards() -> Vec<(String, String, String)> {
    let Some(meta) = crate::support::persist::persist_get(NAV_CARDS_META_KEY) else {
        return Vec::new();
    };
    let mut lines = meta.lines();
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    let Some(tag) = header.strip_prefix("v1 ") else {
        return Vec::new();
    };
    if tag.trim().parse::<u64>().ok() != Some(project_generation_tag()) {
        return Vec::new();
    }
    let chunks: usize = lines.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let mut body = String::new();
    for i in 0..chunks {
        if let Some(chunk) = crate::support::persist::persist_get(&format!("{NAV_CARDS_PREFIX}{i}")) {
            body.push_str(&chunk);
        }
    }
    let mut out = Vec::new();
    for part in body.split('\u{2}') {
        if part.is_empty() {
            continue;
        }
        let mut fields = part.splitn(3, '\u{3}');
        let (Some(key), Some(owner), Some(card)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        out.push((key.to_string(), owner.to_string(), card.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn round_trip_prefers_plugin_dir() {
        let _mock = MockHost::install();
        persist_set("demo-key", "value-1");
        assert_eq!(persist_get("demo-key").as_deref(), Some("value-1"));
        // plugin_dir 已有数据时 storage 不应残留
        assert!(host::storage::get("demo-key").unwrap().is_none());
    }

    #[test]
    fn migrates_legacy_storage_entry_once() {
        let _mock = MockHost::install();
        host::storage::set("legacy-key", "old-body").unwrap();
        assert_eq!(persist_get("legacy-key").as_deref(), Some("old-body"));
        // 迁移后 storage 清空、plugin_dir 持有
        assert!(host::storage::get("legacy-key").unwrap().is_none());
        assert_eq!(persist_get("legacy-key").as_deref(), Some("old-body"));
    }

    #[test]
    fn delete_then_get_is_none_and_prefix_ops_work() {
        let _mock = MockHost::install();
        persist_set("grp-a", "1");
        persist_set("grp-b", "2");
        persist_set("other", "3");
        assert!(persist_keys("grp-").len() >= 2);
        persist_delete_prefix("grp-");
        assert!(persist_get("grp-a").is_none());
        assert!(persist_get("grp-b").is_none());
        assert_eq!(persist_get("other").as_deref(), Some("3"));
    }
}
