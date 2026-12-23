// Writes the Claude usage figures to one file in a GitHub repository, so that
// a session that cannot reach this machine can still read them. Off unless
// `publish.json` sits next to `settings.json`:
//
//   { "repo": "owner/name", "path": "context/claude-usage.md" }
//
// Only percentages, reset times and counts leave the machine: no amount of
// money and no token. Every rewrite is a commit in that repository, so the
// file is rewritten at most once an hour, and only when a figure changed.
// It signs in to GitHub the way `git push` does on this machine
// (`git credential fill`), so it has no key of its own to keep.

use crate::providers::uk_time::{iso_utc, parse_iso};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The provider whose payload is published.
pub const SOURCE: &str = "claude-usage";
const MIN_GAP: Duration = Duration::from_secs(60 * 60);
const GIT_WAIT: Duration = Duration::from_secs(15);
const READ_AT: &str = "Read at: ";
const INTRO: &str = "Rewritten by the desktop dashboard (yi-li-yang/desktop-dashboard) on the PC where it runs: \
at most once an hour, and only when a figure changed. Do not edit by hand. Times are UTC. \
When \"Read at\" is more than an hour old, either no figure has changed since or the dashboard \
was not running, and this file cannot say which. Until its reset time a figure can only have grown.";

#[derive(Debug, Deserialize)]
struct Config {
    repo: String,
    path: String,
}

#[derive(Default)]
struct State {
    /// The figures last written to the repository (or found there unchanged).
    published: Option<String>,
    last_try: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { published: None, last_try: None });

fn config_path() -> Option<PathBuf> {
    // Matches Tauri's app_config_dir for this app identifier, next to settings.json.
    dirs::config_dir().map(|d| d.join("com.yili.desktop-dashboard").join("publish.json"))
}

/// Where to publish, or None when there is no usable `publish.json`.
fn load_config() -> Option<Config> {
    let text = std::fs::read_to_string(config_path()?).ok()?;
    match parse_config(&text) {
        Ok(cfg) => Some(cfg),
        Err(e) => {
            eprintln!("[publish] {e}");
            None
        }
    }
}

fn parse_config(text: &str) -> Result<Config, String> {
    let cfg: Config =
        serde_json::from_str(text).map_err(|e| format!("publish.json is not valid: {e}"))?;
    // Both values go into a URL, so only plain names are accepted.
    let plain = |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let mut repo = cfg.repo.split('/');
    let repo_ok = matches!((repo.next(), repo.next(), repo.next()), (Some(o), Some(n), None) if plain(o) && plain(n));
    let path_ok = cfg.path.split('/').all(|part| plain(part) && part != "." && part != "..");
    if !repo_ok {
        return Err("publish.json: repo must look like owner/name".into());
    }
    if !path_ok {
        return Err("publish.json: path must be a plain file path inside the repository".into());
    }
    Ok(cfg)
}

fn pct(v: &Value) -> Option<i64> {
    v.as_f64().map(|p| p.round() as i64)
}

/// A reset time to the minute, in UTC. The usage endpoint's own value can
/// move by a second between two reads, which is not a change worth a commit.
fn when(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    Some(match parse_iso(s) {
        Some(secs) => {
            let iso = iso_utc((secs + 30).div_euclid(60) * 60);
            format!("{}Z", &iso[..16])
        }
        None => s.to_string(),
    })
}

/// Text from the usage endpoint, made safe for a table cell or a list line.
fn plain_text(s: &str) -> String {
    s.chars()
        .map(|c| if c == '|' || c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn limit_row(name: &str, window: &Value) -> Option<String> {
    let used = pct(&window["utilization"])?;
    let resets = when(&window["resets_at"]).unwrap_or_else(|| "none set".into());
    Some(format!("| {} | {used}% | {resets} |\n", plain_text(name)))
}

/// The figures as text: limits, free limit resets, free credits, and whether
/// use past a limit is paid for. Nothing here names an amount of money.
pub fn render(data: &Value) -> String {
    let mut out = String::new();
    if let Some(plan) = data["plan"].as_str() {
        out += &format!("Plan: {}\n\n", plain_text(plan));
    }

    out += "| Limit | Used | Resets at |\n|---|---|---|\n";
    for (name, key) in [
        ("Session (5 hours)", "session"),
        ("Week, all models", "weekly"),
        ("Week, Sonnet", "weekly_sonnet"),
        ("Week, Opus", "weekly_opus"),
    ] {
        out += &limit_row(name, &data[key]).unwrap_or_default();
    }
    for s in data["scoped"].as_array().into_iter().flatten() {
        let Some(name) = s["name"].as_str() else { continue };
        // The named Sonnet and Opus rows above already show these.
        let lower = name.to_lowercase();
        if (lower == "sonnet" && !data["weekly_sonnet"].is_null())
            || (lower == "opus" && !data["weekly_opus"].is_null())
        {
            continue;
        }
        out += &limit_row(&format!("Week, {name}"), s).unwrap_or_default();
    }

    out += "\nFree limit resets:";
    let resets: Vec<String> = data["free_resets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let kind = r["kind"].as_str().unwrap_or("full");
            let label = r["label"].as_str().map(plain_text).filter(|l| !l.is_empty());
            let name = match label {
                Some(l) => format!("{l} ({kind})"),
                None => kind.to_string(),
            };
            let usable = if r["usable_now"].as_bool() == Some(true) { "usable now" } else { "not usable now" };
            let ends = when(&r["ends_at"]).map(|e| format!(", ends {e}")).unwrap_or_default();
            format!("\n- {name}: {} left, {usable}{ends}", r["left"].as_u64().unwrap_or(0))
        })
        .collect();
    out += &if resets.is_empty() { " none\n".to_string() } else { resets.concat() + "\n" };

    out += "\nFree credits:";
    let credits: Vec<String> = [&data["free_credits"], &data["prepaid"]["free_credits"]]
        .into_iter()
        .flat_map(|list| list.as_array().into_iter().flatten())
        .map(|c| {
            let label = plain_text(c["label"].as_str().unwrap_or("Credit"));
            let used = pct(&c["utilization"]).or_else(|| {
                let (left, total) = (c["left"].as_f64()?, c["total"].as_f64()?);
                (total > 0.0).then(|| ((1.0 - left / total) * 100.0).round() as i64)
            });
            let used = used.map(|p| format!("{p}% used")).unwrap_or_else(|| "share used not known".into());
            let refills = when(&c["resets_at"]).map(|t| format!(", refills {t}")).unwrap_or_default();
            let ends = when(&c["ends_at"]).map(|t| format!(", ends {t}")).unwrap_or_default();
            format!("\n- {label}: {used}{refills}{ends}")
        })
        .collect();
    out += &if credits.is_empty() { " none\n".to_string() } else { credits.concat() + "\n" };

    let extra = &data["extra_usage"];
    out += "\nPaid use past a limit (usage credits): ";
    out += &match extra["is_enabled"].as_bool() {
        Some(true) => match pct(&extra["utilization"]) {
            Some(p) => format!("on, {p}% of the monthly limit used\n"),
            None => "on\n".to_string(),
        },
        Some(false) => "off\n".to_string(),
        None => "not known\n".to_string(),
    };
    out
}

/// The whole file: a fixed opening, when the figures were read, the figures.
fn document(figures: &str, now_secs: i64) -> String {
    format!("# Claude usage\n\n{INTRO}\n\n{READ_AT}{}\n\n{figures}", iso_utc(now_secs))
}

/// The figures of a published file: everything after its "Read at" line.
fn figures_of(document: &str) -> Option<&str> {
    let at = document.find(READ_AT)?;
    let rest = &document[at..];
    Some(rest[rest.find('\n')?..].trim_start_matches('\n'))
}

/// The password line of `git credential fill`'s answer.
fn password_of(answer: &str) -> Option<String> {
    answer
        .lines()
        .find_map(|l| l.strip_prefix("password="))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

/// The GitHub sign-in that `git push` uses on this machine. Never prompts:
/// with nothing stored it fails, and nothing is published.
fn git_token() -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.args(["credential", "fill"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flash
    }
    let mut child = cmd.spawn().map_err(|e| format!("can't run git: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"protocol=https\nhost=github.com\n\n");
    }
    let out = child.wait_with_output().map_err(|e| format!("git did not answer: {e}"))?;
    password_of(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| "git has no stored sign-in for github.com".to_string())
}

fn github(client: &reqwest::Client, method: reqwest::Method, cfg: &Config, token: &str) -> reqwest::RequestBuilder {
    client
        .request(method, format!("https://api.github.com/repos/{}/contents/{}", cfg.repo, cfg.path))
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "desktop-dashboard")
}

/// Rewrites the file unless it already holds these figures.
async fn push(cfg: &Config, figures: &str, now_secs: i64) -> Result<(), String> {
    let token = tokio::time::timeout(GIT_WAIT, tokio::task::spawn_blocking(git_token))
        .await
        .map_err(|_| "git did not answer in time".to_string())?
        .map_err(|e| format!("git task failed: {e}"))??;
    let client = reqwest::Client::new();
    let b64 = base64::engine::general_purpose::STANDARD;

    let resp = github(&client, reqwest::Method::GET, cfg, &token)
        .send()
        .await
        .map_err(|e| format!("network error: {e}"))?;
    let sha = match resp.status().as_u16() {
        200 => {
            let file: Value = resp.json().await.map_err(|e| format!("bad answer: {e}"))?;
            // After a restart the file may already hold these figures.
            let packed: String = file["content"].as_str().unwrap_or("").split_whitespace().collect();
            let current = b64.decode(packed).ok().and_then(|b| String::from_utf8(b).ok());
            if current.as_deref().and_then(figures_of) == Some(figures) {
                return Ok(());
            }
            file["sha"].as_str().map(str::to_string)
        }
        404 => None,
        s => return Err(format!("reading {} gave HTTP {s}", cfg.path)),
    };

    let mut body = json!({
        "message": format!("desktop-dashboard: Claude usage, read {}", iso_utc(now_secs)),
        "content": b64.encode(document(figures, now_secs)),
    });
    if let Some(sha) = sha {
        body["sha"] = json!(sha);
    }
    let resp = github(&client, reqwest::Method::PUT, cfg, &token)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("network error: {e}"))?;
    match resp.status().as_u16() {
        200 | 201 => Ok(()),
        s => Err(format!("writing {} gave HTTP {s}", cfg.path)),
    }
}

/// True when these figures should be written now: they differ from what was
/// last written, and the last try is long enough ago.
fn due(state: &State, figures: &str, now: Instant) -> bool {
    state.published.as_deref() != Some(figures)
        && state.last_try.map_or(true, |t| now.duration_since(t) >= MIN_GAP)
}

/// Called with every fresh usage payload. Does nothing without `publish.json`.
pub async fn claude_usage(data: Value) {
    let Some(cfg) = load_config() else { return };
    let figures = render(&data);
    {
        let Ok(mut state) = STATE.lock() else { return };
        if !due(&state, &figures, Instant::now()) {
            return;
        }
        // Counted from the try, not the success: a failure waits the hour too.
        state.last_try = Some(Instant::now());
    }
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    match push(&cfg, &figures, now_secs).await {
        Ok(()) => {
            if let Ok(mut state) = STATE.lock() {
                state.published = Some(figures);
            }
        }
        Err(e) => eprintln!("[publish] {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({
            "plan": "max 5x",
            "session": {"utilization": 33.6, "resets_at": "2026-12-23T21:00:00.412+00:00"},
            "weekly": {"utilization": 61.5, "resets_at": "2026-12-25T07:59:59Z"},
            "weekly_opus": null,
            "weekly_sonnet": {"utilization": 4.0, "resets_at": "2026-12-25T08:00:00Z"},
            "scoped": [
                {"name": "Sonnet", "utilization": 4.0, "resets_at": "2026-12-25T08:00:00Z"},
                {"name": "Fable", "utilization": 40.2, "resets_at": "2026-12-25T08:00:00Z"}
            ],
            "free_resets": [
                {"label": "Holiday reset", "kind": "full", "left": 1, "usable_now": true, "ends_at": "2026-12-25T07:59:00Z"}
            ],
            "free_credits": [
                {"label": "Claude Duet credit", "left": 285.0, "total": 500.0, "utilization": null,
                 "resets_at": "2026-12-28T08:00:00Z", "ends_at": "2027-01-09T07:59:00Z"}
            ],
            "prepaid": {"balance": 42.5, "free_credits": []},
            "extra_usage": {"is_enabled": false, "monthly_limit": 50.0, "used": 12.5}
        })
    }

    #[test]
    fn render_gives_percentages_and_times_and_no_money() {
        let text = render(&sample());
        assert!(text.contains("Plan: max 5x"));
        assert!(text.contains("| Session (5 hours) | 34% | 2026-12-23T21:00Z |"));
        // 07:59:59 is the same reset as 08:00:00.
        assert!(text.contains("| Week, all models | 62% | 2026-12-25T08:00Z |"));
        assert!(text.contains("| Week, Sonnet | 4% |"));
        assert!(text.contains("| Week, Fable | 40% |"));
        assert_eq!(text.matches("Sonnet").count(), 1, "the scoped Sonnet row repeats the named one");
        assert!(!text.contains("Opus"));
        assert!(text.contains("- Holiday reset (full): 1 left, usable now, ends 2026-12-25T07:59Z"));
        assert!(text.contains("- Claude Duet credit: 43% used, refills 2026-12-28T08:00Z, ends 2027-01-09T07:59Z"));
        assert!(text.contains("Paid use past a limit (usage credits): off"));
        for money in ["285", "500", "42.5", "12.5", "$"] {
            assert!(!text.contains(money), "{money} must not be published");
        }
    }

    #[test]
    fn render_survives_an_empty_payload() {
        let text = render(&json!({}));
        assert!(text.contains("Free limit resets: none"));
        assert!(text.contains("Free credits: none"));
        assert!(text.contains("usage credits): not known"));
    }

    #[test]
    fn a_session_with_no_reset_time_still_has_a_row() {
        let text = render(&json!({"session": {"utilization": 0.0, "resets_at": null}}));
        assert!(text.contains("| Session (5 hours) | 0% | none set |"));
    }

    #[test]
    fn figures_come_back_out_of_a_document() {
        let figures = render(&sample());
        let doc = document(&figures, 1_798_048_800);
        assert!(doc.starts_with("# Claude usage\n"));
        assert!(doc.contains("Read at: 2026-12-23T18:00:00Z\n"));
        assert_eq!(figures_of(&doc), Some(figures.as_str()));
        assert_eq!(figures_of("no such line"), None);
        // The time of reading is not part of the figures.
        assert_eq!(figures_of(&document(&figures, 1_798_052_400)), Some(figures.as_str()));
    }

    #[test]
    fn written_only_when_changed_and_at_most_hourly() {
        let now = Instant::now();
        let fresh = State::default();
        assert!(due(&fresh, "a", now));

        let just_written = State { published: Some("a".into()), last_try: Some(now) };
        assert!(!due(&just_written, "a", now + MIN_GAP * 3), "unchanged figures are never rewritten");
        assert!(!due(&just_written, "b", now + MIN_GAP / 2), "a change waits for the hour");
        assert!(due(&just_written, "b", now + MIN_GAP));

        let just_failed = State { published: None, last_try: Some(now) };
        assert!(!due(&just_failed, "a", now + MIN_GAP / 2), "a failure waits the hour too");
    }

    #[test]
    fn reads_the_password_line_of_gits_answer() {
        let answer = "protocol=https\nhost=github.com\nusername=someone\npassword=abc123\r\n";
        assert_eq!(password_of(answer).as_deref(), Some("abc123"));
        assert_eq!(password_of("protocol=https\nhost=github.com\n"), None);
        assert_eq!(password_of("password=\n"), None);
    }

    #[test]
    fn config_accepts_only_plain_names() {
        let ok = parse_config(r#"{"repo": "owner/name", "path": "context/claude-usage.md"}"#).unwrap();
        assert_eq!((ok.repo.as_str(), ok.path.as_str()), ("owner/name", "context/claude-usage.md"));
        for bad in [
            r#"{"repo": "owner", "path": "a.md"}"#,
            r#"{"repo": "owner/name/extra", "path": "a.md"}"#,
            r#"{"repo": "owner/na me", "path": "a.md"}"#,
            r#"{"repo": "owner/name", "path": "../a.md"}"#,
            r#"{"repo": "owner/name", "path": "/a.md"}"#,
            r#"{"repo": "owner/name", "path": "a.md?ref=x"}"#,
            r#"{"repo": "owner/name"}"#,
            "not json",
        ] {
            assert!(parse_config(bad).is_err(), "{bad} should be refused");
        }
    }
}
