use super::Balance;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

fn amount(value: &Value) -> Option<f64> {
    let n: f64 = value.as_str()?.parse().ok()?;
    n.is_finite().then_some(n)
}

fn balances(items: &Value) -> Option<Vec<Balance>> {
    let rows = items.as_array()?;
    if rows.is_empty() {
        return None;
    }
    rows.iter()
        .map(|row| {
            let currency = row["currency"].as_str()?;
            if !matches!(currency, "CNY" | "USD") {
                return None;
            }
            Some(Balance {
                currency: currency.into(),
                remaining: amount(&row["total_balance"])?,
                paid: amount(&row["topped_up_balance"]),
                bonus: amount(&row["granted_balance"]),
                ..Default::default()
            })
        })
        .collect()
}

// The isolated dsh plugin passes only the allowed balance fields. An empty
// array specifically means the local key belongs to a different deployment.
pub(in crate::agents) fn deserialize_key_balance<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<Balance>>, D::Error> {
    let items = Value::deserialize(d)?;
    if items.as_array().is_some_and(Vec::is_empty) {
        return Ok(Some(Vec::new()));
    }
    Ok(balances(&items))
}

pub(super) async fn fetch(client: &reqwest::Client, key: &str) -> Result<Vec<Balance>, String> {
    let response = client
        .get("https://api.deepseek.com/user/balance")
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "无法连接 DeepSeek 余额服务")?;
    if !response.status().is_success() {
        return Err("DeepSeek 余额查询失败，请检查 API Key 或稍后重试".into());
    }
    let body: Value = response
        .json()
        .await
        .map_err(|_| "无法读取 DeepSeek 余额")?;
    balances(&body["balance_infos"]).ok_or_else(|| "DeepSeek 未返回有效的余额数据".into())
}
