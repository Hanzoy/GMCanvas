use super::Balance;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde_json::Value;

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}

fn currency(value: &Value) -> Option<String> {
    match value.as_str()?.to_ascii_uppercase().as_str() {
        "USD" | "$" => Some("USD".into()),
        "CNY" | "RMB" | "¥" => Some("CNY".into()),
        _ => None,
    }
}

fn usage(data: &Value) -> Option<Balance> {
    let quota = &data["quota"];
    if let Some(remaining) = number(&quota["remaining"]) {
        return Some(Balance {
            currency: currency(&quota["unit"]).or_else(|| currency(&data["unit"]))?,
            remaining,
            total: number(&quota["limit"]),
            used: number(&quota["used"]),
            key_limit: true,
            ..Default::default()
        });
    }
    // Subscriptions and rolling rate limits also contain a 'remaining' value.
    // Only a wallet balance is spendable outside the corresponding window.
    Some(Balance {
        currency: currency(&data["unit"]).or_else(|| currency(&data["currency"]))?,
        remaining: number(&data["balance"])?,
        key_spent: number(&data["usage"]["total"]["actual_cost"]),
        ..Default::default()
    })
}

async fn get(request: RequestBuilder) -> Result<Option<Value>, String> {
    let mut reply = request.send().await.map_err(|_| "余额查询失败")?;
    if matches!(
        reply.status(),
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    ) || reply.status().is_redirection()
    {
        return Ok(None);
    }
    if !reply.status().is_success() {
        return Err("余额接口暂时不可用".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| "读取余额失败")? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("用量数据过大".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
        return Ok(None);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| "无法解析余额".into())
}

pub(super) async fn fetch(
    client: &Client,
    mut base: Url,
    key: &str,
) -> Result<Vec<Balance>, String> {
    // Keep the configured deployment prefix, even on a gateway under a shared host.
    let root = base
        .path()
        .trim_end_matches('/')
        .trim_end_matches("/chat/completions")
        .trim_end_matches("/responses")
        .trim_end_matches("/messages")
        .trim_end_matches("/v1")
        .to_owned();
    let mut endpoint = |suffix: &str| {
        base.set_path(&format!("{root}{suffix}"));
        client.get(base.clone())
    };
    if let Some(body) = get(endpoint("/v1/usage").bearer_auth(key)).await? {
        if body["isValid"] == false || !body["error"].is_null() {
            return Err("无法查询此密钥的余额".into());
        }
        return Ok(usage(&body).into_iter().collect());
    }

    // New API amounts are raw points. Never assume a universal conversion rate.
    let Some(status) = get(endpoint("/api/status")).await? else {
        return Ok(vec![]);
    };
    let info = &status["data"];
    let Some(units) = number(&info["quota_per_unit"]).filter(|n| *n > 0.0) else {
        return Ok(vec![]);
    };
    let Some(currency) = currency(&info["quota_display_type"]) else {
        return Ok(vec![]);
    };
    let rate = if currency == "CNY" {
        let Some(rate) = number(&info["usd_exchange_rate"]).filter(|n| *n > 0.0) else {
            return Ok(vec![]);
        };
        rate / units
    } else {
        1.0 / units
    };
    let Some(body) = get(endpoint("/api/usage/token/").bearer_auth(key)).await? else {
        return Ok(vec![]);
    };
    let data = &body["data"];
    let key_limit = !data["user_quota"].is_object();
    if key_limit && data["unlimited_quota"] == true {
        return Ok(vec![]);
    }
    let source = if key_limit { data } else { &data["user_quota"] };
    let amount = |name: &str| {
        number(&source[name])
            .map(|value| value * rate)
            .filter(|n| n.is_finite())
    };
    let Some(remaining) = amount("total_available") else {
        return Ok(vec![]);
    };
    Ok(vec![Balance {
        currency,
        remaining,
        key_limit,
        used: amount("total_used"),
        total: amount("total_granted"),
        ..Default::default()
    }])
}
