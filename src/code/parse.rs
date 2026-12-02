//! Tree-sitter parsing: definitions (classes, methods, functions) and call sites, per file.
//! Name-based on purpose: fast, local, no build needed. Calls are resolved by name later,
//! which is approximate; SCIP can replace that layer where a repo can produce an index.

use anyhow::{anyhow, Result};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Parser, Query, QueryCursor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Java,
    CSharp,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Go,
    Rust,
}

impl Lang {
    pub fn from_path(path: &str) -> Option<Lang> {
        let ext = path.rsplit('.').next()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "java" => Lang::Java,
            "cs" => Lang::CSharp,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "py" => Lang::Python,
            "go" => Lang::Go,
            "rs" => Lang::Rust,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Java => "java",
            Lang::CSharp => "csharp",
            Lang::TypeScript => "typescript",
            Lang::Tsx => "tsx",
            Lang::JavaScript => "javascript",
            Lang::Python => "python",
            Lang::Go => "go",
            Lang::Rust => "rust",
        }
    }

    fn language(self) -> Language {
        match self {
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
            Lang::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
        }
    }

    /// `@name` + `@def.<kind>` mark definitions; `@call` marks a called name.
    fn query(self) -> &'static str {
        match self {
            Lang::Java => {
                r#"
(class_declaration name: (identifier) @name) @def.class
(interface_declaration name: (identifier) @name) @def.interface
(enum_declaration name: (identifier) @name) @def.enum
(record_declaration name: (identifier) @name) @def.class
(method_declaration name: (identifier) @name) @def.method
(constructor_declaration name: (identifier) @name) @def.method
(method_invocation name: (identifier) @call)
(object_creation_expression type: (type_identifier) @call)
"#
            }
            Lang::CSharp => {
                r#"
(class_declaration name: (identifier) @name) @def.class
(interface_declaration name: (identifier) @name) @def.interface
(struct_declaration name: (identifier) @name) @def.class
(record_declaration name: (identifier) @name) @def.class
(enum_declaration name: (identifier) @name) @def.enum
(method_declaration name: (identifier) @name) @def.method
(constructor_declaration name: (identifier) @name) @def.method
(invocation_expression function: (identifier) @call)
(invocation_expression function: (member_access_expression name: (identifier) @call))
(object_creation_expression type: (identifier) @call)
"#
            }
            Lang::TypeScript | Lang::Tsx => {
                r#"
(class_declaration name: (type_identifier) @name) @def.class
(abstract_class_declaration name: (type_identifier) @name) @def.class
(interface_declaration name: (type_identifier) @name) @def.interface
(enum_declaration name: (identifier) @name) @def.enum
(function_declaration name: (identifier) @name) @def.function
(method_definition name: (property_identifier) @name) @def.method
(lexical_declaration (variable_declarator name: (identifier) @name value: [(arrow_function) (function_expression)])) @def.function
(call_expression function: (identifier) @call)
(call_expression function: (member_expression property: (property_identifier) @call))
(new_expression constructor: (identifier) @call)
"#
            }
            Lang::JavaScript => {
                r#"
(class_declaration name: (identifier) @name) @def.class
(function_declaration name: (identifier) @name) @def.function
(method_definition name: (property_identifier) @name) @def.method
(lexical_declaration (variable_declarator name: (identifier) @name value: [(arrow_function) (function_expression)])) @def.function
(call_expression function: (identifier) @call)
(call_expression function: (member_expression property: (property_identifier) @call))
(new_expression constructor: (identifier) @call)
"#
            }
            Lang::Python => {
                r#"
(class_definition name: (identifier) @name) @def.class
(function_definition name: (identifier) @name) @def.function
(call function: (identifier) @call)
(call function: (attribute attribute: (identifier) @call))
"#
            }
            Lang::Go => {
                r#"
(function_declaration name: (identifier) @name) @def.function
(method_declaration name: (field_identifier) @name) @def.method
(type_declaration (type_spec name: (type_identifier) @name)) @def.class
(call_expression function: (identifier) @call)
(call_expression function: (selector_expression field: (field_identifier) @call))
"#
            }
            Lang::Rust => {
                r#"
(function_item name: (identifier) @name) @def.function
(struct_item name: (type_identifier) @name) @def.class
(enum_item name: (type_identifier) @name) @def.enum
(trait_item name: (type_identifier) @name) @def.interface
(call_expression function: (identifier) @call)
(call_expression function: (field_expression field: (field_identifier) @call))
(call_expression function: (scoped_identifier name: (identifier) @call))
"#
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Def {
    pub name: String,
    /// class | interface | enum | method | function
    pub kind: String,
    /// Enclosing class/type, if any ("ClaimService" for ClaimService.load)
    pub container: Option<String>,
    /// 1-based, inclusive
    pub start_line: usize,
    pub end_line: usize,
    pub signature: String,
}

impl Def {
    pub fn qualified(&self) -> String {
        match &self.container {
            Some(c) => format!("{c}.{}", self.name),
            None => self.name.clone(),
        }
    }
    pub fn is_type(&self) -> bool {
        matches!(self.kind.as_str(), "class" | "interface" | "enum")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub name: String,
    pub line: usize,
    /// Index into `Parsed::defs` of the innermost callable containing this call.
    pub from: Option<usize>,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub defs: Vec<Def>,
    pub calls: Vec<Call>,
}

pub fn parse(lang: Lang, src: &str) -> Result<Parsed> {
    let language = lang.language();
    let mut parser = Parser::new();
    parser.set_language(&language).map_err(|e| anyhow!("{e}"))?;
    let tree = parser
        .parse(src, None)
        .ok_or_else(|| anyhow!("parse failed"))?;
    let query =
        Query::new(&language, lang.query()).map_err(|e| anyhow!("{} query: {e}", lang.name()))?;
    let names = query.capture_names();

    let mut defs: Vec<(Def, usize, usize)> = Vec::new(); // def + byte range
    let mut calls: Vec<(String, usize, usize)> = Vec::new(); // name, line, byte
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), src.as_bytes());
    while let Some(m) = matches.next() {
        let mut name: Option<String> = None;
        let mut def: Option<(String, tree_sitter::Node)> = None;
        for cap in m.captures {
            let cname = names[cap.index as usize];
            let text = cap
                .node
                .utf8_text(src.as_bytes())
                .unwrap_or_default()
                .to_string();
            if cname == "name" {
                name = Some(text);
            } else if let Some(kind) = cname.strip_prefix("def.") {
                def = Some((kind.to_string(), cap.node));
            } else if cname == "call" {
                calls.push((
                    text,
                    cap.node.start_position().row + 1,
                    cap.node.start_byte(),
                ));
            }
        }
        if let (Some(name), Some((kind, node))) = (name, def) {
            let start = node.start_position().row + 1;
            let end = node.end_position().row + 1;
            defs.push((
                Def {
                    name,
                    kind,
                    container: None,
                    start_line: start,
                    end_line: end,
                    signature: signature(src, node),
                },
                node.start_byte(),
                node.end_byte(),
            ));
        }
    }

    // Containers: the innermost type definition that encloses each def.
    let types: Vec<(String, usize, usize)> = defs
        .iter()
        .filter(|(d, _, _)| d.is_type())
        .map(|(d, s, e)| (d.name.clone(), *s, *e))
        .collect();
    for (d, s, e) in defs.iter_mut() {
        let (s, e) = (*s, *e);
        d.container = types
            .iter()
            .filter(|(n, ts, te)| *ts <= s && e <= *te && (*ts, *te) != (s, e) && n != &d.name)
            .min_by_key(|(_, ts, te)| te - ts)
            .map(|(n, _, _)| n.clone());
    }

    // Calls belong to the innermost non-type definition around them.
    let calls = calls
        .into_iter()
        .map(|(name, line, byte)| {
            let from = defs
                .iter()
                .enumerate()
                .filter(|(_, (d, s, e))| !d.is_type() && *s <= byte && byte < *e)
                .min_by_key(|(_, (_, s, e))| e - s)
                .map(|(i, _)| i);
            Call { name, line, from }
        })
        .collect();

    Ok(Parsed {
        defs: defs.into_iter().map(|(d, _, _)| d).collect(),
        calls,
    })
}

/// The declaration line(s) up to the body, trimmed: `public Claim load(String id) throws IOException`.
fn signature(src: &str, node: tree_sitter::Node) -> String {
    let text = node.utf8_text(src.as_bytes()).unwrap_or_default();
    let head: String = text.lines().take(4).collect::<Vec<_>>().join(" ");
    let cut = head.find(['{', '\n']).unwrap_or(head.len());
    let mut s = head[..cut].split_whitespace().collect::<Vec<_>>().join(" ");
    if s.ends_with(':') && s.contains("def ") {
        s.pop();
    }
    s.chars().take(220).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(p: &Parsed) -> Vec<String> {
        p.defs
            .iter()
            .map(|d| format!("{}:{}", d.kind, d.qualified()))
            .collect()
    }

    #[test]
    fn java() {
        let src = r#"
package com.acme;
public class ClaimService {
    private final Repo repo;
    public ClaimService(Repo repo) { this.repo = repo; }
    public Claim load(String id) {
        Claim c = repo.find(id);
        return validate(c);
    }
    private Claim validate(Claim c) { return c; }
}
interface Repo { Claim find(String id); }
"#;
        let p = parse(Lang::Java, src).unwrap();
        let n = names(&p);
        assert!(n.contains(&"class:ClaimService".into()), "{n:?}");
        assert!(n.contains(&"method:ClaimService.load".into()), "{n:?}");
        assert!(n.contains(&"interface:Repo".into()), "{n:?}");
        let load = p.defs.iter().position(|d| d.name == "load").unwrap();
        assert_eq!(p.defs[load].start_line, 6);
        assert!(
            p.defs[load]
                .signature
                .starts_with("public Claim load(String id)"),
            "{}",
            p.defs[load].signature
        );
        assert!(p
            .calls
            .iter()
            .any(|c| c.name == "validate" && c.from == Some(load)));
        assert!(p
            .calls
            .iter()
            .any(|c| c.name == "find" && c.from == Some(load)));
    }

    #[test]
    fn csharp() {
        let src = "namespace Acme { public class Policy { public void Renew(int y) { Audit(y); } void Audit(int y) {} } }";
        let n = names(&parse(Lang::CSharp, src).unwrap());
        assert!(n.contains(&"method:Policy.Renew".into()), "{n:?}");
    }

    #[test]
    fn typescript_and_tsx() {
        let src = "export class Api { get(id: string) { return fetchIt(id) } }\nexport const fetchIt = (id: string) => id\nfunction helper() {}\ninterface Claim { id: string }";
        let p = parse(Lang::TypeScript, src).unwrap();
        let n = names(&p);
        assert!(
            n.contains(&"method:Api.get".into())
                && n.contains(&"function:fetchIt".into())
                && n.contains(&"interface:Claim".into()),
            "{n:?}"
        );
        let tsx = "export function Card(p: {t: string}) { return <div>{format(p.t)}</div> }";
        let p = parse(Lang::Tsx, tsx).unwrap();
        assert!(names(&p).contains(&"function:Card".into()));
        assert!(p.calls.iter().any(|c| c.name == "format"));
    }

    #[test]
    fn python_go_rust_js() {
        let py = "class Loader:\n    def load(self, x):\n        return parse(x)\n\ndef parse(x):\n    return x\n";
        let n = names(&parse(Lang::Python, py).unwrap());
        assert!(
            n.contains(&"function:Loader.load".into()) && n.contains(&"function:parse".into()),
            "{n:?}"
        );
        let go = "package x\ntype Server struct{}\nfunc (s *Server) Run() { start() }\nfunc start() {}\n";
        let n = names(&parse(Lang::Go, go).unwrap());
        assert!(
            n.contains(&"method:Run".into()) && n.contains(&"class:Server".into()),
            "{n:?}"
        );
        let rs = "struct Store;\nimpl Store { fn open() -> Self { helper(); Store } }\nfn helper() {}\ntrait T {}\n";
        let n = names(&parse(Lang::Rust, rs).unwrap());
        assert!(
            n.contains(&"function:helper".into()) && n.contains(&"function:open".into()),
            "{n:?}"
        );
        let js = "class A { m() { b() } }\nfunction b() {}\n";
        let n = names(&parse(Lang::JavaScript, js).unwrap());
        assert!(n.contains(&"method:A.m".into()), "{n:?}");
    }
}
