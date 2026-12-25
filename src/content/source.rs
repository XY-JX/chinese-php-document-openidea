//! 项目源码卡片：开关开启时为框架/自定义符号生成悬浮。
//!
//! 远程符号命中链（`find_hits`/`find_definition`/`source_hover`）已随预热
//! 队列删除——事实由 `DocumentIndexer::index` 回填，请求路径零远程。


/// 在项目列表中定位当前文档所属项目（按路径前缀，找不到取第一个）。
pub fn locate_project<'a>(
    projects: &'a [openidea_plugin::host::Project],
    doc_path: &str,
) -> Option<&'a openidea_plugin::host::Project> {
    projects
        .iter()
        .find(|p| p.root().ok().is_some_and(|root| doc_path.starts_with(&root)))
        .or_else(|| projects.first())
}

/// PSR-4 映射缓存（项目根 → (前缀, 目录) 列表）。
/// composer.json 的 autoload.psr-4 一次读取，永久缓存。
pub fn psr4_mappings(project: &openidea_plugin::host::Project) -> Vec<(String, String)> {
    let Ok(root) = project.root() else { return Vec::new() };
    // 读 composer.json（一次调用，由调用方缓存）
    let Ok(text) = project.read_file("composer.json") else { return Vec::new() };
    parse_psr4_from_composer(&text, &root)
}

/// 从 composer.json 文本解析 PSR-4 映射（前缀 → 目录）。
/// 只提取 autoload.psr-4 段，不引入 JSON 解析器（wasm 体积纪律）。
fn parse_psr4_from_composer(text: &str, root: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    // 找 "psr-4" 段
    let Some(psr4_at) = text.find("\"psr-4\"") else { return out };
    let after = &text[psr4_at..];
    let Some(brace) = after.find('{') else { return out };
    let body = &after[brace + 1..];
    let Some(end) = body.find('}') else { return out };
    let section = &body[..end];
    // 解析 "App\": "src/" 对
    let bytes = section.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // 找第一个引号
        let Some(q1) = section[i..].find('"') else { break };
        let key_start = i + q1 + 1;
        let Some(q2) = section[key_start..].find('"') else { break };
        let key = &section[key_start..key_start + q2];
        // 跳过冒号和空格，找值
        let after_key = &section[key_start + q2 + 1..];
        let Some(vq1) = after_key.find('"') else { break };
        let val_start = key_start + q2 + 1 + vq1 + 1;
        let Some(vq2) = section[val_start..].find('"') else { break };
        let val = &section[val_start..val_start + vq2];
        // 规范化：前缀去尾部 \，目录去尾部 /
        let prefix = key.trim_end_matches("\\").to_string();
        let dir = val.trim_end_matches('/').trim_start_matches("./").to_string();
        if !prefix.is_empty() && !dir.is_empty() {
            out.push((prefix, dir));
        }
        i = val_start + vq2 + 1;
    }
    let _ = root;
    out
}

/// 从 composer.json 解析 autoload.files 列表（总是加载的 helper 文件）。
pub fn composer_autoload_files(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(files_at) = text.find("\"files\"") else { return out };
    let after = &text[files_at..];
    let Some(bracket) = after.find('[') else { return out };
    let body = &after[bracket + 1..];
    let Some(end) = body.find(']') else { return out };
    let section = &body[..end];
    // 提取引号里的文件路径
    let bytes = section.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(q1) = section[i..].find('"') else { break };
        let start = i + q1 + 1;
        let Some(q2) = section[start..].find('"') else { break };
        let path = &section[start..start + q2];
        if !path.is_empty() {
            out.push(path.to_string());
        }
        i = start + q2 + 1;
    }
    out
}

/// 从 FQN 计算**候选文件路径链**（按可信度排序，调用方逐个尝试读，读到即止）。
/// 覆盖真实 PHP 项目的自动加载约定——不能只认 composer PSR-4：
/// 1. composer `autoload.psr-4` 显式映射（最可信，命中即返回）；
/// 2. `App\`/`app\` 前缀（大小写不敏感）→ Laravel 的 `src/`/`app/` 与
///    **ThinkPHP 的 `application/`/`code/application/`**（qolai 等实际项目：
///    `app\api\model\PushModel` → `code/application/api/model/PushModel.php`）；
/// 3. 其他命名空间 → **ThinkPHP extend 自动加载**：完整命名空间路径落在
///    `extend/` 下（`tool\alliance\AllianceClient` → `code/extend/tool/alliance/AllianceClient.php`）；
/// 4. 通用兜底 `src/`、`app/`。上限 6 条——每次 miss 的读取成本有界。
pub fn psr4_candidates_for(fqn: &str, mappings: &[(String, String)]) -> Vec<String> {
    let fqn = fqn.trim_start_matches('\\');
    for (prefix, dir) in mappings {
        let prefix_bs = format!("{}\\", prefix);
        if let Some(rest) = fqn.strip_prefix(&prefix_bs) {
            return vec![format!("{}/{}.php", dir, rest.replace('\\', "/"))];
        }
    }
    let mut out = Vec::new();
    let is_app_ns = fqn.len() >= 4 && fqn.get(..4).is_some_and(|h| h.eq_ignore_ascii_case("app\\"));
    if is_app_ns && let Some(rest) = fqn.get(4..) {
        let rest = rest.replace('\\', "/");
        for dir in ["src", "app", "application", "code/application"] {
            out.push(format!("{}/{}.php", dir, rest));
        }
        return out;
    }
    // ThinkPHP 框架类（think\Request、think\Db…）：约定位置 thinkphp/library/think/。
    if fqn.get(..6).is_some_and(|h| h.eq_ignore_ascii_case("think\\")) {
        let rest = fqn.get(6..).map(|r| r.replace('\\', "/")).unwrap_or_default();
        if !rest.is_empty() {
            out.push(format!("thinkphp/library/think/{rest}.php"));
            out.push(format!("code/thinkphp/library/think/{rest}.php"));
        }
        return out;
    }
    let full = fqn.replace('\\', "/");
    out.push(format!("extend/{}.php", full));
    out.push(format!("code/extend/{}.php", full));
    out.push(format!("src/{}.php", full));
    out.push(format!("app/{}.php", full));
    out.truncate(6);
    out
}

/// 定向读一个文件并提取符号定义（PSR-4 路径已知，不需要搜索）。
/// 返回 (DefFact, 相对路径)。文件过大或读取失败返回 None。
pub fn extract_from_file(
    project: &openidea_plugin::host::Project,
    file_path: &str,
    symbol_name: &str,
    container: Option<&str>,
) -> Option<(crate::parse::facts::DefFact, String)> {
    match extract_from_file_ex(project, file_path, symbol_name, container, None) {
        FileExtract::Found(fact) => Some((*fact, file_path.to_string())),
        _ => None,
    }
}

/// 定向读取的三种结果——`NotFound` 携带**该文件的类声明的父类 FQN 列表**，
/// 供调用方沿继承链跨文件回溯（`$obj->baseMethod()` 的定义在父类文件里）。
pub enum FileExtract {
    Found(Box<crate::parse::facts::DefFact>),
    /// 文件可读但符号不在其中；附带类声明的父类 FQN（供继承链回溯）。
    NotFound(Vec<String>),
    Unreadable,
}

/// 同 [`extract_from_file`]，但保留「文件可读、符号不在」这一中间态并解析父类链。
/// `class_hint` 是目标类的短名（用于在文件里定位类声明、取其 extends/implements/use）；
/// 为 None 时用 container 推导。
pub fn extract_from_file_ex(
    project: &openidea_plugin::host::Project,
    file_path: &str,
    symbol_name: &str,
    container: Option<&str>,
    class_hint: Option<&str>,
) -> FileExtract {
    // 先查文件大小再读——read_file 会全量分配内存，超大文件直接爆 256MiB 上限。
    if project.stat(file_path).is_ok_and(|s| s.size > 256 * 1024) {
        return FileExtract::Unreadable;
    }
    let text = match project.read_file(file_path) {
        Ok(t) => t,
        Err(_) => return FileExtract::Unreadable,
    };
    if text.len() > 256 * 1024 {
        return FileExtract::Unreadable;
    }
    // 声明定位与容器归属交给共享的 decl_scan（与同文件抽取同一套语义，
    // define() 常量、枚举 case、类型常量、任意顺序修饰符全部覆盖）。
    let Some(decl) = crate::parse::decl_scan::find_declaration(&text, symbol_name) else {
        // 符号不在本文件——解析类声明的父类链，供跨文件继承回溯。
        let class_short = class_hint
            .map(str::to_string)
            .or_else(|| container.map(|c| crate::parse::receiver::short_name(c).to_string()));
        let parents = class_short.map(|cs| parent_fqns_in_file(&text, &cs)).unwrap_or_default();
        return FileExtract::NotFound(parents);
    };
    let range = crate::support::text::byte_range(&text, decl.ns, decl.ne);
    use crate::parse::decl_scan::DeclKind;
    let default_sig = match decl.kind {
        DeclKind::Define => format!("define('{}', ...);", symbol_name),
        DeclKind::EnumCase => format!("case {};", symbol_name),
        DeclKind::Const => format!("const {} = ...;", symbol_name),
        DeclKind::ClassLike => format!("class {}", symbol_name),
        DeclKind::Property => format!("${};", symbol_name),
        DeclKind::Function => format!("function {}()", symbol_name),
    };
    // 签名+docblock 按精确名字位置整行提取（无窗口错位问题）。
    let definition = crate::parse::source_docs::extract_definition_at(&text, decl.ns, decl.ne - decl.ns)
        .unwrap_or(crate::parse::source_docs::Definition {
            signature: default_sig,
            doc: None,
            deprecated: None,
        });
    // 容器：扫描到的归属（类方法/类常量/枚举 case）优先；类本身不挂容器；
    // 调用方传入的（use 导入解析出的类名）兜底。
    let container = if decl.kind == DeclKind::ClassLike {
        None
    } else {
        decl.container.or_else(|| container.map(str::to_string))
    };
    FileExtract::Found(Box::new(crate::parse::facts::DefFact {
        owner: file_path.to_string(),
        container,
        path: file_path.to_string(),
        relative: file_path.to_string(),
        range,
        definition,
    }))
}

/// 文件里 `class_short` 类声明的父类 FQN 列表（extends/implements/trait use，
/// 经该文件的导入与命名空间解析为 FQN）。符号在父类文件里定义时的回溯依据。
pub fn parent_fqns_in_file(text: &str, class_short: &str) -> Vec<String> {
    let scan = crate::parse::php_scan::scan(text);
    let Some(cls) = scan
        .classes
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(class_short))
    else {
        return Vec::new();
    };
    let ns = scan.namespace.as_deref().filter(|n| !n.is_empty());
    let mut out = Vec::new();
    for parent in &cls.parents {
        let raw = parent.trim_start_matches('\\');
        if raw.is_empty() {
            continue;
        }
        let short = crate::parse::receiver::short_name(raw);
        let fqn = if let Some(im) = scan.imports.iter().find(|im| im.alias.eq_ignore_ascii_case(short)) {
            im.fqn.clone()
        } else if raw.contains('\\') {
            raw.to_string()
        } else if let Some(ns) = ns {
            format!("{ns}\\{raw}")
        } else {
            raw.to_string()
        };
        if !out.contains(&fqn) {
            out.push(fqn);
        }
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psr4_path_for_basic() {
        let mappings = vec![("App".to_string(), "src".to_string())];
        assert_eq!(psr4_candidates_for("App\\Helper\\MyClass", &mappings).first().map(String::as_str), Some("src/Helper/MyClass.php"));
        assert_eq!(psr4_candidates_for("App\\MyClass", &mappings).first().map(String::as_str), Some("src/MyClass.php"));
    }

    #[test]
    fn psr4_path_for_fallback_app_prefix() {
        let mappings = vec![("Other".to_string(), "lib".to_string())];
        assert_eq!(psr4_candidates_for("App\\Helper\\MyClass", &mappings).first().map(String::as_str), Some("src/Helper/MyClass.php"));
    }

    #[test]
    fn psr4_candidates_thinkphp_application_and_extend_layouts() {
        // ThinkPHP 实际项目（qolai）：composer.json 无 autoload 段——
        // app\ → code/application/，tool\ → code/extend/tool/。
        let none: Vec<(String, String)> = vec![];
        let c = psr4_candidates_for("app\\api\\model\\PushModel", &none);
        assert!(c.contains(&"code/application/api/model/PushModel.php".to_string()), "{c:?}");
        assert!(c.contains(&"application/api/model/PushModel.php".to_string()), "{c:?}");
        let c = psr4_candidates_for("App\\Helper\\My", &none);
        assert!(c.contains(&"src/Helper/My.php".to_string()), "大写 App 前缀同样识别：{c:?}");
        let c = psr4_candidates_for("tool\\alliance\\AllianceClient", &none);
        assert!(c.contains(&"extend/tool/alliance/AllianceClient.php".to_string()), "ThinkPHP extend 自动加载：{c:?}");
        assert!(c.contains(&"code/extend/tool/alliance/AllianceClient.php".to_string()), "{c:?}");
        // ThinkPHP 框架类：think\Request → thinkphp/library/think/Request.php
        let c = psr4_candidates_for("think\\Request", &none);
        assert!(c.contains(&"thinkphp/library/think/Request.php".to_string()), "{c:?}");
        assert!(c.contains(&"code/thinkphp/library/think/Request.php".to_string()), "{c:?}");
        let c = psr4_candidates_for("think\\db\\Query", &none);
        assert!(c.contains(&"code/thinkphp/library/think/db/Query.php".to_string()), "{c:?}");
        // 显式 composer 映射最可信，命中即单条返回
        let mappings = vec![("App".to_string(), "lib".to_string())];
        assert_eq!(psr4_candidates_for("App\\X", &mappings), vec!["lib/X.php".to_string()]);
        // 候选有界
        assert!(psr4_candidates_for("a\\b\\c", &none).len() <= 6);
    }

    #[test]
    fn psr4_path_for_no_match() {
        // 新语义：无显式映射时不再返回 None——给出候选链（extend/src/app 兜底），
        // 由调用方逐个尝试读（ThinkPHP/Laravel 项目没有 composer 映射也要能解析）。
        let mappings = vec![("Other".to_string(), "lib".to_string())];
        let c = psr4_candidates_for("Vendor\\Pkg\\Cls", &mappings);
        assert!(c.contains(&"extend/Vendor/Pkg/Cls.php".to_string()), "{c:?}");
        assert!(c.contains(&"src/Vendor/Pkg/Cls.php".to_string()), "{c:?}");
    }

    #[test]
    fn psr4_path_for_leading_backslash() {
        let mappings = vec![("App".to_string(), "src".to_string())];
        assert_eq!(psr4_candidates_for("\\App\\MyClass", &mappings).first().map(String::as_str), Some("src/MyClass.php"));
    }

    #[test]
    fn parse_psr4_from_composer_basic() {
        let json = r#"{"autoload":{"psr-4":{"App\\":"src/","Tests\\":"tests/"}}}"#;
        let mappings = parse_psr4_from_composer(json, "/project");
        assert_eq!(mappings.len(), 2);
        assert!(mappings.iter().any(|(p, d)| p == "App" && d == "src"));
        assert!(mappings.iter().any(|(p, d)| p == "Tests" && d == "tests"));
    }

    #[test]
    fn parse_psr4_from_composer_empty() {
        assert!(parse_psr4_from_composer("{}", "/project").is_empty());
        assert!(parse_psr4_from_composer("not json", "/project").is_empty());
        assert!(parse_psr4_from_composer("", "/project").is_empty());
    }

    #[test]
    fn parse_psr4_from_composer_malformed() {
        // 缺引号、缺冒号、截断——不 panic，返回空或部分结果
        assert!(parse_psr4_from_composer(r#"{"autoload":{"psr-4":{}}}"#, "/p").is_empty());
        let _ = parse_psr4_from_composer(r#"{"autoload":{"psr-4":{"App""#, "/p");
        let _ = parse_psr4_from_composer(r#"{"autoload":{"psr-4":{"App\":"# , "/p");
    }

    #[test]
    fn composer_autoload_files_basic() {
        let json = r#"{"autoload":{"files":["app/helpers.php","app/constants.php"]}}"#;
        let files = composer_autoload_files(json);
        assert_eq!(files, vec!["app/helpers.php", "app/constants.php"]);
    }

    #[test]
    fn composer_autoload_files_empty() {
        assert!(composer_autoload_files("{}").is_empty());
        assert!(composer_autoload_files("").is_empty());
        assert!(composer_autoload_files(r#"{"autoload":{"files":[]}}"#).is_empty());
    }

    #[test]
    fn composer_autoload_files_malformed() {
        let _ = composer_autoload_files(r#"{"autoload":{"files":["unclosed"#);
        let _ = composer_autoload_files(r#"{"autoload":{"files":["a.php""#);
    }
}
