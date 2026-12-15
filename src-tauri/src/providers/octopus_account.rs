// What your electricity has cost on the tariffs you have been on, against what
// the same half-hourly use would have cost on Flexible Octopus (the standard
// variable tariff), over every meter reading the account has, and per month.
// One month says little: Agile tends to win in summer and lose in winter.
// Reads the account with the user's own API key, kept in `octopus.json` next
// to settings.json and never in the repo. Read only.
//
// Both sides count unit rates and daily standing charges, inc VAT, for the
// London days that have meter readings. Time spent on Flexible itself is left
// out. Readings arrive a day or two late, so the totals run "through" the last
// reading.

use super::uk_time::{iso_utc, london_date, parse_iso};
use super::ProviderError;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Duration;

const API: &str = "https://api.octopus.energy/v1";
const FLEXIBLE_NAME: &str = "Flexible Octopus";
/// Agile has 17,520 half-hourly rates a year, 1,500 to a page: room for about five years.
const MAX_PAGES: usize = 60;

/// How long a good result is kept before the account is read again.
pub const REFRESH: Duration = Duration::from_secs(6 * 3600);

#[derive(Deserialize)]
pub struct Config {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub account: String,
}

pub fn config_path() -> Option<PathBuf> {
    // Matches Tauri's app_config_dir for this app identifier, next to settings.json.
    dirs::config_dir().map(|d| d.join("com.yili.desktop-dashboard").join("octopus.json"))
}

/// The key and account number, or None when there is no file or it is still blank.
pub fn load_config() -> Result<Option<Config>, String> {
    let Some(path) = config_path() else { return Ok(None) };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Can't read octopus.json: {e}")),
    };
    parse_config(&text)
}

fn parse_config(text: &str) -> Result<Option<Config>, String> {
    // A pasted key or account number often brings a line break inside the quotes,
    // which JSON does not allow. Neither value can hold one, so drop them first.
    let text: String = text.chars().filter(|c| !matches!(c, '\r' | '\n' | '\t')).collect();
    let mut cfg: Config =
        serde_json::from_str(&text).map_err(|e| format!("octopus.json is not valid: {e}"))?;
    cfg.api_key = cfg.api_key.trim().to_string();
    cfg.account = cfg.account.trim().to_string();
    if cfg.api_key.is_empty() || cfg.account.is_empty() {
        return Ok(None);
    }
    Ok(Some(cfg))
}

// ---------------------------------------------------------------------------
// Pure part: from readings, agreements and rates to monthly totals.

#[derive(Debug, Clone)]
pub struct Rate {
    pub from: i64,
    pub to: Option<i64>,
    pub p: f64,
}

#[derive(Debug, Clone)]
pub struct Agreement {
    pub tariff: String,
    pub from: i64,
    pub to: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Reading {
    pub start: i64,
    pub kwh: f64,
}

/// Unit rates and standing charges of one tariff.
#[derive(Debug, Clone, Default)]
pub struct TariffRates {
    pub unit: Vec<Rate>,
    pub standing: Vec<Rate>,
}

fn covers(from: i64, to: Option<i64>, t: i64) -> bool {
    from <= t && to.map_or(true, |to| t < to)
}

/// The rate in force at `t`. `rates` must be sorted by `from`.
fn rate_at(rates: &[Rate], t: i64) -> Option<f64> {
    let i = rates.partition_point(|r| r.from <= t);
    let r = rates.get(i.checked_sub(1)?)?;
    covers(r.from, r.to, t).then_some(r.p)
}

#[derive(Default)]
struct Month {
    kwh: f64,
    actual_unit: f64,
    flexible_unit: f64,
    /// London date -> (first reading of that day, tariff in force).
    days: BTreeMap<(i64, i64, i64), (i64, String)>,
    skipped: usize,
}

impl Month {
    fn to_json(&self, label: String, tariffs: &HashMap<String, TariffRates>, flexible: &TariffRates) -> Value {
        let mut actual_standing = 0.0;
        let mut flexible_standing = 0.0;
        for (t, tariff) in self.days.values() {
            if let Some(r) = tariffs.get(tariff) {
                actual_standing += rate_at(&r.standing, *t).unwrap_or(0.0);
            }
            flexible_standing += rate_at(&flexible.standing, *t).unwrap_or(0.0);
        }
        let actual = self.actual_unit + actual_standing;
        let flex = self.flexible_unit + flexible_standing;
        json!({
            "month": label,
            "days": self.days.len(),
            "kwh": round2(self.kwh),
            "actual_p": round2(actual),
            "flexible_p": round2(flex),
            "standing_actual_p": round2(actual_standing),
            "standing_flexible_p": round2(flexible_standing),
            "saved_p": round2(flex - actual),
            "skipped_slots": self.skipped,
        })
    }
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn sort_rates(rates: &mut [Rate]) {
    rates.sort_by_key(|r| r.from);
}

impl Month {
    fn add(&mut self, r: &Reading, actual: f64, flex: f64, tariff: &str) {
        self.kwh += r.kwh;
        self.actual_unit += r.kwh * actual;
        self.flexible_unit += r.kwh * flex;
        self.days
            .entry(london_date(r.start))
            .or_insert_with(|| (r.start, tariff.to_string()));
    }
}

/// Totals over every reading before `now`, and the same per London month.
/// Half hours spent on `flexible_tariff` itself are left out: there is
/// nothing to compare there.
pub fn compute(
    readings: &[Reading],
    agreements: &[Agreement],
    tariffs: &HashMap<String, TariffRates>,
    flexible: &TariffRates,
    flexible_tariff: &str,
    now: i64,
) -> Value {
    let mut total = Month::default();
    let mut months: BTreeMap<(i64, i64), Month> = BTreeMap::new();
    let mut since: Option<i64> = None;
    let mut through: Option<i64> = None;

    for r in readings {
        if r.start >= now {
            continue;
        }
        let Some(agreement) = agreements.iter().find(|a| covers(a.from, a.to, r.start)) else {
            total.skipped += 1;
            continue;
        };
        if agreement.tariff == flexible_tariff {
            continue;
        }
        let (y, m, _) = london_date(r.start);
        let month = months.entry((y, m)).or_default();
        let actual = tariffs.get(&agreement.tariff).and_then(|t| rate_at(&t.unit, r.start));
        let flex = rate_at(&flexible.unit, r.start);
        let (Some(actual), Some(flex)) = (actual, flex) else {
            month.skipped += 1;
            total.skipped += 1;
            continue;
        };
        month.add(r, actual, flex, &agreement.tariff);
        total.add(r, actual, flex, &agreement.tariff);
        since = Some(since.map_or(r.start, |s: i64| s.min(r.start)));
        through = Some(through.map_or(r.start + 1800, |t: i64| t.max(r.start + 1800)));
    }

    let current = agreements
        .iter()
        .find(|a| covers(a.from, a.to, now))
        .map(|a| product_of(&a.tariff).to_string());

    let months: Vec<Value> = months
        .iter()
        .filter(|(_, m)| !m.days.is_empty())
        .map(|((y, m), month)| month.to_json(format!("{y:04}-{m:02}"), tariffs, flexible))
        .collect();

    json!({
        "status": "ok",
        "tariff": current,
        "since": since.map(iso_utc),
        "through": through.map(iso_utc),
        "total": total.to_json("all".into(), tariffs, flexible),
        "months": months,
    })
}

/// `E-1R-AGILE-24-10-01-C` -> `AGILE-24-10-01`.
pub fn product_of(tariff: &str) -> &str {
    let t = tariff.strip_prefix("E-1R-").unwrap_or(tariff);
    match t.rfind('-') {
        Some(i) if t.len() - i == 2 => &t[..i],
        _ => t,
    }
}

/// `E-1R-AGILE-24-10-01-C` -> `C`.
fn region_of(tariff: &str) -> Option<&str> {
    let i = tariff.rfind('-')?;
    (tariff.len() - i == 2).then(|| &tariff[i + 1..])
}

// ---------------------------------------------------------------------------
// Parsing API responses.

/// The import meter point of the property you live in now.
pub struct MeterPoint {
    pub mpan: String,
    pub serials: Vec<String>,
    pub agreements: Vec<Agreement>,
}

pub fn pick_meter_point(account: &Value) -> Option<MeterPoint> {
    let props = account["properties"].as_array()?;
    let mut props: Vec<&Value> = props.iter().collect();
    // Current property first.
    props.sort_by_key(|p| !p["moved_out_at"].is_null());
    for p in props {
        for mp in p["electricity_meter_points"].as_array().into_iter().flatten() {
            if mp["is_export"].as_bool() == Some(true) {
                continue;
            }
            let mpan = mp["mpan"].as_str()?.to_string();
            let serials = mp["meters"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["serial_number"].as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            let agreements = mp["agreements"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| {
                    Some(Agreement {
                        tariff: a["tariff_code"].as_str()?.to_string(),
                        from: parse_iso(a["valid_from"].as_str()?)?,
                        to: a["valid_to"].as_str().and_then(parse_iso),
                    })
                })
                .collect();
            return Some(MeterPoint { mpan, serials, agreements });
        }
    }
    None
}

pub fn parse_readings(rows: &[Value]) -> Vec<Reading> {
    rows.iter()
        .filter_map(|r| {
            Some(Reading {
                start: parse_iso(r["interval_start"].as_str()?)?,
                kwh: r["consumption"].as_f64()?,
            })
        })
        .collect()
}

/// Rates paid by direct debit (or rows with no payment method).
pub fn parse_rates(rows: &[Value]) -> Vec<Rate> {
    let mut rates: Vec<Rate> = rows
        .iter()
        .filter(|r| matches!(r["payment_method"].as_str(), None | Some("DIRECT_DEBIT")))
        .filter_map(|r| {
            Some(Rate {
                from: parse_iso(r["valid_from"].as_str()?)?,
                to: r["valid_to"].as_str().and_then(parse_iso),
                p: r["value_inc_vat"].as_f64()?,
            })
        })
        .collect();
    sort_rates(&mut rates);
    rates
}

/// The newest Flexible Octopus import product on sale.
pub fn pick_flexible_product(products: &Value) -> Option<String> {
    products["results"]
        .as_array()?
        .iter()
        .filter(|p| p["display_name"].as_str() == Some(FLEXIBLE_NAME))
        .filter(|p| p["direction"].as_str() != Some("EXPORT"))
        .filter(|p| p["is_business"].as_bool() != Some(true) && p["is_prepay"].as_bool() != Some(true))
        .filter(|p| p["available_to"].is_null())
        .filter_map(|p| p["code"].as_str())
        .max()
        .map(String::from)
}

// ---------------------------------------------------------------------------
// Fetching.

pub struct Fetcher<'a> {
    pub client: &'a reqwest::Client,
    pub cfg: &'a Config,
}

impl Fetcher<'_> {
    async fn get(&self, url: &str, auth: bool) -> Result<Value, ProviderError> {
        let mut req = self.client.get(url);
        if auth {
            req = req.basic_auth(&self.cfg.api_key, Some(""));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| ProviderError::Other(format!("Network error: {e}")))?;
        match resp.status().as_u16() {
            200 => resp
                .json()
                .await
                .map_err(|e| ProviderError::Other(format!("Bad response: {e}"))),
            401 | 403 => Err(ProviderError::NoCredentials(
                "Octopus rejected the API key or account number".into(),
            )),
            404 if auth => Err(ProviderError::NoCredentials("Octopus account not found".into())),
            429 => Err(ProviderError::RateLimited(None)),
            s => Err(ProviderError::Other(format!("HTTP {s}"))),
        }
    }

    /// Every row of a paged list.
    async fn get_all(&self, url: &str, auth: bool) -> Result<Vec<Value>, ProviderError> {
        let mut rows = Vec::new();
        let mut next = Some(url.to_string());
        for _ in 0..MAX_PAGES {
            let Some(url) = next.take() else { break };
            let page = self.get(&url, auth).await?;
            rows.extend(page["results"].as_array().cloned().unwrap_or_default());
            next = page["next"].as_str().map(String::from);
        }
        Ok(rows)
    }

    async fn tariff_rates(&self, tariff: &str, from: i64, to: i64) -> Result<TariffRates, ProviderError> {
        if !tariff.starts_with("E-1R-") {
            return Err(ProviderError::Other(format!(
                "{tariff} has two or more rates a day; only single-rate tariffs are compared"
            )));
        }
        let base = format!("{API}/products/{}/electricity-tariffs/{tariff}", product_of(tariff));
        let range = format!("period_from={}&period_to={}", iso_utc(from), iso_utc(to));
        let unit = self
            .get_all(&format!("{base}/standard-unit-rates/?{range}&page_size=1500"), false)
            .await?;
        let standing = self
            .get_all(&format!("{base}/standing-charges/?{range}&page_size=1500"), false)
            .await?;
        Ok(TariffRates { unit: parse_rates(&unit), standing: parse_rates(&standing) })
    }

    pub async fn savings(&self, now: i64) -> Result<Value, ProviderError> {
        let account = self
            .get(&format!("{API}/accounts/{}/", self.cfg.account), true)
            .await?;
        let point = pick_meter_point(&account)
            .ok_or_else(|| ProviderError::Other("No electricity meter on the account".into()))?;

        // Everything since the first agreement on this meter.
        let from = point
            .agreements
            .iter()
            .map(|a| a.from)
            .min()
            .ok_or_else(|| ProviderError::Other("No tariff on the account".into()))?;

        let current = point
            .agreements
            .iter()
            .find(|a| covers(a.from, a.to, now))
            .or(point.agreements.iter().max_by_key(|a| a.from))
            .ok_or_else(|| ProviderError::Other("No tariff on the account".into()))?;
        let region = region_of(&current.tariff)
            .ok_or_else(|| ProviderError::Other(format!("Unknown region in {}", current.tariff)))?;
        let products = self
            .get(&format!("{API}/products/?brand=OCTOPUS_ENERGY&is_variable=true&page_size=100"), false)
            .await?;
        let flex_product = pick_flexible_product(&products)
            .ok_or_else(|| ProviderError::Other("Flexible Octopus not found".into()))?;
        let flex_tariff = format!("E-1R-{flex_product}-{region}");
        let flexible = self.tariff_rates(&flex_tariff, from, now).await?;

        let range = format!("period_from={}&period_to={}", iso_utc(from), iso_utc(now));
        // An account can list old meters too; use the newest one that has readings.
        let mut readings = Vec::new();
        for serial in point.serials.iter().rev() {
            let url = format!(
                "{API}/electricity-meter-points/{}/meters/{serial}/consumption/?{range}&page_size=25000&order_by=period",
                point.mpan
            );
            readings = parse_readings(&self.get_all(&url, true).await?);
            if !readings.is_empty() {
                break;
            }
        }

        // Rates of every other tariff you have been on. Time-of-use tariffs with
        // two or more rates a day can't be priced from these lists, so their half
        // hours are counted as gaps instead of failing the whole comparison.
        // A renewed tariff can have several agreements: fetch its whole span once.
        let mut spans: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
        for a in point.agreements.iter().filter(|a| a.from < now) {
            if a.tariff == flex_tariff || !a.tariff.starts_with("E-1R-") {
                continue;
            }
            let to = a.to.map_or(now, |t| t.min(now));
            let span = spans.entry(&a.tariff).or_insert((a.from, to));
            *span = (span.0.min(a.from), span.1.max(to));
        }
        let mut tariffs = HashMap::new();
        for (tariff, (start, end)) in spans {
            tariffs.insert(tariff.to_string(), self.tariff_rates(tariff, start, end).await?);
        }

        let mut out = compute(&readings, &point.agreements, &tariffs, &flexible, &flex_tariff, now);
        out["flexible"] = json!(flex_product);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> i64 {
        parse_iso(s).unwrap()
    }

    #[test]
    fn config_tolerates_pasted_line_breaks() {
        let cfg = parse_config("{ \"api_key\": \"sk_test_abc\t\", \"account\": \"A-1234ABCD\r\n\r\n\" }\r\n")
            .unwrap()
            .unwrap();
        assert_eq!(cfg.api_key, "sk_test_abc");
        assert_eq!(cfg.account, "A-1234ABCD");
        assert!(parse_config("{ \"api_key\": \"\", \"account\": \"\" }").unwrap().is_none());
        assert!(parse_config("not json").is_err());
    }

    fn flat(p: f64, from: &str) -> Vec<Rate> {
        vec![Rate { from: t(from), to: None, p }]
    }

    #[test]
    fn rate_lookup_respects_ranges() {
        let rates = vec![
            Rate { from: 0, to: Some(10), p: 1.0 },
            Rate { from: 10, to: Some(20), p: 2.0 },
            Rate { from: 30, to: None, p: 3.0 },
        ];
        assert_eq!(rate_at(&rates, -1), None);
        assert_eq!(rate_at(&rates, 0), Some(1.0));
        assert_eq!(rate_at(&rates, 10), Some(2.0));
        assert_eq!(rate_at(&rates, 25), None);
        assert_eq!(rate_at(&rates, 99), Some(3.0));
    }

    #[test]
    fn tariff_code_parts() {
        assert_eq!(product_of("E-1R-AGILE-24-10-01-C"), "AGILE-24-10-01");
        assert_eq!(product_of("E-1R-VAR-22-11-01-C"), "VAR-22-11-01");
        assert_eq!(region_of("E-1R-AGILE-24-10-01-C"), Some("C"));
    }

    const FLEX: &str = "E-1R-VAR-22-11-01-C";

    #[test]
    fn totals_every_month_with_standing_charges_and_leaves_out_flexible_time() {
        let agile = "E-1R-AGILE-24-10-01-C".to_string();
        let agreements = vec![
            Agreement { tariff: FLEX.into(), from: t("2026-10-01T00:00:00Z"), to: Some(t("2026-11-01T00:00:00Z")) },
            Agreement { tariff: agile.clone(), from: t("2026-11-01T00:00:00Z"), to: None },
        ];
        let mut tariffs = HashMap::new();
        tariffs.insert(
            agile,
            TariffRates {
                // 10p overnight on 30 Nov, 20p from 1 Dec.
                unit: vec![
                    Rate { from: t("2026-11-30T00:00:00Z"), to: Some(t("2026-12-01T00:00:00Z")), p: 10.0 },
                    Rate { from: t("2026-12-01T00:00:00Z"), to: None, p: 20.0 },
                ],
                standing: flat(40.0, "2024-01-01T00:00:00Z"),
            },
        );
        let flexible = TariffRates {
            unit: flat(25.0, "2026-01-01T00:00:00Z"),
            standing: flat(50.0, "2026-01-01T00:00:00Z"),
        };
        let readings = vec![
            Reading { start: t("2026-10-15T00:00:00Z"), kwh: 9.0 }, // on Flexible: left out
            Reading { start: t("2026-11-30T03:00:00Z"), kwh: 2.0 },
            Reading { start: t("2026-12-01T03:00:00Z"), kwh: 1.0 },
            Reading { start: t("2026-12-01T03:30:00Z"), kwh: 1.0 },
            Reading { start: t("2026-12-02T18:00:00Z"), kwh: 1.0 },
            Reading { start: t("2026-12-14T13:00:00Z"), kwh: 5.0 }, // after now
        ];
        let out = compute(&readings, &agreements, &tariffs, &flexible, FLEX, t("2026-12-14T12:00:00Z"));

        let total = &out["total"];
        assert_eq!(total["days"], 3);
        assert_eq!(total["kwh"], 5.0);
        // Actual: 2 x 10p + 3 x 20p + 3 days x 40p; Flexible: 5 x 25p + 3 x 50p.
        assert_eq!(total["actual_p"], 200.0);
        assert_eq!(total["flexible_p"], 275.0);
        assert_eq!(total["saved_p"], 75.0);

        let months = out["months"].as_array().unwrap();
        assert_eq!(months.len(), 2);
        assert_eq!(months[0]["month"], "2026-11");
        assert_eq!(months[0]["saved_p"], (2.0 * 25.0 + 50.0) - (2.0 * 10.0 + 40.0));
        assert_eq!(months[1]["month"], "2026-12");
        assert_eq!(months[1]["saved_p"], 35.0);

        assert_eq!(out["since"], "2026-11-30T03:00:00Z");
        assert_eq!(out["through"], "2026-12-02T18:30:00Z");
        assert_eq!(out["tariff"], "AGILE-24-10-01");
    }

    #[test]
    fn saving_can_be_negative_and_unknown_slots_are_skipped() {
        let agile = "E-1R-AGILE-24-10-01-C".to_string();
        let agreements = vec![Agreement { tariff: agile.clone(), from: t("2026-12-01T00:00:00Z"), to: None }];
        let mut tariffs = HashMap::new();
        tariffs.insert(
            agile,
            TariffRates { unit: flat(60.0, "2026-12-01T00:00:00Z"), standing: flat(40.0, "2024-01-01T00:00:00Z") },
        );
        let flexible = TariffRates {
            unit: flat(25.0, "2026-01-01T00:00:00Z"),
            standing: flat(40.0, "2026-01-01T00:00:00Z"),
        };
        let readings = vec![
            Reading { start: t("2026-12-05T17:00:00Z"), kwh: 1.0 },
            Reading { start: t("2026-11-20T17:00:00Z"), kwh: 1.0 }, // before the agreement
        ];
        let out = compute(&readings, &agreements, &tariffs, &flexible, FLEX, t("2026-12-14T12:00:00Z"));
        assert_eq!(out["total"]["saved_p"], -35.0);
        assert_eq!(out["total"]["skipped_slots"], 1);
        // A month with no priced reading is not listed.
        assert_eq!(out["months"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn picks_import_meter_and_current_property() {
        let account = json!({ "properties": [
            { "moved_out_at": "2024-01-01T00:00:00Z", "electricity_meter_points": [
                { "mpan": "OLD", "is_export": false, "meters": [], "agreements": [] } ] },
            { "moved_out_at": null, "electricity_meter_points": [
                { "mpan": "EXP", "is_export": true, "meters": [{ "serial_number": "X" }], "agreements": [] },
                { "mpan": "IMP", "is_export": false,
                  "meters": [{ "serial_number": "" }, { "serial_number": "S1" }],
                  "agreements": [{ "tariff_code": "E-1R-AGILE-24-10-01-C",
                                   "valid_from": "2025-01-01T00:00:00Z", "valid_to": null }] } ] }
        ]});
        let mp = pick_meter_point(&account).unwrap();
        assert_eq!(mp.mpan, "IMP");
        assert_eq!(mp.serials, vec!["S1"]);
        assert_eq!(mp.agreements.len(), 1);
        assert_eq!(mp.agreements[0].to, None);
    }

    #[test]
    fn picks_flexible_and_direct_debit_rates() {
        let products = json!({ "results": [
            { "code": "VAR-22-11-01", "display_name": "Flexible Octopus", "direction": "IMPORT",
              "is_business": false, "is_prepay": false, "available_to": null },
            { "code": "SMART-PREPAY-VAR-22-10-22", "display_name": "Flexible Octopus Smart Pay as You Go",
              "direction": "IMPORT", "is_business": false, "is_prepay": true, "available_to": null },
        ]});
        assert_eq!(pick_flexible_product(&products).as_deref(), Some("VAR-22-11-01"));

        let rows = vec![
            json!({ "value_inc_vat": 28.0, "valid_from": "2026-09-30T23:00:00Z", "valid_to": null, "payment_method": "NON_DIRECT_DEBIT" }),
            json!({ "value_inc_vat": 26.5, "valid_from": "2026-09-30T23:00:00Z", "valid_to": null, "payment_method": "DIRECT_DEBIT" }),
        ];
        let rates = parse_rates(&rows);
        assert_eq!(rates.len(), 1);
        assert_eq!(rates[0].p, 26.5);
    }
}
