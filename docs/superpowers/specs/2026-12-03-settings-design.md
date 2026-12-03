# Settings page, model sign-in, accessibility

Status: approved in conversation 2026-12-03 (approach A for SSO; settings list as proposed, plus
"any other settings around visibility or accessibility").

## Intent
Everything in `config.toml` can be set from the app, so a fresh machine needs no file editing. The
model connection is the main reason: paste an Anthropic API key, or sign in to AWS SSO and pick a
Bedrock application inference profile, and stay signed in.

## Goals
- Settings page: gear button beside `?` in the top bar, a rail tab (Alt 9), and Ctrl+,.
- Model: provider (Anthropic, Bedrock, Local, Embedded when built in, None), model / inference
  profile, region; "Test connection" (one tiny call, only when clicked). Switches live, no restart.
- Anthropic key stored in Windows Credential Manager, shown masked; `ANTHROPIC_API_KEY` stays as a
  fallback. Never written to `config.toml`, logs, or API responses.
- Bedrock SSO sign-in inside Gizmo (device code in the browser), no AWS CLI needed. Session saved in
  the standard `~/.aws` files so the AWS SDK refreshes it automatically and the CLI can share it.
  After sign-in, pick account and role from lists. When the company session limit ends, show
  "Sign in again" rather than failing silently.
- All other config: capture (on/off, clipboard, screen text, idle, retention), privacy (excluded apps
  and titles, redaction patterns, auto-enrich), hotkeys, code index (on/off, extra repos, budget),
  team sharing, start at sign-in, port.
- Moved from Help: "This install" and "Delete my data".
- Appearance and accessibility: text size, reduce motion (follow Windows / on / off), stronger
  contrast, density (comfortable / compact), underline links, which rail tabs are shown.
- Admin policy wins: locked settings show disabled with "Set by your administrator".
- Settings that need a restart are labelled and the page offers "Restart Gizmo".

## Non-goals / anti-goals
- No dark theme (CLAUDE.md: light background always). No new background threads; SSO token refresh
  happens on use through the SDK. No model call except "Test connection" and existing actions.
- Never overwrite other sections of the user's `~/.aws/config`; only the `gizmo` profile and
  `gizmo` sso-session.

## Approaches (SSO)
A, chosen: in-app device sign-in writing standard `~/.aws` files. B: shell out to `aws sso login`
(fresh machines need the CLI). C: private token store (own refresh code, not shared with CLI).

## Left to the builder
Field layout and grouping, validation messages, how restart hands over the port.
