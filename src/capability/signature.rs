//! 签名帮助：内置函数调用时给出中文参数说明。

use openidea_plugin::language_features::{LanguageFeatures, Parameter, ParameterLabel, Signature, SignatureHelp};
use openidea_plugin::providers::Document;
use openidea_plugin::{Position, text};

use crate::content::signature::{self, SignatureInfo};
use crate::parse::source_docs;

/// 从已解析签名构造签名帮助。
pub fn signature_help_for_info(info: &SignatureInfo) -> Option<SignatureHelp> {
    Some(build_help(info))
}

fn build_help(info: &SignatureInfo) -> SignatureHelp {
    let mut label = format!("{}(", info.name);
    let mut params = Vec::new();
    for (i, p) in info.params.iter().enumerate() {
        if i > 0 { label.push_str(", "); }
        let text = if p.type_hint.is_empty() {
            format!("${}", p.name)
        } else {
            format!("{} ${}", p.type_hint, p.name)
        };
        label.push_str(&text);
        let doc = if let Some(d) = &p.default {
            format!("默认值：{d}")
        } else if p.optional {
            "可选参数".to_string()
        } else {
            String::new()
        };
        let text_label = format!("{} ${}", p.type_hint, p.name);
        params.push(Parameter {
            label: ParameterLabel::Text(text_label.trim().to_string()),
            documentation: if doc.is_empty() { None } else { Some(doc) },
        });
    }
    label.push(')');
    if !info.return_type.is_empty() {
        label.push_str(": ");
        label.push_str(&info.return_type);
    }
    // 签名帮助说明：返回类型 + 中文一句话摘要（若有）
    let mut doc_line = String::new();
    if !info.return_type.is_empty() {
        doc_line.push_str(&format!("返回 `{}`", info.return_type));
    }
    if let Some(summary) = crate::content::docs::document_for(&info.name).and_then(|md| {
        md.lines()
            .find(|l| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with("```") && !t.starts_with("<?") && t != "---"
            })
            .map(|l| l.trim().trim_start_matches('*').trim().to_string())
    }) {
        if !doc_line.is_empty() {
            doc_line.push('。');
        }
        doc_line.push_str(&summary);
    }
    SignatureHelp {
        signatures: vec![Signature {
            label,
            documentation: if doc_line.is_empty() { None } else { Some(doc_line) },
            parameters: params,
        }],
        active_signature: 0,
        active_parameter: 0,
    }
}

/// 用 docblock 的参数说明填充签名帮助的参数文档（按参数名匹配）。
///
/// doc_params 形如 [(head, desc)]，来自 source_docs::DocComment::params。
pub fn with_param_docs(mut help: SignatureHelp, doc_params: &[(String, String)]) -> SignatureHelp {
    if let Some(sig) = help.signatures.first_mut() {
        for p in sig.parameters.iter_mut() {
            let name = match &p.label {
                ParameterLabel::Text(s) => s.rsplit('$').next().unwrap_or(s).trim().to_string(),
                ParameterLabel::Offsets(_) => continue,
            };
            // docblock 说明优先，保留已有的默认值/可选标注
            if let Some((_, desc)) = doc_params.iter().find(|(head, _)| {
                head.split_whitespace().any(|w| {
                    w.trim_start_matches('&').trim_start_matches('$') == name
                })
            }) && !desc.is_empty() {
                let extra = p.documentation.clone().unwrap_or_default();
                let merged = if extra.is_empty() || extra == "可选参数" {
                    desc.clone()
                } else {
                    format!("{desc}（{extra}）")
                };
                p.documentation = Some(merged);
            }
        }
    }
    help
}
/// 在光标处算出当前激活的参数下标，写入 SignatureHelp（作用于当前激活的形态）。
///
/// 传入 named 时优先按命名参数匹配形参名（PHP 8+ foo(name: $x)），匹配不到再按位置。
pub fn with_active_param(mut help: SignatureHelp, arg_index: u32, named: Option<&str>) -> SignatureHelp {
    let active = help.active_signature as usize;
    if let Some(sig) = help.signatures.get_mut(active) {
        let n = sig.parameters.len() as u32;
        let by_name = named.and_then(|want| {
            sig.parameters.iter().position(|p| match &p.label {
                ParameterLabel::Text(s) => s.contains(&format!("${want}")),
                ParameterLabel::Offsets(_) => false,
            })
        });
        help.active_parameter = match by_name {
            Some(i) => i as u32,
            None => {
                if n == 0 { 0 } else { arg_index.min(n - 1) }
            }
        };
    }
    help
}

/// 按已输入实参数选激活形态：优先「光标正落在该形态最后一个参数上」的精确匹配，
/// 否则取第一个还能容纳的形态（主形态在前）；变参视为总能容纳。
fn pick_active(infos: &[SignatureInfo], arg_index: u32) -> u32 {
    let fits = |info: &SignatureInfo| {
        let total = info.params.len() as u32;
        info.params.iter().any(|p| p.type_hint.contains("...")) || total > arg_index
    };
    let exact = infos
        .iter()
        .position(|info| info.params.len() as u32 == arg_index + 1 && fits(info));
    exact.or_else(|| infos.iter().position(fits)).unwrap_or(0) as u32
}

/// 签名帮助入口：内置函数 → 项目自定义函数。
pub fn builtin_signature_help(
    app: &crate::app::ChinesePhpDocument,
    doc: &Document,
    at: Position,
) -> Option<SignatureHelp> {
    let cursor = text::offset(&doc.text, at)?;
    let (name_start, _paren, arg_idx, named) = signature::active_call_arg(&doc.text, cursor)?;
    let name = &doc.text[name_start..doc.text[name_start..].find('(').map(|r| name_start + r)?];
    let name = name.trim();
    // 1. 内置函数文档表（多形态：主形态 + OVERLOADS 备选，按实参下标择优）
    if let Some(markdown) = crate::content::docs::document_for(name).or_else(|| crate::content::docs::original_for(name))
        && let Some(canonical) = signature::parse_signature(markdown)
    {
        let mut infos = vec![canonical];
        for line in signature::overloads_for(name) {
            if let Some(info) = signature::parse_signature_line(line) {
                infos.push(info);
            }
        }
        let active = pick_active(&infos, arg_idx as u32);
        let signatures: Vec<Signature> = infos
            .iter()
            .filter_map(signature_help_for_info)
            .flat_map(|h| h.signatures)
            .collect();
        let help = SignatureHelp { signatures, active_signature: active, active_parameter: 0 };
        return Some(with_active_param(help, arg_idx as u32, named.as_deref()));
    }
    // 2. 项目自定义函数（当前文档或符号索引）。掩码走缓存——签名帮助逐键触发，
    // 每次按键全文掩码一遍是纯浪费；定义行查找仍新鲜（新敲的定义立即可见）。
    let masked = app.cached_masked(&doc.text);
    if let Some(def) = source_docs::extract_definition_for_masked(&doc.text, &masked, name, "php")
        .or_else(|| app.definition_cached(&doc.path, name, None))
        && let Some(info) = signature::parse_signature_line(&def.signature)
        && let Some(help) = signature_help_for_info(&info) {
            // 用 docblock 的参数说明充实提示
            let doc_params: Vec<(String, String)> = def
                .doc
                .as_ref()
                .map(|d| d.params.clone())
                .unwrap_or_default();
            let help = with_param_docs(help, &doc_params);
            return Some(with_active_param(help, arg_idx as u32, named.as_deref()));
        }
    None
}

impl LanguageFeatures for crate::app::ChinesePhpDocument {
    fn signature_help(&mut self, doc: &Document, at: Position) -> Option<SignatureHelp> {
        if doc.language != "php" { return None; }
        if doc.text.len() > crate::app::MAX_DOCUMENT { return None; }
        builtin_signature_help(self, doc, at)
    }

    /// 「N 处用法」镜片：落在本文件定义行上，点击开用法内容页（图索引计数，零远程）。
    fn code_lenses(&mut self, doc: &Document) -> Vec<openidea_plugin::language_features::CodeLens> {
        if doc.language != "php" {
            return Vec::new();
        }
        let defs = self.nav.borrow().defs_for_path(&doc.path);
        let mut out = Vec::new();
        for (key, sample) in defs {
            let name = match key.rsplit_once('#') {
                Some((_, name)) => name.to_string(),
                None => key.rsplit('\\').next().unwrap_or(&key).to_string(),
            };
            let count = self.nav.borrow().count_for_name(&name);
            if count == 0 {
                continue;
            }
            let line = sample.line_no.saturating_sub(1);
            out.push(openidea_plugin::language_features::CodeLens {
                range: openidea_plugin::Range {
                    start: Position { line, character: 0 },
                    end: Position { line, character: 0 },
                },
                title: format!("{count} 处用法"),
                command: "show-usages".into(),
                argument: Some(name),
            });
        }
        out
    }
}


#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)] // 测试断言的固定下标（签名取 [0]/[1]）
    use super::*;

    fn document(source: &str) -> Document {
        Document { language: "php".into(), text: source.into(), ..Document::default() }
    }

    #[test]
    fn custom_function_signature_help() {
        let doc = document("<?php\nfunction greet(string $name, int $times = 1): string {}\ngreet($x, $y);\n");
        // 光标在 greet($x, |$y)
        let at = Position { line: 2, character: 11 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).expect("自定义函数应有签名帮助");
        let sig = &help.signatures[0];
        assert!(sig.label.contains("greet"), "{}", sig.label);
        assert_eq!(sig.parameters.len(), 2);
        assert_eq!(help.active_parameter, 1);
    }

    #[test]
    fn custom_fn_signature_help_carries_doc_params() {
        let doc = document("<?php\n/**\n * 打招呼\n * @param string $name 人名\n * @param int $times 次数\n * @return string\n */\nfunction greet(string $name, int $times = 1): string {}\ngreet($x, $y);\n");
        let at = Position { line: 8, character: 11 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).expect("自定义函数应有签名帮助");
        let p0 = &help.signatures[0].parameters[0];
        assert_eq!(p0.documentation.as_deref(), Some("人名"), "{:?}", p0);
        let p1 = &help.signatures[0].parameters[1];
        assert!(p1.documentation.as_deref().unwrap_or("").contains("次数"), "{:?}", p1);
    }

    #[test]
    fn signature_help_doc_includes_return_and_summary() {
        let doc = document("<?php\nstrpos($a, $b);\n");
        let at = Position { line: 1, character: 8 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).unwrap();
        let d = help.signatures[0].documentation.clone().unwrap_or_default();
        assert!(d.contains("返回"), "说明应含返回类型：{d}");
        assert!(d.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)), "说明应含中文摘要：{d}");
    }

    #[test]
    fn builtin_still_preferred_over_custom() {
        // 同名时内置表优先（文档更全）
        let doc = document("<?php\nfunction strlen(string $s): int {}\nstrlen($x);\n");
        let at = Position { line: 2, character: 8 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).expect("内置函数应有签名帮助");
        assert!(help.signatures[0].label.contains("string $string"), "应是内置 strlen 的签名：{}", help.signatures[0].label);
    }

    #[test]
    fn builtin_overloads_list_alternate_forms_and_activate_by_arity() {
        // strtr：两参形态（映射表）是备选；光标在第 2 个实参上恰好是它的末位 → 激活备选
        let doc = document("<?php\nstrtr($s, $x);\n");
        let at = Position { line: 1, character: 12 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).expect("strtr 应有签名帮助");
        assert_eq!(help.signatures.len(), 2, "{:?}", help.signatures.iter().map(|s| &s.label).collect::<Vec<_>>());
        assert!(help.signatures[0].label.contains("string $from"), "{}", help.signatures[0].label);
        assert!(help.signatures[1].label.contains("array $replace_pairs"), "{}", help.signatures[1].label);
        assert_eq!(help.active_signature, 1, "两参形态精确匹配末位实参");

        // strtok：单参续用形态 vs 双参初始化形态
        let doc = document("<?php\nstrtok($next);\n");
        let at = Position { line: 1, character: 12 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).unwrap();
        assert_eq!(help.signatures.len(), 2);
        assert_eq!(help.active_signature, 1, "单参调用 → 一参续用形态");

        let doc = document("<?php\nstrtok($s, $tok);\n");
        let at = Position { line: 1, character: 15 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).unwrap();
        assert_eq!(help.active_signature, 0, "双参调用 → 主形态");
    }

    #[test]
    fn builtin_variadic_form_stays_active_for_extra_args() {
        // max(…$values) 变参形态总能容纳；数组形态只接 1 个实参
        let doc = document("<?php\nmax(1, 2);\n");
        let at = Position { line: 1, character: 8 };
        let help = builtin_signature_help(&crate::app::ChinesePhpDocument::default(), &doc, at).unwrap();
        assert_eq!(help.signatures.len(), 2);
        assert_eq!(help.active_signature, 0, "第二个实参上仍是变参主形态");
    }
}
