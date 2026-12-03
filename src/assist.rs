//! The "help me" layer: grounded Q&A over your history, daily digests,
//! and one-click actions on pasted code/text. Every prompt is built from local data.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::sync::{Arc, RwLock};

use crate::extract::{self, Entity, Redactor};
use crate::llm::Llm;
use crate::store::{self, Event, Store};

const PERSONA: &str =
    "You are Gizmo, a terse senior-engineer sidekick running on the user's workstation. \
Be concrete and brief. Prefer bullet points and code. Never invent facts about the user's work; \
if the context doesn't contain it, say so.";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Explain,
    Review,
    Tests,
    Fix,
    Refactor,
    Summarize,
    CommitMessage,
    Story,
}

impl Action {
    fn instruction(self) -> &'static str {
        match self {
            Action::Explain => "Explain what this does and anything surprising. Assume an experienced engineer.",
            Action::Review => "Review this like a strict senior reviewer: correctness, security, performance, edge cases, naming. Ordered by severity. Suggest concrete diffs.",
            Action::Tests => "Write focused unit tests for this in the same language and the idiomatic test framework. Cover edge cases. Output only code plus one line on how to run.",
            Action::Fix => "This is an error or stack trace. Identify the most likely root cause, where to look, and the fix. If several causes are plausible, rank them.",
            Action::Refactor => "Refactor for clarity and maintainability without changing behavior. Show the full refactored code, then 3 bullets on what changed.",
            Action::Summarize => "Summarize in 5 bullets max, then list any action items with owners if named.",
            Action::CommitMessage => "Write a Conventional Commits message (subject <= 72 chars, body explaining why) for this diff.",
            Action::Story => "Rewrite as a Jira story: title, user story, acceptance criteria (Given/When/Then), and open questions.",
        }
    }
}

pub struct Assistant {
    pub store: Store,
    /// The model, swappable while running (Settings). Read it with `llm()` once per action,
    /// so a call in flight finishes on the model it started with.
    llm: RwLock<Arc<dyn Llm>>,
    pub redactor: Arc<Redactor>,
}

/// How fragmented the day was. Computed from focus spans, no model involved.
#[derive(Debug, Clone, Serialize, Default)]
pub struct FocusStats {
    pub active_minutes: f64,
    pub switches: usize,
    pub switches_per_hour: f64,
    pub longest_deep_minutes: f64,
    pub longest_deep_repo: Option<String>,
    pub longest_deep_start: Option<i64>,
    pub meeting_minutes: f64,
}

/// "Pick up where you left off": the last day with activity before today.
#[derive(Serialize)]
pub struct Resume {
    pub day_start: i64,
    pub day_end: i64,
    pub threads: Vec<crate::store::Node>,
    pub last_events: Vec<Event>,
    pub pinned: Vec<Event>,
    pub focus: FocusStats,
}

const DEV_APPS: &[&str] = &[
    "VS Code",
    "Visual Studio",
    "IntelliJ",
    "Terminal",
    "PowerShell",
    "cursor",
    "windsurf",
    "pycharm64",
    "rider64",
    "webstorm64",
    "cmd",
    "wsl",
    "docker desktop",
    "sublime_text",
    "notepad++",
];
const MEETING_APPS: &[&str] = &["Teams", "Outlook", "zoom", "webex", "Slack"];

#[derive(Debug, Deserialize)]
pub struct CommitIn {
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub sha: String,
    pub subject: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub files: Vec<String>,
    /// Repo root on disk (lets Gizmo register and index the repo).
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub hunks: Vec<crate::code::join::Hunk>,
}

#[derive(Serialize)]
pub struct Answer {
    pub text: String,
    pub sources: Vec<Event>,
    pub model: String,
}

impl Assistant {
    pub fn new(store: Store, llm: Arc<dyn Llm>, redactor: Arc<Redactor>) -> Self {
        Self {
            store,
            llm: RwLock::new(llm),
            redactor,
        }
    }

    /// The current model. Hold the returned handle for the whole action.
    pub fn llm(&self) -> Arc<dyn Llm> {
        self.llm.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Swap the model; the next `llm()` returns it. Calls already holding the old one finish on it.
    #[allow(dead_code)] // called by the Settings API (next task)
    pub fn set_llm(&self, llm: Arc<dyn Llm>) {
        *self.llm.write().unwrap_or_else(|e| e.into_inner()) = llm;
    }

    /// Save a note / paste. Returns the event id.
    pub async fn note(&self, text: &str, pinned: bool) -> Result<i64> {
        let text = self.redactor.apply(text);
        let title: String = text.lines().next().unwrap_or("").chars().take(80).collect();
        let id = self.store.insert_event("note", "", &title, &text, 0)?;
        if pinned {
            self.store.set_pinned(id, true)?;
        }
        let mut ents = extract::from_text(&text);
        ents.extend(code_symbols(&self.store, &text));
        self.store.link_event(id, &ents, 1.0)?;
        crate::threads::assign(&self.store, id, true)?;
        if let Ok(Some(v)) = self.llm().embed(&text).await {
            self.store.put_embedding(id, &v)?;
        }
        Ok(id)
    }

    /// Record a git commit and wire repo/branch/files/tickets into the graph.
    pub fn commit(&self, c: &CommitIn) -> Result<i64> {
        let title = format!("{}: {}", c.repo, c.subject);
        let mut text = format!("{} on {} ({})\n\n{}", c.sha, c.branch, c.repo, c.subject);
        if !c.body.trim().is_empty() {
            text.push_str(&format!("\n\n{}", c.body.trim()));
        }
        if !c.files.is_empty() {
            text.push_str("\n\nFiles:\n");
            for f in &c.files {
                text.push_str(&format!("- {f}\n"));
            }
        }
        let text = self.redactor.apply(&text);
        let id =
            self.store
                .insert_event("commit", "git", &self.redactor.apply(&title), &text, 0)?;
        self.store.insert_commit(
            &c.sha,
            id,
            &self.redactor.apply(&c.repo),
            &self.redactor.apply(&c.branch),
            store::now_ms(),
        )?;
        let mut ents = vec![Entity::new("repo", &c.repo)];
        ents.extend(crate::threads::branch_entities(&c.repo, &c.branch));
        for f in c.files.iter().take(25) {
            let name = f.rsplit('/').next().unwrap_or(f);
            ents.push(Entity::new("file", name));
        }
        ents.extend(extract::from_text(&format!(
            "{} {} {}",
            c.branch, c.subject, c.body
        )));
        // With the repo root and diff hunks, the commit lands on the exact methods it changed.
        if let Some(root) = c.root.as_deref() {
            if let Ok(Some(repo_id)) =
                crate::code::index::register(&self.store, std::path::Path::new(root))
            {
                if let Ok(syms) =
                    crate::code::join::symbols_in_hunks(&self.store, repo_id, &c.hunks)
                {
                    ents.extend(syms.iter().map(crate::code::join::symbol_entity));
                }
            }
        }
        self.store.link_event(id, &ents, 1.0)?;
        crate::threads::assign(&self.store, id, true)?;
        Ok(id)
    }

    /// Ask the model to pull topics/people/decisions out of an event and add them to the graph.
    pub async fn enrich(&self, event_id: i64) -> Result<Vec<Entity>> {
        let Some(ev) = self.store.get_event(event_id)? else {
            return Ok(vec![]);
        };
        let prompt = format!(
            "Extract entities from the text below. Respond with ONLY JSON like \
             {{\"topics\":[...],\"people\":[...],\"systems\":[...],\"decisions\":[...]}}. \
             Short noun phrases, max 6 per list.\n\nTITLE: {}\nTEXT:\n{}",
            ev.title,
            clip(&ev.text, 6000)
        );
        let raw = self
            .llm()
            .chat("You extract structured data. Output JSON only.", &prompt)
            .await?;
        let json = raw
            .find('{')
            .and_then(|s| raw.rfind('}').map(|e| &raw[s..=e]))
            .unwrap_or("{}");
        let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let mut ents = Vec::new();
        for (field, kind) in [
            ("topics", "topic"),
            ("people", "person"),
            ("systems", "system"),
            ("decisions", "decision"),
        ] {
            if let Some(arr) = v[field].as_array() {
                for s in arr.iter().filter_map(|x| x.as_str()).take(6) {
                    ents.push(Entity::new(kind, s));
                }
            }
        }
        self.store.link_event_model(event_id, &ents)?;
        Ok(ents)
    }

    /// Grounded Q&A: retrieve from FTS (+ embeddings if available) and answer with citations.
    pub async fn ask(&self, question: &str) -> Result<Answer> {
        let mut sources = self.store.search(question, 12)?;
        if let Ok(Some(q)) = self.llm().embed(question).await {
            for (_, id) in self.store.nearest(&q, 8)? {
                if !sources.iter().any(|e| e.id == id) {
                    if let Some(e) = self.store.get_event(id)? {
                        sources.push(e);
                    }
                }
            }
        }
        // Questions about "today" or "this week" rarely share words with what was captured,
        // so top up with the most recent notes, clips, commits and answers.
        if sources.len() < 8 {
            for e in self
                .store
                .recent_events(store::now_ms() - 36 * 3_600_000, 400)?
            {
                if sources.len() >= 14 {
                    break;
                }
                if e.kind != "focus" && !sources.iter().any(|s| s.id == e.id) {
                    sources.push(e);
                }
            }
        }
        for p in self.store.pinned_events(5)? {
            if !sources.iter().any(|e| e.id == p.id) {
                sources.push(p);
            }
        }
        let mut ctx = String::new();
        for e in &sources {
            let _ = writeln!(ctx, "{}", render_event(e, 1500));
        }
        let top = self
            .store
            .top_nodes_between(store::start_of_today_ms(), store::now_ms(), 20)?;
        let focus: Vec<String> = top
            .iter()
            .map(|n| format!("{}:{}", n.kind, n.label))
            .collect();

        let user = format!(
            "Today's most-touched things: {}\n\nRelevant history (cite as [#id]):\n{}\n\nQuestion: {}",
            focus.join(", "),
            if ctx.is_empty() { "(nothing matched)".into() } else { ctx },
            question
        );
        let llm = self.llm();
        let text = llm.chat(PERSONA, &user).await?;
        self.store.insert_event(
            "ai",
            "gizmo",
            &format!("Q: {}", clip(question, 120)),
            &text,
            0,
        )?;
        Ok(Answer {
            text,
            sources,
            model: llm.name(),
        })
    }

    /// Run a one-click action on pasted text, grounded in what you're working on right now.
    pub async fn act(&self, action: Action, text: &str) -> Result<Answer> {
        let text = self.redactor.apply(text);
        let recent = self
            .store
            .recent_events(store::now_ms() - 30 * 60_000, 40)?;
        let mut working_on: Vec<String> = recent
            .iter()
            .filter(|e| e.kind == "focus")
            .map(|e| format!("{} — {}", e.app, e.title))
            .collect();
        working_on.dedup();
        working_on.truncate(8);

        let user = format!(
            "Task: {}\n\nWhat I've had open in the last 30 min (context only):\n- {}\n\nInput:\n```\n{}\n```",
            action.instruction(),
            working_on.join("\n- "),
            clip(&text, 24_000)
        );
        let llm = self.llm();
        let answer = llm.chat(PERSONA, &user).await?;
        let id = self
            .store
            .insert_event("ai", "gizmo", &format!("{action:?}"), &answer, 0)?;
        self.store.link_event(id, &extract::from_text(&text), 0.5)?;
        Ok(Answer {
            text: answer,
            sources: vec![],
            model: llm.name(),
        })
    }

    /// End-of-day / standup digest built from the timeline and graph.
    pub async fn digest(&self) -> Result<Answer> {
        let since = store::start_of_today_ms();
        let facts = self.day_facts(since)?;
        let user = format!(
            "Here is what my workstation recorded today.\n\n{facts}\n\n\
             Write: (1) a 3-line standup (Yesterday/Today/Blockers style but for today), \
             (2) the 3-5 threads of work I actually spent time on, with rough minutes, \
             (3) loose ends I probably need to follow up on, \
             (4) one observation about where my time went."
        );
        let llm = self.llm();
        let text = llm.chat(PERSONA, &user).await?;
        self.store
            .insert_event("ai", "gizmo", "Daily digest", &text, 0)?;
        Ok(Answer {
            text,
            sources: vec![],
            model: llm.name(),
        })
    }

    /// Context switches, active time, and the longest uninterrupted run in dev tools.
    pub fn focus_stats(&self, since: i64, until: i64) -> Result<FocusStats> {
        let evs: Vec<Event> = self
            .store
            .events_between(since, until, 5000)?
            .into_iter()
            .filter(|e| e.kind == "focus")
            .collect();
        let mut st = FocusStats::default();
        if evs.is_empty() {
            return Ok(st);
        }
        let is_dev = |app: &str| DEV_APPS.iter().any(|d| d.eq_ignore_ascii_case(app));
        let is_meeting = |app: &str| MEETING_APPS.iter().any(|d| d.eq_ignore_ascii_case(app));
        st.active_minutes = evs.iter().map(|e| e.duration_ms as f64).sum::<f64>() / 60_000.0;
        st.switches = evs.windows(2).filter(|w| w[0].app != w[1].app).count();
        st.switches_per_hour = if st.active_minutes > 1.0 {
            st.switches as f64 / (st.active_minutes / 60.0)
        } else {
            0.0
        };
        st.meeting_minutes = evs
            .iter()
            .filter(|e| is_meeting(&e.app))
            .map(|e| e.duration_ms as f64)
            .sum::<f64>()
            / 60_000.0;

        // A deep run is consecutive dev-tool time; a glance elsewhere under 45s doesn't break it,
        // neither does a gap under 3 minutes.
        let (mut best, mut best_ids, mut best_start) = (0i64, Vec::new(), None);
        let (mut cur, mut cur_ids, mut cur_start, mut last_end): (i64, Vec<i64>, Option<i64>, i64) =
            (0, vec![], None, 0);
        for e in &evs {
            let gap = e.ts - last_end;
            if is_dev(&e.app) && (cur_start.is_none() || gap < 180_000) {
                cur_start.get_or_insert(e.ts);
                cur += e.duration_ms;
                cur_ids.push(e.id);
            } else if !is_dev(&e.app)
                && e.duration_ms < 45_000
                && cur_start.is_some()
                && gap < 180_000
            {
                // brief glance: tolerated, not counted
            } else {
                if cur > best {
                    (best, best_ids, best_start) = (cur, std::mem::take(&mut cur_ids), cur_start);
                }
                (cur, cur_ids, cur_start) = (0, vec![], None);
                if is_dev(&e.app) {
                    (cur, cur_ids, cur_start) = (e.duration_ms, vec![e.id], Some(e.ts));
                }
            }
            last_end = e.ts + e.duration_ms;
        }
        if cur > best {
            (best, best_ids, best_start) = (cur, cur_ids, cur_start);
        }
        st.longest_deep_minutes = best as f64 / 60_000.0;
        st.longest_deep_start = best_start;
        st.longest_deep_repo = self.store.repos_for_events(&best_ids)?.into_iter().next();
        Ok(st)
    }

    /// The last day you worked before today, condensed.
    pub fn resume(&self) -> Result<Option<Resume>> {
        let today = store::start_of_today_ms();
        let Some(last) = self.store.last_event_before(today)? else {
            return Ok(None);
        };
        let day_start = store::start_of_day_ms(last);
        let day_end = today.min(day_start + 26 * 3_600_000);
        let mut last_events: Vec<Event> = self
            .store
            .events_between(day_start, day_end, 5000)?
            .into_iter()
            .filter(|e| e.kind != "focus" || e.duration_ms >= 120_000)
            .collect();
        let tail = last_events.len().saturating_sub(12);
        let last_events = last_events.split_off(tail);
        Ok(Some(Resume {
            day_start,
            day_end,
            threads: self.store.top_nodes_between(day_start, day_end, 12)?,
            last_events,
            pinned: self.store.pinned_events(6)?,
            focus: self.focus_stats(day_start, day_end)?,
        }))
    }

    /// Morning briefing: where I left off and what to do first.
    pub async fn brief(&self) -> Result<Answer> {
        let Some(r) = self.resume()? else {
            anyhow::bail!("no history before today yet — come back tomorrow")
        };
        let facts = self.day_facts_between(r.day_start, r.day_end)?;
        let user = format!(
            "It's the start of my day. This is what my workstation recorded on my last working day.\n\n{facts}\n\n\
             Give me: (1) one sentence on where I left off, (2) the open loops I most likely need to close, \
             with the evidence for each, (3) the first three things to do this morning, in order. Be specific."
        );
        let llm = self.llm();
        let text = llm.chat(PERSONA, &user).await?;
        self.store
            .insert_event("ai", "gizmo", "Morning brief", &text, 0)?;
        Ok(Answer {
            text,
            sources: vec![],
            model: llm.name(),
        })
    }

    pub fn day_facts(&self, since: i64) -> Result<String> {
        self.day_facts_between(since, i64::MAX)
    }

    pub fn day_facts_between(&self, since: i64, until: i64) -> Result<String> {
        let mut s = String::new();
        let f = self.focus_stats(since, until)?;
        let _ = writeln!(
            s,
            "## Focus\n- active {:.0} min, {} app switches ({:.0}/hr), ~{:.0} min in meetings/chat\n- longest deep-work run: {:.0} min{}",
            f.active_minutes,
            f.switches,
            f.switches_per_hour,
            f.meeting_minutes,
            f.longest_deep_minutes,
            f.longest_deep_repo.as_deref().map(|r| format!(" in {r}")).unwrap_or_default()
        );
        let _ = writeln!(s, "\n## Time by app (minutes)");
        for a in self.store.app_time_between(since, until)? {
            let _ = writeln!(s, "- {}: {:.0}", a.app, a.minutes);
        }
        let _ = writeln!(s, "\n## Most-touched entities");
        for n in self.store.top_nodes_between(since, until, 25)? {
            let _ = writeln!(s, "- {} `{}` ({:.0})", n.kind, n.label, n.weight);
        }
        let _ = writeln!(s, "\n## Longer focus spans (>= 3 min)");
        let evs = self.store.events_between(since, until, 5000)?;
        for e in evs
            .iter()
            .filter(|e| e.kind == "focus" && e.duration_ms >= 180_000)
            .take(60)
        {
            let _ = writeln!(
                s,
                "- {} {} — {} ({:.0} min)",
                hhmm(e.ts),
                e.app,
                e.title,
                e.duration_ms as f64 / 60_000.0
            );
        }
        let _ = writeln!(s, "\n## Notes and clips");
        for e in evs
            .iter()
            .filter(|e| e.kind == "note" || e.kind == "clipboard")
            .rev()
            .take(25)
        {
            let _ = writeln!(
                s,
                "- {} [{}] {}",
                hhmm(e.ts),
                e.kind,
                clip(&e.text.replace('\n', " "), 200)
            );
        }
        Ok(s)
    }
}

/// Symbols that stack frames in `text` resolve to, as graph entities.
pub fn code_symbols(store: &Store, text: &str) -> Vec<Entity> {
    crate::code::join::symbols_in_text(store, text)
        .map(|v| v.iter().map(crate::code::join::symbol_entity).collect())
        .unwrap_or_default()
}

fn render_event(e: &Event, max: usize) -> String {
    format!(
        "[#{}] {} {} | {} | {}{}",
        e.id,
        hhmm(e.ts),
        e.kind,
        e.app,
        e.title,
        if e.text.is_empty() {
            String::new()
        } else {
            format!("\n{}", clip(&e.text, max))
        }
    )
}

fn hhmm(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%a %H:%M").to_string())
        .unwrap_or_default()
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;

    struct Echo;
    #[async_trait]
    impl Llm for Echo {
        fn name(&self) -> String {
            "echo".into()
        }
        async fn chat(&self, _s: &str, u: &str) -> Result<String> {
            if u.contains("Output JSON") || u.contains("Respond with ONLY JSON") {
                return Ok(r#"sure: {"topics":["inference profiles"],"people":["Ross"]}"#.into());
            }
            Ok(u.to_string())
        }
    }

    fn assistant() -> Assistant {
        Assistant::new(
            Store::open_in_memory().unwrap(),
            Arc::new(Echo),
            Arc::new(Redactor::new(
                &crate::config::PrivacyConfig::default().redact_patterns,
            )),
        )
    }

    struct Named(&'static str);
    #[async_trait]
    impl Llm for Named {
        fn name(&self) -> String {
            self.0.into()
        }
        async fn chat(&self, _s: &str, _u: &str) -> Result<String> {
            Ok(self.0.into())
        }
    }

    #[tokio::test]
    async fn set_llm_swaps_for_next_call() {
        let a = assistant();
        a.set_llm(Arc::new(Named("echo-a")));
        assert_eq!(a.llm().name(), "echo-a");
        let held = a.llm();
        a.set_llm(Arc::new(Named("echo-b")));
        assert_eq!(a.llm().name(), "echo-b");
        // A call already holding the old model finishes on it.
        assert_eq!(held.chat("", "").await.unwrap(), "echo-a");
        assert_eq!(a.llm().chat("", "").await.unwrap(), "echo-b");
    }

    #[test]
    fn commit_rows_are_written_with_the_event() {
        let a = assistant();
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let id = a
            .commit(&CommitIn {
                repo: "acme/gizmo".into(),
                branch: "main".into(),
                sha: sha.into(),
                subject: "Add commits table".into(),
                body: String::new(),
                files: vec!["src/store.rs".into()],
                root: None,
                hunks: vec![],
            })
            .unwrap();
        let row = a.store.commit_by_prefix("0123456").unwrap().unwrap();
        assert_eq!(
            (
                row.sha.as_str(),
                row.event_id,
                row.repo.as_str(),
                row.branch.as_str()
            ),
            (sha, id, "acme/gizmo", "main")
        );
    }

    #[tokio::test]
    async fn ask_is_grounded_in_notes() {
        let a = assistant();
        let id = a
            .note(
                "Decided to route Gizmo through the DevXP AIP for cost tagging. DEVXP-77",
                false,
            )
            .await
            .unwrap();
        let ans = a
            .ask("what did we decide about cost tagging?")
            .await
            .unwrap();
        assert!(ans.text.contains(&format!("[#{id}]")), "{}", ans.text);
        let ents = a.enrich(id).await.unwrap();
        assert!(ents.iter().any(|e| e.kind == "person" && e.label == "Ross"));
    }

    #[test]
    fn demo_day_resumes_with_threads_and_focus() {
        let a = assistant();
        crate::demo::seed(&a.store).unwrap();
        let r = a.resume().unwrap().expect("yesterday exists in the demo");
        assert!(
            r.threads
                .iter()
                .any(|n| n.kind == "repo" && n.label == "claims-intake-api"),
            "{:?}",
            r.threads
        );
        assert!(r.focus.active_minutes > 300.0, "{:?}", r.focus);
        assert!(r.focus.longest_deep_minutes >= 40.0, "{:?}", r.focus);
        assert_eq!(
            r.focus.longest_deep_repo.as_deref(),
            Some("claims-intake-api")
        );
        assert!(r.focus.meeting_minutes > 60.0);
    }

    #[test]
    fn commits_join_the_graph() {
        let a = assistant();
        a.commit(&CommitIn {
            repo: "acme/claims-intake-api".into(),
            branch: "feature/CLM-9-retry".into(),
            sha: "abc123".into(),
            subject: "fix: retry".into(),
            body: String::new(),
            files: vec!["src/RetryPolicy.java".into()],
            root: None,
            hunks: vec![],
        })
        .unwrap();
        let nodes = a.store.find_nodes("", 50).unwrap();
        let kinds: Vec<String> = nodes
            .iter()
            .map(|n| format!("{}:{}", n.kind, n.key))
            .collect();
        assert!(
            kinds.contains(&"repo:claims-intake-api".into()),
            "{kinds:?}"
        );
        assert!(kinds.contains(&"ticket:clm-9".into()), "{kinds:?}");
        assert!(kinds.contains(&"file:retrypolicy.java".into()), "{kinds:?}");
    }

    #[tokio::test]
    async fn act_redacts_input() {
        let a = assistant();
        let ans = a
            .act(Action::Review, "let key = \"AKIAABCDEFGHIJKLMNOP\";")
            .await
            .unwrap();
        assert!(!ans.text.contains("AKIA"), "{}", ans.text);
    }
}
