// Sends the Claude usage figures to an address that keeps the latest copy, so
// that a session that cannot reach this machine can still read them. It needs
// `publish.json` next to `settings.json`:
//
//   { "url": "https://example.workers.dev/live/claude-usage.md", "token": "..." }
//
// `connector/scripts/setup-live-writer.ps1` in the master-control repository
// writes that file and never shows the token. The file must be in the real
// %APPDATA%: a packaged app such as the Claude desktop app gives its child
// processes a private copy of that folder, which a widget started by Windows
// does not see. Without a usable file nothing is sent, and the Claude usage box
// says so (`not_sending`).
// Only percentages, reset times and counts leave the machine: no amount of
// money, and nothing of the Claude sign-in. The text goes out as one PUT
// with the token as a bearer token: every 5 minutes from 08:00 to midnight
// London time, once an hour at night, while the widget runs. The receiver
// overwrites its one copy, so nothing piles up anywhere.

use crate::providers::uk_time::{iso_utc, london_offset, parse_iso};
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The provider whose payload is published.
pub const SOURCE: &str = "claude-usage";
/// A receiver may allow only so many writes a day (Cloudflare's free plan
/// gives a whole account 1,000 writes to its key-value store, and other things
/// need some). So: every 5 minutes in the hours the figures are used, once an
/// hour in the night. That is 16 x 12 + 8 = 200 writes a day.
const DAY_EVERY: Duration = Duration::from_secs(5 * 60);
const NIGHT_EVERY: Duration = Duration::from_secs(60 * 60);
/// The day runs from this hour to midnight, London time.
const DAY_STARTS_HOUR: i64 = 8;
const TIMEOUT: Duration = Duration::from_secs(20);
const INTRO: &str = "Sent by the desktop dashboard (yi-li-yang/desktop-dashboard) from the PC where it runs, \
every 5 minutes from 08:00 to midnight London time and once an hour at night. Times are UTC. \
The figures are as old as \"Read at\".";

#[derive(Debug, Deserialize)]
struct Config {
    url: String,
    token: String,
}

static LAST_TRY: Mutex<Option<Instant>> = Mutex::new(None);

fn config_path() -> Option<PathBuf> {
    // Matches Tauri's app_config_dir for this app identifier, next to settings.json.
    dirs::config_dir().map(|d| d.join("com.yili.desktop-dashboard").join("publish.json"))
}

/// Where to publish, or why there is no usable `publish.json`.
fn load_config() -> Result<Config, String> {
    let path = config_path().ok_or("this system has no settings folder")?;
    let text = std::fs::read_to_string(&path).map_err(|_| format!("there is no publish.json in {}", path.parent().unwrap_or(&path).display()))?;
    parse_config(&text)
}

/// Why the figures are not being sent, for the usage box to show; None when
/// `publish.json` is usable. The text never holds anything from the file.
pub fn not_sending() -> Option<String> {
    load_config().err()
}

fn parse_config(text: &str) -> Result<Config, String> {
    // Windows editors and PowerShell often put a byte-order mark first.
    let mut cfg: Config = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        // Line and column only: serde's own text can quote a value from the file.
        .map_err(|e| format!("publish.json is not valid (line {}, column {})", e.line(), e.column()))?;
    cfg.url = cfg.url.trim().to_string();
    cfg.token = cfg.token.trim().to_string();
    // The token must never travel in the clear.
    if !cfg.url.starts_with("https://") || cfg.url.chars().any(char::is_whitespace) {
        return Err("publish.json: url must be an https address".into());
    }
    if cfg.token.is_empty() || !cfg.token.chars().all(|c| c.is_ascii_graphic()) {
        return Err("publish.json: token is missing or holds a space or a non-ASCII character".into());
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

/// The whole text: a fixed opening, when the figures were read, the figures.
fn document(figures: &str, now_secs: i64) -> String {
    format!("# Claude usage\n\n{INTRO}\n\nRead at: {}\n\n{figures}", iso_utc(now_secs))
}

async fn send(cfg: &Config, text: String, next_within: Duration) -> Result<(), String> {
    let resp = reqwest::Client::new()
        .put(&cfg.url)
        .bearer_auth(&cfg.token)
        .header("Content-Type", "text/markdown; charset=utf-8")
        .header("User-Agent", "desktop-dashboard")
        // The receiver calls the text stale when this promise is broken.
        .header("Next-Write-Seconds", next_within.as_secs().to_string())
        .timeout(TIMEOUT)
        .body(text)
        .send()
        .await
        // Without the address: an error text must not carry anything from publish.json.
        .map_err(|e| format!("network error: {}", e.without_url()))?;
    match resp.status().as_u16() {
        200..=299 => Ok(()),
        s => Err(format!("the receiver answered HTTP {s}")),
    }
}

/// How long to wait between two sends at this instant (unix seconds): by the
/// clock in London, summer time included.
fn write_every(utc_secs: i64) -> Duration {
    let hour = (utc_secs + london_offset(utc_secs)).rem_euclid(86_400) / 3600;
    if hour >= DAY_STARTS_HOUR { DAY_EVERY } else { NIGHT_EVERY }
}

/// After a send at this instant, the longest time until the next one. A send
/// just before midnight is followed by one an hour later, not 5 minutes later.
fn next_write_within(utc_secs: i64) -> Duration {
    write_every(utc_secs + DAY_EVERY.as_secs() as i64)
}

/// True when the last try is long enough ago.
fn due(last_try: Option<Instant>, now: Instant, every: Duration) -> bool {
    last_try.map_or(true, |t| now.duration_since(t) >= every)
}

/// Called with every fresh usage payload. Does nothing without a usable
/// `publish.json`; `not_sending` gives the reason to the usage box.
pub async fn claude_usage(data: Value) {
    let Ok(cfg) = load_config() else { return };
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    {
        let Ok(mut last_try) = LAST_TRY.lock() else { return };
        if !due(*last_try, Instant::now(), write_every(now_secs)) {
            return;
        }
        // Counted from the try, not the success: a failure waits its turn too.
        *last_try = Some(Instant::now());
    }
    if let Err(e) = send(&cfg, document(&render(&data), now_secs), next_write_within(now_secs)).await {
        eprintln!("[publish] {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn the_text_says_when_the_figures_were_read() {
        let doc = document(&render(&sample()), 1_798_048_800);
        assert!(doc.starts_with("# Claude usage\n"));
        assert!(doc.contains("\nRead at: 2026-12-23T18:00:00Z\n"));
        assert!(doc.ends_with("usage credits): off\n"));
    }

    #[test]
    fn waits_its_turn_between_sends() {
        let now = Instant::now();
        assert!(due(None, now, DAY_EVERY));
        assert!(!due(Some(now), now + DAY_EVERY / 2, DAY_EVERY));
        assert!(due(Some(now), now + DAY_EVERY, DAY_EVERY));
        assert!(!due(Some(now), now + DAY_EVERY, NIGHT_EVERY));
    }

    #[test]
    fn five_minutes_by_day_and_an_hour_by_night_in_london_time() {
        let at = |iso: &str| parse_iso(iso).unwrap();
        // Winter: London is on UTC.
        assert_eq!(write_every(at("2026-12-23T07:59:59Z")), NIGHT_EVERY);
        assert_eq!(write_every(at("2026-12-23T08:00:00Z")), DAY_EVERY);
        assert_eq!(write_every(at("2026-12-23T23:59:59Z")), DAY_EVERY);
        assert_eq!(write_every(at("2026-12-24T00:00:00Z")), NIGHT_EVERY);
        // Summer: 08:00 in London is 07:00 UTC, and midnight is 23:00 UTC.
        assert_eq!(write_every(at("2026-07-01T06:59:59Z")), NIGHT_EVERY);
        assert_eq!(write_every(at("2026-07-01T07:00:00Z")), DAY_EVERY);
        assert_eq!(write_every(at("2026-07-01T23:00:00Z")), NIGHT_EVERY);
        // 16 hours of 12 sends and 8 hours of 1.
        let day = at("2026-12-23T00:00:00Z");
        let sends: u64 = (0..24).map(|h| 3600 / write_every(day + h * 3600).as_secs()).sum();
        assert_eq!(sends, 200);
    }

    #[test]
    fn the_promise_of_the_next_send_holds_at_both_edges_of_the_day() {
        let at = |iso: &str| parse_iso(iso).unwrap();
        assert_eq!(next_write_within(at("2026-12-23T12:00:00Z")), DAY_EVERY);
        // The last sends of the day are followed by the first of the night.
        assert_eq!(next_write_within(at("2026-12-23T23:54:59Z")), DAY_EVERY);
        assert_eq!(next_write_within(at("2026-12-23T23:57:00Z")), NIGHT_EVERY);
        assert_eq!(next_write_within(at("2026-12-24T03:00:00Z")), NIGHT_EVERY);
        // A send just before 08:00 is followed by one 5 minutes later.
        assert_eq!(next_write_within(at("2026-12-24T07:58:00Z")), DAY_EVERY);
    }

    #[test]
    fn config_needs_an_https_address_and_a_token() {
        let ok = parse_config("\u{feff}{\"url\": \" https://example.workers.dev/live/claude-usage.md \", \"token\": \"abc123\\n\"}").unwrap();
        assert_eq!(ok.url, "https://example.workers.dev/live/claude-usage.md");
        assert_eq!(ok.token, "abc123");
        for bad in [
            r#"{"url": "http://example.workers.dev/live/x.md", "token": "abc"}"#,
            r#"{"url": "https://example.workers.dev/live/x.md", "token": ""}"#,
            r#"{"url": "https://example.workers.dev/live/x.md", "token": "a b"}"#,
            r#"{"url": "https://example.workers.dev/live/x.md"}"#,
            r#"{"token": "abc"}"#,
            "not json",
        ] {
            assert!(parse_config(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn the_reason_for_a_bad_file_quotes_nothing_from_it() {
        let reason = parse_config(r#"{"url": "https://example.workers.dev/live/x.md", "token": 12345678}"#).unwrap_err();
        assert!(reason.starts_with("publish.json is not valid (line 1, column "), "{reason}");
        assert!(!reason.contains("12345678"));
    }
}
