//! 注册周额度和分组策略的只读 HTTP 入口，在读取进程内快照前逐次认证

mod groups;
mod snapshot;
#[cfg(test)]
mod tests;

use std::{sync::Arc, time::Duration};

use gateway_plugin_sdk::{
    PluginFault,
    call::middleware::MiddlewareHeader,
    client::{HttpBody, HttpCall, HttpResponse, PluginBuilder, PluginSession, SessionConfig},
};
use subtle::ConstantTimeEq;
use tokio::{sync::Mutex, time::Instant};

const QUOTA_PATH: &str = "/v1/accounts/weekly-quota";
const GROUPS_PATH: &str = "/v1/account-groups/fast-mode";
const TTL: Duration = Duration::from_secs(5);

struct ReadToken(String);

impl ReadToken {
    fn from_config(config: &serde_json::Value) -> Option<Self> {
        let token = config.get("readToken")?.as_str()?;
        let hex = token.strip_prefix("wq_")?;
        (hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Self(token.to_owned()))
    }

    fn accepts(&self, headers: &[MiddlewareHeader]) -> bool {
        let mut auth = headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("authorization"));
        let Some(header) = auth.next() else {
            return false;
        };
        let Some((scheme, value)) = header.value.split_at_checked(b"Bearer ".len()) else {
            return false;
        };
        auth.next().is_none()
            && scheme.eq_ignore_ascii_case(b"Bearer ")
            && bool::from(self.0.as_bytes().ct_eq(value))
    }
}

struct Cached {
    expires: Instant,
    body: Result<Vec<u8>, snapshot::Unavailable>,
}

#[derive(Default)]
struct Cache(Mutex<Option<Cached>>);

impl Cache {
    async fn get(
        &self,
        load: impl AsyncFnOnce() -> Result<Vec<u8>, snapshot::Unavailable>,
    ) -> Result<Vec<u8>, snapshot::Unavailable> {
        // 在锁内刷新，等待者复查有效期；父调用被取消时随 future 释放锁
        let mut slot = self.0.lock().await;
        if let Some(hit) = slot.as_ref().filter(|hit| Instant::now() < hit.expires) {
            return hit.body.clone();
        }
        let body = load().await;
        let ttl = if body.is_ok() {
            TTL
        } else {
            Duration::from_secs(1)
        };
        *slot = Some(Cached {
            expires: Instant::now() + ttl,
            body: body.clone(),
        });
        body
    }
}

struct Endpoint {
    token: Option<ReadToken>,
    quota: Cache,
    groups: groups::Cache,
}

impl Endpoint {
    async fn handle(&self, call: HttpCall) -> Result<HttpResponse, PluginFault> {
        let req = call.request;
        let path = match req.uri.split('?').next() {
            Some(path @ (QUOTA_PATH | GROUPS_PATH)) => path,
            _ => return call.next.run(req).await,
        };
        if !self
            .token
            .as_ref()
            .is_some_and(|token| token.accepts(&req.headers))
        {
            return Ok(response(401, vec![]));
        }
        if req.method != "GET" {
            return Ok(response(405, vec![]));
        }
        let result = if path == GROUPS_PATH {
            let Some(revision) = call.settings_sources["config_revision"].as_u64() else {
                return Ok(response(503, vec![]));
            };
            self.groups.get(&call.host, revision, req.timeout_ms).await
        } else {
            self.quota
                .get(async || snapshot::load(&call.host).await)
                .await
        };
        Ok(match result {
            Ok(bytes) => response(200, bytes),
            Err(_) => response(503, vec![]),
        })
    }
}

fn response(status: u16, body: Vec<u8>) -> HttpResponse {
    let mut response = HttpResponse::new(status, HttpBody::from_bytes(body));
    let mut header = |name: &str, value: &str| {
        response.headers.push(MiddlewareHeader {
            name: name.into(),
            value: value.as_bytes().to_vec(),
        });
    };
    header("cache-control", "no-store");
    match status {
        200 => header("content-type", "application/json"),
        401 => header("www-authenticate", "Bearer"),
        405 => header("allow", "GET"),
        _ => {}
    }
    response
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session = PluginSession::accept(
        tokio::io::stdin(),
        tokio::io::stdout(),
        SessionConfig::default(),
    )
    .await?;
    let endpoint = Arc::new(Endpoint {
        token: ReadToken::from_config(&session.handshake().configuration),
        quota: Cache::default(),
        groups: groups::Cache::default(),
    });
    let plugin = PluginBuilder::from_json(include_bytes!("../plugin.json"))?
        .middleware(move |call: HttpCall| {
            let endpoint = Arc::clone(&endpoint);
            async move { endpoint.handle(call).await }
        })?
        .build()?;
    session.run(plugin).await?;
    Ok(())
}
