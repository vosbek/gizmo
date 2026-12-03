//! `gizmo --demo`: a separate database seeded with two realistic (fictional) days,
//! so you can try every page, or show Gizmo to someone, without capturing anything.

use anyhow::Result;

use crate::extract;
use crate::store::{self, Store};

struct Span {
    at: (i64, i64), // hour, minute
    mins: i64,
    process: &'static str,
    title: &'static str,
}

const fn s(h: i64, m: i64, mins: i64, process: &'static str, title: &'static str) -> Span {
    Span {
        at: (h, m),
        mins,
        process,
        title,
    }
}

const YESTERDAY: &[Span] = &[
    s(
        8,
        32,
        9,
        "OUTLOOK.EXE",
        "Claims intake latency — weekly numbers - Outlook",
    ),
    s(
        8,
        41,
        6,
        "ms-teams.exe",
        "Chat | Priya Shah | Microsoft Teams",
    ),
    s(
        8,
        47,
        52,
        "Code.exe",
        "ClaimIntakeService.java - claims-intake-api - Visual Studio Code",
    ),
    s(
        9,
        39,
        4,
        "msedge.exe",
        "CLM-482 Intake retries double-post claims - Jira and 3 more pages - Work - Microsoft Edge",
    ),
    s(
        9,
        43,
        38,
        "Code.exe",
        "RetryPolicy.java - claims-intake-api - Visual Studio Code",
    ),
    s(
        10,
        21,
        12,
        "WindowsTerminal.exe",
        "gradle test — claims-intake-api",
    ),
    s(
        10,
        33,
        30,
        "ms-teams.exe",
        "Meeting | Claims platform standup | Microsoft Teams",
    ),
    s(
        11,
        3,
        21,
        "Code.exe",
        "IdempotencyKeyFilter.java - claims-intake-api - Visual Studio Code",
    ),
    s(
        11,
        24,
        8,
        "msedge.exe",
        "Use an inference profile in model invocation - Amazon Bedrock - Work - Microsoft Edge",
    ),
    s(
        11,
        32,
        26,
        "Code.exe",
        "bedrock.rs - gizmo - Visual Studio Code",
    ),
    s(
        13,
        2,
        45,
        "ms-teams.exe",
        "Meeting | AI tooling office hours | Microsoft Teams",
    ),
    s(
        13,
        47,
        7,
        "OUTLOOK.EXE",
        "RE: Copilot seat true-up - Outlook",
    ),
    s(
        13,
        54,
        34,
        "Code.exe",
        "PolicyLoader.java - policy-batch - Visual Studio Code",
    ),
    s(
        14,
        28,
        9,
        "msedge.exe",
        "ORA-00942: table or view does not exist - Oracle Help Center - Work - Microsoft Edge",
    ),
    s(
        14,
        37,
        29,
        "Code.exe",
        "PolicyLoader.java - policy-batch - Visual Studio Code",
    ),
    s(
        15,
        6,
        6,
        "ms-teams.exe",
        "Chat | Dana Ortiz | Microsoft Teams",
    ),
    s(
        15,
        12,
        41,
        "Code.exe",
        "RetryPolicy.java - claims-intake-api - Visual Studio Code",
    ),
    s(15, 53, 14, "WindowsTerminal.exe", "git — claims-intake-api"),
    s(
        16,
        7,
        22,
        "msedge.exe",
        "Pull request #219 · acme-insure/claims-intake-api - Work - Microsoft Edge",
    ),
    s(
        16,
        29,
        18,
        "OUTLOOK.EXE",
        "Agentic SDLC pilot — readout draft - Outlook",
    ),
];

const TODAY: &[Span] = &[
    s(
        8,
        5,
        11,
        "OUTLOOK.EXE",
        "RE: CLM-482 hotfix window - Outlook",
    ),
    s(
        8,
        16,
        47,
        "Code.exe",
        "RetryPolicyTest.java - claims-intake-api - Visual Studio Code",
    ),
    s(
        9,
        3,
        7,
        "ms-teams.exe",
        "Chat | Priya Shah | Microsoft Teams",
    ),
    s(
        9,
        10,
        33,
        "Code.exe",
        "IdempotencyKeyFilter.java - claims-intake-api - Visual Studio Code",
    ),
    s(
        9,
        43,
        3,
        "msedge.exe",
        "CLM-490 Idempotency keys expire too early - Jira - Work - Microsoft Edge",
    ),
    s(
        9,
        46,
        25,
        "Code.exe",
        "IdempotencyKeyFilter.java - claims-intake-api - Visual Studio Code",
    ),
    s(
        10,
        11,
        9,
        "WindowsTerminal.exe",
        "gradle test — claims-intake-api",
    ),
    s(
        10,
        30,
        30,
        "ms-teams.exe",
        "Meeting | Claims platform standup | Microsoft Teams",
    ),
    s(
        11,
        0,
        38,
        "Code.exe",
        "capture.rs - gizmo - Visual Studio Code",
    ),
];

pub fn seed(store: &Store) -> Result<()> {
    if !store.is_empty()? {
        return Ok(());
    }
    let today = store::start_of_today_ms();
    let yesterday = store::start_of_day_ms(today - 3_600_000);
    let now = store::now_ms();
    play(store, yesterday, YESTERDAY, i64::MAX)?;
    play(store, today, TODAY, now)?;

    let at = |day: i64, h: i64, m: i64| day + (h * 60 + m) * 60_000;
    let clip = |ts: i64, app: &str, title: &str, text: &str| -> Result<()> {
        if ts > now {
            return Ok(());
        }
        let id = store.insert_event_at(
            ts,
            "clipboard",
            app,
            &format!("{} from {}", extract::classify(text), title),
            text,
            0,
        )?;
        store.link_event(id, &extract::from_text(text), 0.5)?;
        Ok(())
    };
    let note = |ts: i64, text: &str, pinned: bool| -> Result<()> {
        if ts > now {
            return Ok(());
        }
        let title: String = text.lines().next().unwrap_or("").chars().take(80).collect();
        let id = store.insert_event_at(ts, "note", "", &title, text, 0)?;
        if pinned {
            store.set_pinned(id, true)?;
        }
        store.link_event(id, &extract::from_text(text), 1.0)?;
        Ok(())
    };

    clip(
        at(yesterday, 10, 25),
        "Terminal",
        "gradle test — claims-intake-api",
        "java.lang.IllegalStateException: duplicate claim submission for key 7f3c\n    at com.acme.claims.intake.IdempotencyKeyFilter.check(IdempotencyKeyFilter.java:88)\n    at com.acme.claims.intake.RetryPolicy.execute(RetryPolicy.java:41)",
    )?;
    clip(
        at(yesterday, 14, 30),
        "VS Code",
        "PolicyLoader.java - policy-batch",
        "ORA-00942: table or view does not exist\n  at PolicyLoader.loadEndorsements(PolicyLoader.java:212) -- POLICY_ENDORSEMENT_V2",
    )?;
    note(
        at(yesterday, 11, 0),
        "Decision: retries in claims-intake-api move behind an idempotency key (CLM-482). Keys live 24h. Priya to confirm with the downstream team.",
        true,
    )?;
    note(
        at(yesterday, 16, 40),
        "Open: policy-batch fails on POLICY_ENDORSEMENT_V2 in test only. Grants missing after the schema move? Ask DBA tomorrow.",
        false,
    )?;
    note(
        at(today, 9, 45),
        "CLM-490: idempotency keys expire after 1h in prod config, not 24h. That explains the double posts after lunch.",
        false,
    )?;

    // An agent asked for a change, then edited the file: what `asked_for` links.
    let agent = |ts: i64, name: &str, prompt: &str, file: &str| -> Result<()> {
        if ts > now {
            return Ok(());
        }
        let title = format!("Asked {name}: {prompt}");
        let id = store.insert_event_at(ts, "agent", name, &title, prompt, 0)?;
        store.link_event(id, &extract::from_text(prompt), 0.5)?;
        let base = file.rsplit('/').next().unwrap_or(file);
        let id = store.insert_event_at(
            ts + 12 * 60_000,
            "agent",
            name,
            &format!("{name} edited {file}"),
            "",
            0,
        )?;
        store.link_event(id, &[extract::Entity::new("file", base)], 0.5)?;
        Ok(())
    };
    agent(
        at(yesterday, 15, 20),
        "Claude Code",
        "CLM-482: why do intake retries double-post claims? Add an idempotency key filter.",
        "src/main/java/com/acme/claims/intake/IdempotencyKeyFilter.java",
    )?;
    agent(
        at(today, 9, 55),
        "Codex",
        "CLM-490: write a test that keys expire after 24h, not 1h",
        "src/test/java/com/acme/claims/intake/RetryPolicyTest.java",
    )?;

    let commit = |ts: i64, sha: &str, subject: &str, files: &[&str], repo: &str| -> Result<()> {
        if ts > now {
            return Ok(());
        }
        let text = format!(
            "{subject}\n\nFiles:\n{}",
            files.iter().map(|f| format!("- {f}\n")).collect::<String>()
        );
        let id =
            store.insert_event_at(ts, "commit", "git", &format!("{repo}: {subject}"), &text, 0)?;
        let mut ents = vec![extract::Entity::new("repo", repo)];
        ents.extend(
            files
                .iter()
                .map(|f| extract::Entity::new("file", f.rsplit('/').next().unwrap_or(f))),
        );
        ents.extend(extract::from_text(subject));
        store.link_event(id, &ents, 1.0)?;
        store.insert_commit(sha, id, repo, "main", ts)?;
        Ok(())
    };
    commit(
        at(yesterday, 16, 5),
        "4be19a0",
        "fix(intake): guard retries with idempotency key (CLM-482)",
        &[
            "src/main/java/com/acme/claims/intake/RetryPolicy.java",
            "src/main/java/com/acme/claims/intake/IdempotencyKeyFilter.java",
        ],
        "claims-intake-api",
    )?;
    commit(
        at(today, 10, 20),
        "91c07de",
        "test(intake): cover key expiry window (CLM-490)",
        &["src/test/java/com/acme/claims/intake/RetryPolicyTest.java"],
        "claims-intake-api",
    )?;
    Ok(())
}

fn play(store: &Store, day: i64, spans: &[Span], until: i64) -> Result<()> {
    for sp in spans {
        let ts = day + (sp.at.0 * 60 + sp.at.1) * 60_000;
        if ts > until {
            break;
        }
        let dur = (sp.mins * 60_000).min(until - ts);
        let app = extract::friendly_app(sp.process);
        let id = store.insert_event_at(ts, "focus", &app, sp.title, "", dur)?;
        let ids = store.link_event(id, &extract::from_window(sp.process, sp.title), 0.0)?;
        store.add_node_weight(&ids, dur as f64 / 60_000.0)?;
    }
    Ok(())
}
