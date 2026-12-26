//! 验证两种周窗口识别、空值与异常观测的公开投影

use super::*;

fn window(id: Option<&str>, key: &str, seconds: Option<u64>) -> QuotaWindowDetails {
    QuotaWindowDetails {
        key: key.into(),
        group: "shortTerm".into(),
        label: "周限额".into(),
        limit_id: id.map(str::to_owned),
        limit_name: None,
        role: None,
        window_seconds: seconds,
        used_percent: None,
        reset_at_ms: None,
        limit_reached: true,
    }
}

#[test]
fn codex_checks_account_bucket_and_host_duration_bounds() {
    for seconds in [574_560, 604_800, 635_040] {
        assert!(Provider::OpenAI.is_weekly(&window(Some("codex"), "main", Some(seconds))));
    }
    for seconds in [
        None,
        Some(18_000),
        Some(574_559),
        Some(635_041),
        Some(2_592_000),
    ] {
        assert!(!Provider::OpenAI.is_weekly(&window(Some("codex"), "main", seconds)));
    }
    for id in [None, Some("code_review"), Some("extra")] {
        assert!(!Provider::OpenAI.is_weekly(&window(id, "codex:604800s", Some(604_800))));
    }
}

#[test]
fn grok_uses_billing_period_even_without_duration() {
    assert!(Provider::Xai.is_weekly(&window(None, "USAGE_PERIOD_TYPE_WEEKLY", None)));
    for key in [
        "free-rolling-24h",
        "USAGE_PERIOD_TYPE_DAILY",
        "USAGE_PERIOD_TYPE_MONTHLY",
        "billing",
    ] {
        assert!(!Provider::Xai.is_weekly(&window(None, key, Some(604_800))));
    }
}

#[test]
fn only_account_fields_survive_missing_or_mismatched_observations() {
    let account: AuthRuntimeAccount = serde_json::from_value(json!({
        "account_id":"acct_sample", "provider_id":"xai", "name":"Sample", "plan_type":null,
        "enabled":false, "credential_state":"expired", "credential_revision":9,
        "email":"sample@example.invalid", "upstream_user_id":"subject", "authentication_kind":"oauth",
        "has_refresh_token":true, "access_token_expires_at_ms":1, "next_refresh_at_ms":2
    })).unwrap();
    let mut quota = QuotaDetails {
        schema_version: 1,
        account_id: account.account_id.clone(),
        observed_at_ms: None,
        limit_reached: false,
        windows: vec![window(None, "USAGE_PERIOD_TYPE_WEEKLY", None)],
        credits: None,
    };
    let project = |details| {
        serde_json::to_value(Account::project(Provider::Xai, account.clone(), details)).unwrap()
    };
    let mut expected = json!({"id":"acct_sample","provider":"xai","name":"Sample",
        "email":"sample@example.invalid","plan":null,
        "enabled":false,"credentialState":"expired","limitReached":null,"weekly":null});
    assert_eq!(project(None), expected);
    quota.account_id = "acct_other".into();
    assert_eq!(project(Some(quota.clone())), expected);
    quota.account_id = account.account_id.clone();
    expected["limitReached"] = json!(false);
    expected["weekly"] = json!({"usedPercent":null,"resetAtMs":null,"observedAtMs":null});
    assert_eq!(project(Some(quota.clone())), expected);
    quota.observed_at_ms = Some(0);
    quota.windows[0].used_percent = Some(0.0);
    quota.windows[0].reset_at_ms = Some(0);
    expected["weekly"] = json!({"usedPercent":0.0,"resetAtMs":0,"observedAtMs":0});
    assert_eq!(project(Some(quota)), expected);
}
