//! What a provider says about the key's spending: limits, use in the period
//! and when it resets. Only numbers the provider's API returns; anything it
//! does not report is left out (the desktop adds BURO's own count).
//!
//! - OpenRouter: `GET /api/v1/key` (limit, remaining, reset; use per UTC
//!   day, week and month; account budget).
//! - Ollama Cloud: `GET /api/balance` (plan allowance and period, or the
//!   legacy session/weekly percentages) and `GET /api/usage?range=24h`.

use chrono::{DateTime, Datelike, Duration, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageUnit {
    Usd,
    Percent,
    Requests,
}

/// One line of the usage popover: a bar when there is a limit, a number
/// otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBar {
    pub label: String,
    pub used: f64,
    pub limit: Option<f64>,
    pub unit: UsageUnit,
    pub resets_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsage {
    pub bars: Vec<UsageBar>,
    pub notes: Vec<String>,
}

fn usd_bar(
    label: &str,
    used: f64,
    limit: Option<f64>,
    resets_at: Option<DateTime<Utc>>,
) -> UsageBar {
    UsageBar {
        label: label.into(),
        used: used.max(0.0),
        limit,
        unit: UsageUnit::Usd,
        resets_at,
    }
}

fn midnight(d: chrono::NaiveDate) -> DateTime<Utc> {
    Utc.from_utc_datetime(&d.and_time(NaiveTime::MIN))
}

/// Next reset of an OpenRouter period (UTC day, Monday-started week, month).
pub fn next_reset(period: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let today = now.date_naive();
    Some(match period {
        "daily" => midnight(today + Duration::days(1)),
        "weekly" => {
            let days = 7 - today.weekday().num_days_from_monday() as i64;
            midnight(today + Duration::days(days))
        }
        "monthly" => {
            let (y, m) = if today.month() == 12 {
                (today.year() + 1, 1)
            } else {
                (today.year(), today.month() + 1)
            };
            midnight(chrono::NaiveDate::from_ymd_opt(y, m, 1)?)
        }
        _ => return None,
    })
}

// ------------------------------------------------------------------ OpenRouter

#[derive(Deserialize)]
struct KeyResponse {
    data: KeyData,
}

#[derive(Deserialize)]
struct KeyData {
    limit: Option<f64>,
    #[serde(alias = "limitRemaining")]
    limit_remaining: Option<f64>,
    #[serde(alias = "limitReset")]
    limit_reset: Option<String>,
    usage: Option<f64>,
    #[serde(alias = "usageDaily")]
    usage_daily: Option<f64>,
    #[serde(alias = "usageWeekly")]
    usage_weekly: Option<f64>,
    #[serde(alias = "usageMonthly")]
    usage_monthly: Option<f64>,
    #[serde(alias = "effectiveBudget")]
    effective_budget: Option<Budget>,
    #[serde(alias = "freeModelDailyRequests")]
    free_model_daily_requests: Option<FreeRequests>,
    #[serde(alias = "isFreeTier", default)]
    is_free_tier: bool,
}

#[derive(Deserialize)]
struct Budget {
    #[serde(alias = "limitUsd")]
    limit_usd: Option<f64>,
    #[serde(alias = "spendUsd")]
    spend_usd: Option<f64>,
    #[serde(alias = "resetsAt")]
    resets_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct FreeRequests {
    limit: Option<f64>,
    used: Option<f64>,
}

pub fn parse_openrouter_key(
    body: &str,
    now: DateTime<Utc>,
) -> Result<ProviderUsage, serde_json::Error> {
    let k: KeyData = serde_json::from_str::<KeyResponse>(body)?.data;
    let mut u = ProviderUsage::default();
    if let Some(b) = &k.effective_budget {
        if let (Some(limit), Some(spent)) = (b.limit_usd, b.spend_usd) {
            u.bars.push(usd_bar(
                "Orçamento da conta no OpenRouter",
                spent,
                Some(limit),
                b.resets_at,
            ));
        }
    }
    if let Some(limit) = k.limit {
        let period = k.limit_reset.as_deref().unwrap_or("");
        let used = match k.limit_remaining {
            Some(r) => limit - r,
            None => match period {
                "daily" => k.usage_daily,
                "weekly" => k.usage_weekly,
                "monthly" => k.usage_monthly,
                _ => k.usage,
            }
            .unwrap_or(0.0),
        };
        let label = match period {
            "daily" => "Limite da chave (por dia)",
            "weekly" => "Limite da chave (por semana)",
            "monthly" => "Limite da chave (por mês)",
            _ => "Limite da chave (total)",
        };
        u.bars
            .push(usd_bar(label, used, Some(limit), next_reset(period, now)));
    } else if k.effective_budget.is_none() {
        u.notes.push(
            "A chave não tem limite de gasto no OpenRouter; valem os limites do BURO.".into(),
        );
    }
    for (label, value, period) in [
        ("Gasto hoje no OpenRouter (UTC)", k.usage_daily, "daily"),
        ("Gasto nesta semana", k.usage_weekly, "weekly"),
        ("Gasto neste mês", k.usage_monthly, "monthly"),
    ] {
        if let Some(v) = value {
            u.bars
                .push(usd_bar(label, v, None, next_reset(period, now)));
        }
    }
    if let Some(f) = k.free_model_daily_requests {
        if let (Some(limit), Some(used)) = (f.limit, f.used) {
            if k.is_free_tier || used > 0.0 {
                u.bars.push(UsageBar {
                    label: "Pedidos a modelos grátis hoje".into(),
                    used,
                    limit: Some(limit),
                    unit: UsageUnit::Requests,
                    resets_at: next_reset("daily", now),
                });
            }
        }
    }
    Ok(u)
}

// ------------------------------------------------------------------ Ollama

#[derive(Deserialize)]
struct Balance {
    included: Option<Included>,
    purchased: Option<Purchased>,
}

#[derive(Deserialize)]
struct Included {
    balance_usd: Option<f64>,
    allowance_usd: Option<f64>,
    period: Option<Period>,
    session: Option<Legacy>,
    weekly: Option<Legacy>,
}

#[derive(Deserialize)]
struct Period {
    until: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct Legacy {
    remaining_percent: Option<f64>,
    resets_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct Purchased {
    balance_usd: Option<f64>,
}

pub fn parse_ollama_balance(body: &str) -> Result<ProviderUsage, serde_json::Error> {
    let b: Balance = serde_json::from_str(body)?;
    let mut u = ProviderUsage::default();
    if let Some(i) = b.included {
        if let (Some(allowance), Some(balance)) = (i.allowance_usd, i.balance_usd) {
            u.bars.push(usd_bar(
                "Plano do Ollama (período)",
                allowance - balance,
                Some(allowance),
                i.period.and_then(|p| p.until),
            ));
        }
        for (label, l) in [
            ("Limite da sessão", i.session),
            ("Limite semanal", i.weekly),
        ] {
            if let Some(Legacy {
                remaining_percent: Some(r),
                resets_at,
            }) = l
            {
                u.bars.push(UsageBar {
                    label: label.into(),
                    used: (100.0 - r).clamp(0.0, 100.0),
                    limit: Some(100.0),
                    unit: UsageUnit::Percent,
                    resets_at,
                });
            }
        }
    }
    if let Some(p) = b.purchased.and_then(|p| p.balance_usd) {
        u.notes.push(format!(
            "Créditos comprados no Ollama: {}.",
            crate::cloud_catalog::usd(p)
        ));
    }
    Ok(u)
}

/// `usage_usd` of Ollama's `/api/usage` totals.
pub fn parse_ollama_usage(body: &str) -> Option<f64> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    v.get("totals")?.get("usage_usd")?.as_f64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn resets() {
        let now = at("2026-11-01T15:00:00Z"); // a Sunday
        assert_eq!(next_reset("daily", now), Some(at("2026-11-02T00:00:00Z")));
        assert_eq!(next_reset("weekly", now), Some(at("2026-11-02T00:00:00Z")));
        assert_eq!(next_reset("monthly", now), Some(at("2026-12-01T00:00:00Z")));
        assert_eq!(
            next_reset("monthly", at("2026-12-20T00:00:00Z")),
            Some(at("2027-01-01T00:00:00Z"))
        );
        assert_eq!(
            next_reset("weekly", at("2026-11-02T08:00:00Z")),
            Some(at("2026-11-09T00:00:00Z"))
        );
        assert_eq!(next_reset("never", now), None);
    }

    #[test]
    fn openrouter_key_with_a_monthly_limit() {
        let body = r#"{"data":{"label":"sk-or-v1-au7...890","limit":100,"limit_remaining":74.5,
            "limit_reset":"monthly","usage":25.5,"usage_daily":1.25,"usage_weekly":3.5,"usage_monthly":25.5,
            "is_free_tier":false,"free_model_daily_requests":{"limit":50,"remaining":50,"used":0}}}"#;
        let u = parse_openrouter_key(body, at("2026-11-01T15:00:00Z")).unwrap();
        assert_eq!(u.bars[0].label, "Limite da chave (por mês)");
        assert_eq!(u.bars[0].used, 25.5);
        assert_eq!(u.bars[0].limit, Some(100.0));
        assert_eq!(u.bars[0].resets_at, Some(at("2026-12-01T00:00:00Z")));
        assert_eq!(u.bars[1].used, 1.25);
        assert_eq!(u.bars[1].limit, None);
        assert_eq!(
            u.bars.len(),
            4,
            "free requests unused on a paid key are left out"
        );
        assert!(u.notes.is_empty());
    }

    #[test]
    fn openrouter_key_without_limit_but_with_a_budget() {
        let body = r#"{"data":{"limit":null,"usage":2,"usage_daily":0.5,
            "effective_budget":{"limit_usd":50,"spend_usd":32.5,"remaining_usd":17.5,
              "reset_interval":"weekly","resets_at":"2026-11-02T00:00:00Z"}}}"#;
        let u = parse_openrouter_key(body, at("2026-11-01T15:00:00Z")).unwrap();
        assert_eq!(u.bars[0].label, "Orçamento da conta no OpenRouter");
        assert_eq!(u.bars[0].used, 32.5);
        assert_eq!(u.bars[0].resets_at, Some(at("2026-11-02T00:00:00Z")));
        let free = r#"{"data":{"limit":null,"usage":0}}"#;
        let u = parse_openrouter_key(free, at("2026-11-01T15:00:00Z")).unwrap();
        assert!(u.bars.is_empty());
        assert_eq!(u.notes.len(), 1);
    }

    #[test]
    fn ollama_balance_and_usage() {
        let body = r#"{"included":{"balance_usd":72.5,"allowance_usd":100,
            "period":{"from":"2026-10-15T09:30:00Z","until":"2026-11-15T09:30:00Z"}},
            "purchased":{"balance_usd":25}}"#;
        let u = parse_ollama_balance(body).unwrap();
        assert_eq!(u.bars[0].used, 27.5);
        assert_eq!(u.bars[0].resets_at, Some(at("2026-11-15T09:30:00Z")));
        assert_eq!(
            u.notes,
            vec!["Créditos comprados no Ollama: US$ 25,00.".to_string()]
        );
        let legacy = r#"{"included":{"session":{"remaining_percent":75,"resets_at":"2026-10-01T07:00:00Z"},
            "weekly":{"remaining_percent":40,"resets_at":"2026-10-05T00:00:00Z"}}}"#;
        let u = parse_ollama_balance(legacy).unwrap();
        assert_eq!(u.bars[0].unit, UsageUnit::Percent);
        assert_eq!(u.bars[0].used, 25.0);
        assert_eq!(u.bars[1].used, 60.0);
        assert_eq!(
            parse_ollama_usage(
                r#"{"range":"24h","totals":{"request_count":15,"usage_usd":0.01718}}"#
            ),
            Some(0.01718)
        );
    }
}
