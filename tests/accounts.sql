-- 只在 host.sh 的一次性测试库中写入模拟观测，时间保留到毫秒
insert into provider_accounts
    (id, upstream_user_id, provider_kind, name, email, plan_type, authentication_kind, provider_credentials_json,
     has_refresh_token, access_token_expires_at, enabled, credential_state,
     provider_quota_json, quota_observed_at, credential_observed_at, created_at, updated_at,
     quota_access_state, quota_access_observed_at, quota_evidence)
select 'acct_' || id, id, provider, 'Sample ' || id,
       case when id in ('c1', 'c3', 'g1') then 'Sample+' || id || '@example.invalid' end,
       plan, 'oauth',
       case when provider = 'xai' then
          '{"schema_version":2,"auth_method":"oauth","access_token":"sample","refresh_token":"sample","scopes":["openid"]}'::jsonb
       else
          '{"schema_version":2,"installation_id":"00000000-0000-4000-8000-000000000001","access_token":"sample"}'::jsonb
       end,
       provider = 'xai', now() + interval '30 days', id != 'c3',
       case when id = 'c3' then 'expired' else 'ready' end, quota::jsonb,
       '2024-01-01 00:00:00.123+00', now(), '2023-01-01', now(),
       case when id = 'c2' then 'exhausted' else 'unknown' end,
       case when id = 'c2' then now() end,
       case when id = 'c2' then 'account_limit_reached' end
from (values
    ('c1','openai','pro','{
        "rate_limit":{"primary_window":{"limit_window_seconds":18000,"used_percent":91},
                      "secondary_window":{"limit_window_seconds":604800,"used_percent":18,"reset_at":1704672000}},
        "code_review_rate_limit":{"primary_window":{"limit_window_seconds":604800,"used_percent":99}}}'),
    ('c2','openai',null,'{
        "rate_limit":{"primary_window":{"limit_window_seconds":604800,"used_percent":0},
                      "secondary_window":{"limit_window_seconds":2592000,"used_percent":75}}}'),
    ('c3','openai','plus','{
        "rate_limit":{"primary_window":{"limit_window_seconds":18000,"used_percent":2}},
        "additional_rate_limits":[{"limit_name":"extra","rate_limit":{"primary_window":{"limit_window_seconds":604800,"used_percent":90}}}]}'),
    ('g1','xai','supergrok','{"config":{"creditUsagePercent":37.5,"currentPeriod":{
        "type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2024-01-01T00:00:00Z","end":"2024-01-08T00:00:00Z"}}}'),
    ('g2','xai',null,'{"config":{"creditUsagePercent":9,"currentPeriod":{
        "type":"USAGE_PERIOD_TYPE_MONTHLY","start":"2024-01-01T00:00:00Z","end":"2024-02-01T00:00:00Z"}}}')
) as samples(id, provider, plan, quota);
