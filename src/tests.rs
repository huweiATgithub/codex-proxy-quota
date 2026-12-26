//! 验证专用令牌、缓存期限、并发合并与取消释放

use super::*;
use serde_json::json;
use tokio::time::{advance, sleep};

fn header(value: &str) -> MiddlewareHeader {
    MiddlewareHeader {
        name: "Authorization".into(),
        value: value.as_bytes().to_vec(),
    }
}

#[test]
fn only_one_bearer_with_a_configured_token_is_accepted() {
    for bad in [
        json!({}),
        json!({"readToken":null}),
        json!({"readToken":" "}),
        json!({"readToken":"sk-example"}),
        json!({"readToken":"wq_short"}),
    ] {
        assert!(ReadToken::from_config(&bad).is_none());
    }
    let value = format!("wq_{}", "ab".repeat(32));
    let token = ReadToken::from_config(&json!({"readToken":value})).unwrap();
    let good = header(&format!("Bearer {value}"));
    assert!(token.accepts(std::slice::from_ref(&good)));
    assert!(token.accepts(&[header(&format!("bearer {value}"))]));
    assert!(!token.accepts(&[]));
    for bad in [
        "".into(),
        value.clone(),
        format!("Basic {value}"),
        format!("Bearer {value} "),
        format!("Bearer {value}, Bearer {value}"),
        format!("Bearer wq_{}", "ac".repeat(32)),
    ] {
        assert!(!token.accepts(&[header(&bad)]));
    }
    assert!(!token.accepts(&[good.clone(), good]));
}

#[tokio::test(start_paused = true)]
async fn concurrent_readers_share_one_result_until_expiry() {
    let cache = Cache::default();
    let load = async || {
        sleep(Duration::from_millis(30)).await;
        Ok(vec![1])
    };
    let (first, second) =
        tokio::join!(biased; cache.get(load), cache.get(async || panic!("duplicate refresh")));
    assert_eq!(first.ok(), Some(vec![1]));
    assert_eq!(second.ok(), Some(vec![1]));
    advance(TTL - Duration::from_millis(1)).await;
    assert_eq!(
        cache.get(async || panic!("early refresh")).await.ok(),
        Some(vec![1])
    );
    advance(Duration::from_millis(1)).await;
    assert_eq!(cache.get(async || Ok(vec![2])).await.ok(), Some(vec![2]));
}

#[tokio::test(start_paused = true)]
async fn failed_list_is_coalesced_and_retried_without_serving_stale_accounts() {
    let cache = Cache::default();
    assert!(cache.get(async || Ok(vec![1])).await.is_ok());
    advance(TTL).await;
    assert!(
        cache
            .get(async || Err(snapshot::Unavailable))
            .await
            .is_err()
    );
    assert!(cache.get(async || panic!("duplicate retry")).await.is_err());
    advance(Duration::from_secs(1)).await;
    assert!(cache.get(async || Ok(vec![])).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn cancelled_refresh_releases_waiters() {
    let cache = Cache::default();
    let timed_out = tokio::time::timeout(
        Duration::from_secs(1),
        cache.get(async || std::future::pending().await),
    )
    .await;
    assert!(timed_out.is_err());
    assert!(cache.get(async || Ok(vec![])).await.is_ok());
}
