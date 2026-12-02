//! Cheap, deterministic entity extraction. Runs on every capture with no model.
//! The LLM can add richer entities (topics, people, decisions) on demand.

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Entity {
    pub kind: String,
    pub key: String,
    pub label: String,
}

impl Entity {
    pub fn new(kind: &str, label: &str) -> Self {
        let label = label.trim().to_string();
        // "acme/widgets" (from git or GitHub) and "widgets" (from a VS Code title) are one repo.
        let key = if kind == "repo" {
            label
                .rsplit('/')
                .next()
                .unwrap_or(&label)
                .trim_end_matches(".git")
                .to_lowercase()
        } else {
            label.to_lowercase()
        };
        Self {
            kind: kind.into(),
            key,
            label,
        }
    }
}

static TICKET: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b([A-Z][A-Z0-9]{1,9}-\d{1,6})\b").unwrap());
static URL: Lazy<Regex> = Lazy::new(|| Regex::new(r#"https?://[^\s<>"')\]]+"#).unwrap());
static GH_PR: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"github\.com/([\w.-]+)/([\w.-]+)/(pull|issues)/(\d+)").unwrap());
static GH_REPO: Lazy<Regex> = Lazy::new(|| Regex::new(r"github\.com/([\w.-]+)/([\w.-]+)").unwrap());
static WIN_PATH: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"\b[A-Za-z]:\\(?:[^\\/:*?"<>|\r\n]+\\)*[^\\/:*?"<>|\r\n\s]+\.\w{1,6}\b"#).unwrap()
});
static SRC_FILE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b[\w.-]+\.(rs|java|kt|cs|ts|tsx|js|jsx|py|go|sql|yaml|yml|json|toml|xml|md|tf|sh|ps1|cbl|cob|jsp|gradle)\b")
        .unwrap()
});
static ERROR: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b(error\[E\d{4}\]|[A-Z]\w+(?:Exception|Error)\b|ORA-\d{5}|SQLSTATE\[\w+\]|HTTP\s?[45]\d\d)").unwrap()
});

/// Known window-title shapes -> (app label, context entities).
pub fn from_window(process: &str, title: &str) -> Vec<Entity> {
    let mut out = vec![Entity::new("app", &friendly_app(process))];
    let t = title.trim_start_matches('●').trim();
    let p = process.to_lowercase();

    if p.starts_with("code") || p.starts_with("cursor") || p.starts_with("windsurf") {
        // "file.rs - repo - Visual Studio Code"
        let parts: Vec<&str> = t.split(" - ").collect();
        if parts.len() >= 3 {
            push_file(&mut out, parts[0]);
            out.push(Entity::new("repo", parts[parts.len() - 2]));
        } else if parts.len() == 2 {
            out.push(Entity::new("repo", parts[0]));
        }
    } else if p.contains("idea")
        || p.contains("pycharm")
        || p.contains("rider")
        || p.contains("webstorm")
    {
        // JetBrains: "project – path/File.java" (en dash)
        let parts: Vec<&str> = t.split(" – ").collect();
        if parts.len() >= 2 {
            out.push(Entity::new("repo", parts[0]));
            if let Some(f) = parts.last().and_then(|s| s.rsplit(['/', '\\']).next()) {
                push_file(&mut out, f);
            }
        }
    } else if p == "devenv.exe" {
        // "Solution - Microsoft Visual Studio"
        if let Some(sol) = t.split(" - ").next() {
            out.push(Entity::new("repo", sol));
        }
    } else if p.contains("teams") {
        // "Chat | Person Name | Microsoft Teams"
        let parts: Vec<&str> = t.split(" | ").collect();
        if parts.len() >= 3 {
            out.push(Entity::new("thread", parts[1]));
        }
    } else if p == "outlook.exe" || p == "olk.exe" {
        // "Subject - you@corp.com - Outlook"
        if let Some(subj) = t.split(" - ").next() {
            if !subj.eq_ignore_ascii_case("inbox") {
                out.push(Entity::new("thread", subj));
            }
        }
    } else if is_browser(&p) {
        // "Page Title - Profile - Microsoft Edge"; keep the page title as a topic-ish node
        let page = t.split(" - ").next().unwrap_or(t);
        let page = page.split(" and ").next().unwrap_or(page); // "X and 3 more pages"
        if page.len() > 3 {
            out.push(Entity::new("page", page));
        }
    }

    out.extend(from_text(title));
    dedupe(out)
}

/// Entities from arbitrary text (clipboard, notes, AI answers).
pub fn from_text(text: &str) -> Vec<Entity> {
    let mut out = Vec::new();
    for c in TICKET.captures_iter(text) {
        let k = &c[1];
        // avoid things like UTF-8, SHA-256, ISO-8601
        if !matches!(
            k.split('-').next(),
            Some("UTF" | "SHA" | "ISO" | "HTTP" | "TLS" | "AES" | "RFC" | "ORA" | "CVE" | "PEP")
        ) {
            out.push(Entity::new("ticket", k));
        }
    }
    for m in URL.find_iter(text) {
        let u = m.as_str();
        if let Some(c) = GH_PR.captures(u) {
            out.push(Entity::new("repo", &format!("{}/{}", &c[1], &c[2])));
            let kind = if &c[3] == "pull" { "pr" } else { "issue" };
            out.push(Entity::new(kind, &format!("{}/{}#{}", &c[1], &c[2], &c[4])));
        } else if let Some(c) = GH_REPO.captures(u) {
            out.push(Entity::new("repo", &format!("{}/{}", &c[1], &c[2])));
        }
        if let Ok(parsed) = url::Url::parse(u) {
            if let Some(h) = parsed.host_str() {
                out.push(Entity::new("domain", h.trim_start_matches("www.")));
            }
        }
    }
    for m in WIN_PATH.find_iter(text) {
        if let Some(f) = m.as_str().rsplit('\\').next() {
            push_file(&mut out, f);
        }
    }
    for m in SRC_FILE.find_iter(text).take(10) {
        push_file(&mut out, m.as_str());
    }
    for c in ERROR.captures_iter(text).take(5) {
        out.push(Entity::new("error", &c[1]));
    }
    dedupe(out)
}

/// Rough guess at what's on the clipboard, used to pick default actions in the UI.
pub fn classify(text: &str) -> &'static str {
    let t = text.trim();
    let lines = t.lines().count();
    let codey = [
        "{", "}", ";", "fn ", "def ", "class ", "import ", "public ", "=>", "SELECT ", "const ",
    ]
    .iter()
    .filter(|k| t.contains(*k))
    .count();
    if ERROR.is_match(t)
        && (t.contains("    at ") || t.contains("Traceback") || t.contains("panicked"))
    {
        "stacktrace"
    } else if codey >= 2 && lines >= 2 {
        "code"
    } else if URL.is_match(t) && lines == 1 {
        "link"
    } else {
        "text"
    }
}

pub struct Redactor {
    patterns: Vec<Regex>,
}

impl Redactor {
    pub fn new(patterns: &[String]) -> Self {
        let patterns = patterns
            .iter()
            .filter_map(|p| match Regex::new(p) {
                Ok(r) => Some(r),
                Err(e) => {
                    tracing::warn!("bad redact pattern {p}: {e}");
                    None
                }
            })
            .collect();
        Self { patterns }
    }

    pub fn apply(&self, s: &str) -> String {
        let mut out = s.to_string();
        for r in &self.patterns {
            out = r.replace_all(&out, "[REDACTED]").into_owned();
        }
        out
    }
}

fn push_file(out: &mut Vec<Entity>, name: &str) {
    let name = name.trim();
    if name.contains('.') && name.len() < 120 && !name.contains(' ') {
        out.push(Entity::new("file", name));
    }
}

fn is_browser(p: &str) -> bool {
    ["msedge", "chrome", "firefox", "brave", "arc", "safari"]
        .iter()
        .any(|b| p.starts_with(b))
}

pub fn friendly_app(process: &str) -> String {
    let p = process.to_lowercase();
    let p = p.trim_end_matches(".exe");
    match p {
        "code" => "VS Code",
        "devenv" => "Visual Studio",
        "msedge" => "Edge",
        "chrome" => "Chrome",
        "ms-teams" | "teams" => "Teams",
        "outlook" | "olk" => "Outlook",
        "windowsterminal" | "wt" => "Terminal",
        "powershell" | "pwsh" => "PowerShell",
        "idea64" | "idea" => "IntelliJ",
        "explorer" => "Explorer",
        "excel" => "Excel",
        "winword" => "Word",
        "powerpnt" => "PowerPoint",
        "onenote" => "OneNote",
        "slack" => "Slack",
        other => return other.to_string(),
    }
    .to_string()
}

fn dedupe(mut v: Vec<Entity>) -> Vec<Entity> {
    let mut seen = std::collections::HashSet::new();
    v.retain(|e| seen.insert((e.kind.clone(), e.key.clone())));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(v: &[Entity]) -> Vec<String> {
        v.iter()
            .map(|e| format!("{}:{}", e.kind, e.label))
            .collect()
    }

    #[test]
    fn vscode_title() {
        let e = from_window("Code.exe", "● store.rs - cairn - Visual Studio Code");
        let k = kinds(&e);
        assert!(k.contains(&"file:store.rs".into()), "{k:?}");
        assert!(k.contains(&"repo:cairn".into()), "{k:?}");
        assert!(k.contains(&"app:VS Code".into()), "{k:?}");
    }

    #[test]
    fn teams_and_outlook() {
        let e = from_window("ms-teams.exe", "Chat | Ross Hardy | Microsoft Teams");
        assert!(kinds(&e).contains(&"thread:Ross Hardy".into()));
        let e = from_window(
            "OUTLOOK.EXE",
            "RE: Bedrock AIP quota - matt@example.com - Outlook",
        );
        assert!(kinds(&e).contains(&"thread:RE: Bedrock AIP quota".into()));
    }

    #[test]
    fn text_entities() {
        let t = "See DEVXP-1234 and https://github.com/acme/widgets/pull/42 — fails in C:\\src\\app\\Main.java with NullPointerException (UTF-8 ok)";
        let k = kinds(&from_text(t));
        assert!(k.contains(&"ticket:DEVXP-1234".into()), "{k:?}");
        assert!(!k.iter().any(|x| x.contains("UTF-8")), "{k:?}");
        assert!(k.contains(&"pr:acme/widgets#42".into()), "{k:?}");
        assert!(k.contains(&"repo:acme/widgets".into()), "{k:?}");
        assert!(k.contains(&"domain:github.com".into()), "{k:?}");
        assert!(k.contains(&"file:Main.java".into()), "{k:?}");
        assert!(k.contains(&"error:NullPointerException".into()), "{k:?}");
    }

    #[test]
    fn repo_names_merge() {
        assert_eq!(
            Entity::new("repo", "acme/widgets").key,
            Entity::new("repo", "widgets").key
        );
    }

    #[test]
    fn classify_clipboard() {
        assert_eq!(classify("fn main() {\n  println!(\"hi\");\n}"), "code");
        assert_eq!(classify("https://example.com/x"), "link");
        assert_eq!(
            classify("java.lang.NullPointerException: boom\n    at com.x.Main.run(Main.java:10)"),
            "stacktrace"
        );
    }

    #[test]
    fn redaction() {
        let r = Redactor::new(&crate::config::PrivacyConfig::default().redact_patterns);
        let s = r.apply("ssn 123-45-6789 key AKIAABCDEFGHIJKLMNOP password=hunter2");
        assert!(
            !s.contains("6789") && !s.contains("AKIA") && !s.contains("hunter2"),
            "{s}"
        );
    }
}
