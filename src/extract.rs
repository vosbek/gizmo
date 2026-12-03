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

/// Known window-title shapes -> the things the window is about. The app itself is not an
/// entity: it is `events.app` already.
pub fn from_window(process: &str, title: &str) -> Vec<Entity> {
    let mut out = Vec::new();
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
    } else {
        out.extend(work_entities(&friendly_app(process), t));
    }

    out.extend(from_text(title));
    dedupe(out)
}

/// What a non-editor window is about, from its title alone: a Teams chat or meeting (and the
/// colleague a 1:1 chat is with), an email conversation, a document, a Figma design, or a web
/// page. `app` is the friendly name (`friendly_app`). Unknown shapes give nothing.
pub fn work_entities(app: &str, title: &str) -> Vec<Entity> {
    let t = title.trim_start_matches('●').trim();
    let a = app.to_lowercase();
    let mut out = Vec::new();
    if t.is_empty() {
        return out;
    }
    if a.contains("teams") {
        teams_title(&mut out, t);
    } else if a == "outlook" || a == "olk" {
        outlook_title(&mut out, t);
    } else if a == "figma" {
        if let Some(name) = strip_figma(t) {
            push_named(&mut out, "design", name);
        }
    } else if is_browser(&a) {
        browser_title(&mut out, t);
    } else if let Some(office) = ["Word", "Excel", "PowerPoint"]
        .iter()
        .find(|o| a == o.to_lowercase())
    {
        // "Q3 pricing.docx - Word", "Board deck  -  Read-Only - PowerPoint"
        if let Some(name) = strip_last(t, office) {
            push_named(&mut out, "document", office_name(name));
        }
    } else if let Some(name) = segments(t).first().filter(|n| is_document_name(n)) {
        // Any viewer: "Rate filing.pdf - Adobe Acrobat Reader"
        push_named(&mut out, "document", name);
    }
    dedupe(out)
}

/// Title parts between dash separators (hyphen, en dash, em dash with spaces around).
fn segments(t: &str) -> Vec<&str> {
    static SEP: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+[-–—]\s+").unwrap());
    SEP.split(t).map(str::trim).collect()
}

/// `t` without a trailing " - <last>" (any dash). None if `t` doesn't end that way.
fn strip_last<'a>(t: &'a str, last: &str) -> Option<&'a str> {
    let head = t.trim_end().strip_suffix(last)?.trim_end();
    let head = head.strip_suffix(['-', '–', '—'])?;
    // A separator has space before the dash; "re-Word" is not one.
    head.ends_with(char::is_whitespace).then(|| head.trim_end())
}

fn push_named(out: &mut Vec<Entity>, kind: &str, name: &str) {
    let name = name.trim().trim_matches(['-', '–', '—', '|']).trim();
    if name.chars().count() > 1 && name.len() < 200 {
        out.push(Entity::new(kind, name));
    }
}

fn is_document_name(name: &str) -> bool {
    let n = name.to_lowercase();
    [".docx", ".doc", ".xlsx", ".xls", ".pptx", ".ppt", ".pdf"]
        .iter()
        .any(|ext| n.ends_with(ext) && n.len() > ext.len())
}

/// An office title without its state suffixes ("Read-Only", "Saved", ...).
fn office_name(name: &str) -> &str {
    const STATES: &[&str] = &[
        "read-only",
        "saved",
        "saved to this pc",
        "last saved by user",
        "compatibility mode",
        "protected view",
        "autorecovered",
        "repaired",
        "shared",
    ];
    let parts = segments(name);
    match parts.first() {
        Some(first)
            if parts[1..]
                .iter()
                .all(|p| STATES.contains(&p.to_lowercase().as_str())) =>
        {
            first
        }
        _ => name,
    }
}

fn strip_figma(t: &str) -> Option<&str> {
    strip_last(t, "Figma").or_else(|| strip_last(t, "FigJam"))
}

const TEAMS_NAV: &[&str] = &[
    "activity", "chat", "teams", "calendar", "calls", "files", "apps", "meeting", "onedrive",
    "search", "copilot",
];

/// "Chat | Ross Geller | Microsoft Teams", "Claims sync | Meeting | Microsoft Teams",
/// "Meeting with Ross Geller | Microsoft Teams".
fn teams_title(out: &mut Vec<Entity>, t: &str) {
    let mut parts: Vec<&str> = t.split('|').map(str::trim).collect();
    if parts
        .last()
        .is_some_and(|p| p.to_lowercase().contains("microsoft teams"))
    {
        parts.pop();
    }
    let Some(first) = parts.first().copied() else {
        return;
    };
    let lower = first.to_lowercase();
    if let Some(who) = lower
        .starts_with("meeting with ")
        .then(|| &first["meeting with ".len()..])
    {
        push_named(out, "meeting", first);
        push_person(out, who);
    } else if parts.len() >= 2 && parts[1..].iter().any(|p| p.eq_ignore_ascii_case("meeting")) {
        if !TEAMS_NAV.contains(&lower.as_str()) {
            push_named(out, "meeting", first);
        }
    } else if parts.len() >= 2 && !TEAMS_NAV.contains(&parts[1].to_lowercase().as_str()) {
        push_named(out, "conversation", parts[1]);
        if lower == "chat" {
            push_person(out, parts[1]);
        }
    }
}

/// A person, if `name` reads as one person's name: one to four capitalised words, no digits,
/// no list punctuation. Group chats ("Ross, Monica, +2") and channel names are not people.
fn push_person(out: &mut Vec<Entity>, name: &str) {
    // "Ross Geller (External)", "Ross Geller (Guest)"
    let name = name.split('(').next().unwrap_or(name).trim();
    let words: Vec<&str> = name.split_whitespace().collect();
    let word_ok = |w: &&str| {
        w.chars().next().is_some_and(char::is_uppercase)
            && w.chars()
                .all(|c| c.is_alphabetic() || matches!(c, '-' | '\'' | '’' | '.'))
    };
    if (1..=4).contains(&words.len()) && words.iter().all(word_ok) {
        push_named(out, "person", name);
    }
}

/// Outlook views that are not conversations.
const OUTLOOK_FOLDERS: &[&str] = &[
    "inbox",
    "sent items",
    "sent",
    "drafts",
    "deleted items",
    "junk email",
    "outbox",
    "archive",
    "calendar",
    "mail",
    "people",
    "tasks",
    "to do",
    "focused",
    "other",
    "search results",
    "outlook",
    "outlook (new)",
    "reminders",
];

/// A Teams or Outlook view (Calendar, Inbox, ...) rather than something worked on. The old
/// extractor recorded these as conversations; the migration drops them.
pub fn is_navigation(key: &str) -> bool {
    let k = key.trim().to_lowercase();
    TEAMS_NAV.contains(&k.as_str()) || OUTLOOK_FOLDERS.contains(&k.as_str())
}

/// "Subject - you@corp.com - Outlook", or classic Outlook's "Subject - Message (HTML)".
/// Folder views are not conversations.
fn outlook_title(out: &mut Vec<Entity>, t: &str) {
    let subject = match strip_last(t, "Outlook").or_else(|| strip_last(t, "Outlook (new)")) {
        Some(mut rest) => {
            // The account, when the title carries one.
            let parts = segments(rest);
            if let Some(last) = parts.last().filter(|p| parts.len() > 1 && p.contains('@')) {
                rest = strip_last(rest, last).unwrap_or(rest);
            }
            rest
        }
        // A message window: the subject is what comes before the window type.
        None => match segments(t).as_slice() {
            [first, _, ..] => first,
            _ => return,
        },
    };
    // "Inbox - Matt Smith": a folder, then the account by display name.
    let folder = |s: &str| OUTLOOK_FOLDERS.contains(&s.trim().to_lowercase().as_str());
    if !folder(subject) && !segments(subject).first().is_some_and(|f| folder(f)) {
        push_named(out, "conversation", subject);
    }
}

/// "Page - Profile 1 - Microsoft Edge", "Page - Google Chrome", "Page — Mozilla Firefox".
/// Web editors become a `document` or `design`; anything else is a `page`.
fn browser_title(out: &mut Vec<Entity>, t: &str) {
    const BROWSERS: &[&str] = &[
        "Microsoft Edge",
        "Microsoft\u{200b} Edge",
        "Google Chrome",
        "Mozilla Firefox",
        "Firefox",
        "Brave",
        "Arc",
        "Safari",
        "Chromium",
    ];
    static MORE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"\s+and \d+ more (?:pages?|tabs?)$").unwrap());
    let Some(rest) = BROWSERS.iter().find_map(|b| strip_last(t, b)) else {
        return;
    };
    // The page title, with and without a profile name after it ("… - Profile 1").
    let mut candidates = vec![rest];
    let parts = segments(rest);
    if parts.len() > 1 {
        candidates.extend(strip_last(rest, parts[parts.len() - 1]));
    }
    for c in &candidates {
        let c = MORE.replace(c, "");
        let c = c.as_ref();
        if let Some(name) = strip_figma(c) {
            return push_named(out, "design", name);
        }
        for editor in ["Google Docs", "Google Sheets", "Google Slides"] {
            if let Some(name) = strip_last(c, editor) {
                return push_named(out, "document", name);
            }
        }
        // "Page - Space - Confluence", "Page - Site - SharePoint": the page is the first part.
        for site in ["Confluence", "SharePoint"] {
            if let Some(name) = strip_last(c, site) {
                return push_named(out, "document", segments(name)[0]);
            }
        }
    }
    let first = MORE.replace(segments(rest)[0], "");
    if is_document_name(&first) {
        push_named(out, "document", &first);
    } else if first.len() > 3 && !first.eq_ignore_ascii_case("new tab") {
        push_named(out, "page", &first);
    }
}

/// Entities from OCR'd screen text: the same as any text. (Links on a screen you never chose,
/// ads and sidebars, used to become `domain` nodes; that kind is gone.)
pub fn from_screen(text: &str) -> Vec<Entity> {
    from_text(text)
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

/// Always applied, on top of `[privacy].redact_patterns`: an existing config.toml keeps the
/// pattern list it was written with, so provider keys can't rely on config defaults.
const BUILTIN_SECRETS: &[&str] = &[
    // Anthropic, OpenAI and similar `sk-` keys
    r"\bsk-(?:ant-)?[A-Za-z0-9_-]{20,}",
    // GitHub tokens
    r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,})",
    // Slack tokens
    r"\bxox[abposr]-[A-Za-z0-9-]{10,}",
];

pub struct Redactor {
    patterns: Vec<Regex>,
}

impl Redactor {
    pub fn new(patterns: &[String]) -> Self {
        let patterns = BUILTIN_SECRETS
            .iter()
            .map(|p| p.to_string())
            .chain(patterns.iter().cloned())
            .collect::<Vec<_>>();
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

/// Editors and IDEs, by process or friendly name. Their titles name files and repos, parsed in
/// `from_window`; `work_entities` is for everything else.
pub fn is_editor(app: &str) -> bool {
    let p = app.to_lowercase();
    let p = p.trim_end_matches(".exe");
    p.starts_with("code")
        || p.starts_with("cursor")
        || p.starts_with("windsurf")
        || p == "vs code"
        || p == "devenv"
        || p == "visual studio"
        || ["idea", "intellij", "pycharm", "rider", "webstorm"]
            .iter()
            .any(|j| p.contains(j))
}

fn is_browser(p: &str) -> bool {
    [
        "msedge", "edge", "chrome", "firefox", "brave", "arc", "safari",
    ]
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
        "figma" => "Figma",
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
        let e = from_window("Code.exe", "● store.rs - gizmo - Visual Studio Code");
        let k = kinds(&e);
        assert!(k.contains(&"file:store.rs".into()), "{k:?}");
        assert!(k.contains(&"repo:gizmo".into()), "{k:?}");
    }

    fn keys(v: &[Entity]) -> Vec<String> {
        v.iter().map(|e| format!("{}:{}", e.kind, e.key)).collect()
    }

    #[test]
    fn teams_and_outlook() {
        let e = from_window("ms-teams.exe", "Chat | Ross Hardy | Microsoft Teams");
        assert!(kinds(&e).contains(&"conversation:Ross Hardy".into()));
        assert!(kinds(&e).contains(&"person:Ross Hardy".into()));
        let e = from_window(
            "OUTLOOK.EXE",
            "RE: Bedrock AIP quota - matt@example.com - Outlook",
        );
        assert!(kinds(&e).contains(&"conversation:RE: Bedrock AIP quota".into()));
    }

    #[test]
    fn work_titles() {
        let k = |app, t| keys(&work_entities(app, t));
        assert_eq!(
            k("Teams", "Chat | Ross Geller | Microsoft Teams"),
            ["conversation:ross geller", "person:ross geller"]
        );
        assert_eq!(
            k("Teams", "Claims intake sync | Meeting | Microsoft Teams"),
            ["meeting:claims intake sync"]
        );
        assert_eq!(
            k("Outlook", "RE: CLAIM-482 pricing - matt@corp.com - Outlook"),
            ["conversation:re: claim-482 pricing"]
        );
        assert_eq!(
            k("Word", "Q3 pricing.docx - Word"),
            ["document:q3 pricing.docx"]
        );
        assert_eq!(k("Excel", "Rates.xlsx - Excel"), ["document:rates.xlsx"]);
        assert_eq!(k("Figma", "Claims flow – Figma"), ["design:claims flow"]);
        assert_eq!(
            k("Edge", "Claims flow – Figma - Profile 1 - Microsoft Edge"),
            ["design:claims flow"]
        );
        assert_eq!(
            k(
                "Edge",
                "Intake spec - Claims - Confluence - Profile 1 - Microsoft Edge"
            ),
            ["document:intake spec"]
        );
        assert!(work_entities("Outlook", "Inbox - matt@corp.com - Outlook").is_empty());
        assert!(work_entities("Notepad", "").is_empty());
    }

    #[test]
    fn outlook_folders_and_message_windows() {
        let k = |t| keys(&work_entities("Outlook", t));
        // A folder view is not a conversation, whether the account shows as an address or a name.
        assert!(k("Inbox - Matt Smith - Outlook").is_empty());
        assert!(k("Mail - Matt Smith - Outlook").is_empty());
        assert!(k("Inbox - matt@corp.com - Outlook").is_empty());
        // Classic Outlook's message window has no "Outlook" in its title.
        assert_eq!(
            k("RE: Q3 pricing - Message (HTML)"),
            ["conversation:re: q3 pricing"]
        );
        assert!(k("Inbox").is_empty());
        assert!(k("").is_empty());
    }

    #[test]
    fn more_work_titles() {
        let k = |app, t| keys(&work_entities(app, t));
        // Teams: meetings by either title shape; a group chat names no single person.
        assert_eq!(
            k("Teams", "Meeting with Ross Geller | Microsoft Teams"),
            ["meeting:meeting with ross geller", "person:ross geller"]
        );
        assert_eq!(
            k("Teams", "Chat | Ross, Monica, +2 | Microsoft Teams"),
            ["conversation:ross, monica, +2"]
        );
        assert_eq!(
            k("Teams", "Chat | Claims intake squad 2 | Microsoft Teams"),
            ["conversation:claims intake squad 2"]
        );
        assert!(work_entities("Teams", "Calendar | Microsoft Teams").is_empty());
        assert!(work_entities("Teams", "Microsoft Teams").is_empty());
        // Outlook: a subject keeps its own dashes; folders are not conversations.
        assert_eq!(
            k("Outlook", "Q3 - pricing review - matt@corp.com - Outlook"),
            ["conversation:q3 - pricing review"]
        );
        assert!(work_entities("Outlook", "Sent Items - matt@corp.com - Outlook").is_empty());
        assert!(work_entities("Outlook", "Outlook").is_empty());
        // Office: state suffixes are not part of the name; an empty app window is nothing.
        assert_eq!(
            k("Word", "Q3 pricing.docx  -  Read-Only - Word"),
            ["document:q3 pricing.docx"]
        );
        assert_eq!(
            k("PowerPoint", "Board deck - PowerPoint"),
            ["document:board deck"]
        );
        assert!(work_entities("Word", "Word").is_empty());
        assert!(work_entities("Excel", "Excel").is_empty());
        // Any viewer showing an office or PDF file.
        assert_eq!(
            k("acrobat", "Rate filing.pdf - Adobe Acrobat Reader (64-bit)"),
            ["document:rate filing.pdf"]
        );
        // Figma with a plain hyphen, and nothing for the bare app.
        assert_eq!(k("Figma", "Claims flow - Figma"), ["design:claims flow"]);
        assert!(work_entities("Figma", "Figma").is_empty());
        // Browsers: with or without a profile, other browsers, web editors, plain pages.
        assert_eq!(
            k("Chrome", "Claims flow – Figma - Google Chrome"),
            ["design:claims flow"]
        );
        assert_eq!(
            k(
                "Edge",
                "Rates - Google Sheets - Work - Microsoft\u{200b} Edge"
            ),
            ["document:rates"]
        );
        assert_eq!(
            k("Edge", "Q3 pricing.docx - Profile 1 - Microsoft Edge"),
            ["document:q3 pricing.docx"]
        );
        assert_eq!(
            k(
                "Edge",
                "Claims runbook - Home - SharePoint - Profile 1 - Microsoft Edge"
            ),
            ["document:claims runbook"]
        );
        assert_eq!(
            k("firefox", "Rust and WebAssembly — Mozilla Firefox"),
            ["page:rust and webassembly"]
        );
        assert_eq!(
            k(
                "Edge",
                "Jira board and 3 more pages - Profile 1 - Microsoft Edge"
            ),
            ["page:jira board"]
        );
        assert_eq!(
            k(
                "Edge",
                "CLAIM-482 retry storm - Jira - Profile 1 - Microsoft Edge"
            ),
            ["page:claim-482 retry storm"]
        );
        assert!(work_entities("Edge", "New tab - Profile 1 - Microsoft Edge").is_empty());
        assert!(work_entities("Edge", "Microsoft Edge").is_empty());
        // Unknown apps and odd titles: nothing, no panic.
        assert!(work_entities("", "Inbox").is_empty());
        assert!(work_entities("Notepad", "Untitled - Notepad").is_empty());
        assert!(work_entities("Teams", " | | ").is_empty());
        assert!(work_entities("Edge", " - ").is_empty());
        assert!(work_entities("Outlook", "– – –").is_empty());
    }

    #[test]
    fn no_app_or_domain_entities() {
        let mut all = from_window("ms-teams.exe", "Chat | Ross Hardy | Microsoft Teams");
        all.extend(from_window(
            "msedge.exe",
            "example.com - Profile 1 - Microsoft Edge",
        ));
        all.extend(from_window("Code.exe", "a.rs - gizmo - Visual Studio Code"));
        all.extend(from_text(
            "see https://example.com/x and https://github.com/acme/w",
        ));
        assert!(
            !all.iter().any(|e| e.kind == "app" || e.kind == "domain"),
            "{:?}",
            kinds(&all)
        );
    }

    #[test]
    fn text_entities() {
        let t = "See DEVXP-1234 and https://github.com/acme/widgets/pull/42 — fails in C:\\src\\app\\Main.java with NullPointerException (UTF-8 ok)";
        let k = kinds(&from_text(t));
        assert!(k.contains(&"ticket:DEVXP-1234".into()), "{k:?}");
        assert!(!k.iter().any(|x| x.contains("UTF-8")), "{k:?}");
        assert!(k.contains(&"pr:acme/widgets#42".into()), "{k:?}");
        assert!(k.contains(&"repo:acme/widgets".into()), "{k:?}");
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
    fn screen_text_keeps_work_entities_but_not_every_link_on_the_page() {
        let k: Vec<String> = from_screen(
            "CLAIM-482 see https://github.com/acme/claims-api/pull/12              ad https://pnypo.shop/ and https://s.team/p/x NullPointerException",
        )
        .iter()
        .map(|e| format!("{}:{}", e.kind, e.key))
        .collect();
        assert!(k.contains(&"ticket:claim-482".into()), "{k:?}");
        assert!(k.contains(&"pr:acme/claims-api#12".into()), "{k:?}");
        assert!(k.contains(&"error:nullpointerexception".into()), "{k:?}");
        assert!(!k.iter().any(|x| x.starts_with("domain:")), "{k:?}");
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

    #[test]
    fn redacts_provider_keys_even_with_no_configured_patterns() {
        // Configs written before these patterns existed keep their old redact_patterns list,
        // so API keys and tokens must be caught by built-in patterns, not config defaults.
        let r = Redactor::new(&[]);
        // Fake keys, split where a secret scanner would otherwise mistake them for real ones.
        let slack = ["xo", "xb-1234567890-AbCdEf0123456789"].concat();
        for key in [
            "sk-ant-api03-AbCdEf0123456789_AbCdEf0123456789-xyz",
            "sk-ant-usr-AbCdEf0123456789_AbCdEf0123456789",
            "sk-proj-AbCdEf0123456789AbCdEf0123456789",
            "ghp_AbCdEf0123456789AbCdEf0123456789AbCd",
            "github_pat_11AbCdEf0123456789_AbCdEf0123456789",
            slack.as_str(),
        ] {
            let s = r.apply(&format!("copied {key} here"));
            assert_eq!(s, "copied [REDACTED] here", "{key}");
        }
        assert_eq!(r.apply("task-ant-sk shows up"), "task-ant-sk shows up");
    }
}
