//! 只读取分组的 Fast 配置，按已发布配置版本复用投影，避免轮询时反复汇总组费用

use gateway_plugin_sdk::{
    call::middleware::http::Version,
    client::{HostClient, HttpBody, HttpFrame, HttpRequest},
};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::snapshot::Unavailable;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum FastMode {
    Default,
    Disabled,
    Enabled,
    Ultrafast,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Group {
    id: String,
    name: String,
    enabled: bool,
    fast_mode: FastMode,
}

#[derive(Serialize, Default)]
struct Snapshot {
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Response {
    code: u32,
    data: Page,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    items: Vec<Group>,
    page: PageMeta,
    config_revision: u64,
}

#[derive(Deserialize)]
struct PageMeta {
    page: u32,
    total: usize,
}

async fn page(
    host: &HostClient,
    number: u32,
    timeout_ms: Option<u64>,
) -> Result<Page, Unavailable> {
    // 管理调用使用宿主签发的插件身份，不转发入口的令牌、参数和正文
    let mut response = host
        .dispatch_http(HttpRequest {
            method: "GET".into(),
            uri: format!("/api/admin/account-groups?page={number}&pageSize=200"),
            version: Version::Http11,
            settings: serde_json::Value::Null,
            headers: Vec::new(),
            timeout_ms,
            body: HttpBody::empty(),
        })
        .await
        .map_err(|_| Unavailable)?;
    if response.status != 200 {
        let _ = response.body.close().await;
        return Err(Unavailable);
    }
    let mut bytes = Vec::new();
    while let Some(frame) = response.body.read().await.map_err(|_| Unavailable)? {
        if let HttpFrame::Data(chunk) = frame {
            bytes.extend(chunk);
        }
    }
    let response: Response = serde_json::from_slice(&bytes).map_err(|_| Unavailable)?;
    if response.code != 200 || response.data.page.page != number {
        return Err(Unavailable);
    }
    Ok(response.data)
}

#[derive(Default)]
pub(super) struct Cache(Mutex<Option<(u64, Vec<u8>)>>);

impl Cache {
    pub(super) async fn get(
        &self,
        host: &HostClient,
        revision: u64,
        timeout_ms: Option<u64>,
    ) -> Result<Vec<u8>, Unavailable> {
        let mut slot = self.0.lock().await;
        if let Some((_, bytes)) = slot.as_ref().filter(|(key, _)| *key == revision) {
            return Ok(bytes.clone());
        }
        let mut snapshot = Snapshot::default();
        for number in 1.. {
            let result = page(host, number, timeout_ms).await?;
            // 分页期间发生配置变更时，不能把不同版本的分组拼成一份快照
            if result.config_revision != revision {
                return Err(Unavailable);
            }
            let count = result.items.len();
            snapshot.groups.extend(result.items);
            if snapshot.groups.len() == result.page.total {
                break;
            }
            if count == 0 || snapshot.groups.len() > result.page.total {
                return Err(Unavailable);
            }
        }
        let bytes = serde_json::to_vec(&snapshot).map_err(|_| Unavailable)?;
        *slot = Some((revision, bytes.clone()));
        Ok(bytes)
    }
}
