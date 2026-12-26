//! 从宿主的账号投影和已有额度观测生成公开字段

#[cfg(test)]
mod tests;

use gateway_plugin_sdk::{
    call::{
        data::{QuotaDetails, QuotaFactsQuery, QuotaWindowDetails},
        host::{AUTH_LIST, AuthListRequest, AuthListResult, AuthRuntimeAccount},
    },
    client::HostClient,
};
use serde::Serialize;
use serde_json::json;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Provider {
    OpenAI,
    Xai,
}

impl Provider {
    fn parse(id: &str) -> Option<Self> {
        match id {
            "openai" => Some(Self::OpenAI),
            "xai" => Some(Self::Xai),
            _ => None,
        }
    }

    fn is_weekly(self, window: &QuotaWindowDetails) -> bool {
        match self {
            // 与 v3.69.1 的 is_codex_limit_id 和 quota_window_kind 一致，槽位不代表周期
            Self::OpenAI => {
                window
                    .limit_id
                    .as_deref()
                    .is_some_and(|id| id.trim().eq_ignore_ascii_case("codex"))
                    && matches!(window.window_seconds, Some(574_560..=635_040))
            }
            // Grok 按账期类型区分，周账期可能没有起止时间
            Self::Xai => window.key == "USAGE_PERIOD_TYPE_WEEKLY" && window.limit_id.is_none(),
        }
    }
}

#[derive(Serialize)]
struct Snapshot {
    accounts: Vec<Account>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    id: String,
    provider: Provider,
    name: String,
    email: Option<String>,
    plan: Option<String>,
    enabled: bool,
    credential_state: String,
    limit_reached: Option<bool>,
    weekly: Option<Weekly>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Weekly {
    used_percent: Option<f64>,
    reset_at_ms: Option<i64>,
    observed_at_ms: Option<i64>,
}

impl Account {
    fn project(
        provider: Provider,
        account: AuthRuntimeAccount,
        details: Option<QuotaDetails>,
    ) -> Self {
        let details =
            details.filter(|d| d.schema_version == 1 && d.account_id == account.account_id);
        let weekly = details.as_ref().and_then(|quota| {
            let window = quota.windows.iter().find(|w| provider.is_weekly(w))?;
            Some(Weekly {
                used_percent: window.used_percent,
                reset_at_ms: window.reset_at_ms,
                observed_at_ms: quota.observed_at_ms,
            })
        });
        Self {
            id: account.account_id,
            provider,
            name: account.name,
            email: account.email,
            plan: account.plan_type,
            enabled: account.enabled,
            credential_state: account.credential_state,
            limit_reached: details.map(|d| d.limit_reached),
            weekly,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Unavailable;

// SDK 为 auth.list 提供请求和响应类型，调用走父请求的二进制 JSON 通道
async fn page(host: &HostClient, cursor: Option<String>) -> Result<AuthListResult, Unavailable> {
    let query = AuthListRequest {
        provider_id: None,
        cursor,
        limit: 100,
    };
    let payload = serde_json::to_vec(&query).map_err(|_| Unavailable)?;
    let reply = host
        .call(AUTH_LIST, json!({}), payload)
        .await
        .map_err(|_| Unavailable)?;
    if reply.result != json!({}) {
        return Err(Unavailable);
    }
    serde_json::from_slice(&reply.payload).map_err(|_| Unavailable)
}

pub(super) async fn load(host: &HostClient) -> Result<Vec<u8>, Unavailable> {
    let mut accounts = Vec::new();
    let mut cursor = None;
    loop {
        let result = page(host, cursor.clone()).await?;
        for account in result.accounts {
            let Some(provider) = Provider::parse(&account.provider_id) else {
                continue;
            };
            let details = host
                .quota_details(QuotaFactsQuery {
                    account_id: account.account_id.clone(),
                })
                .await
                .ok();
            accounts.push(Account::project(provider, account, details));
        }
        let Some(next) = result.next_cursor else {
            break;
        };
        if cursor.as_ref().is_some_and(|last| last >= &next) {
            return Err(Unavailable);
        }
        cursor = Some(next);
    }
    serde_json::to_vec(&Snapshot { accounts }).map_err(|_| Unavailable)
}
