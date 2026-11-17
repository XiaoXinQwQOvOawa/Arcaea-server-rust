//! Login guard (account-lending auto ban), ported from core/login_guard.py.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use sqlx::{MySql, Transaction};

use crate::config::config;
use crate::error::ArcError;
use crate::util::now_secs;

pub type Conn<'a> = &'a mut Transaction<'static, MySql>;

pub const LOGIN_GUARD_BAN_REASON: &str =
    "系统检测：在不同城市使用不同设备登录，疑似账号出借（自动封禁）";

const CACHE_TTL_SUCCESS: i64 = 7 * 86400;
const CACHE_TTL_FAIL: i64 = 600;
const HISTORY_LIMIT: i64 = 60;
const HISTORY_IP_LIMIT: usize = 10;

#[derive(Debug, Clone, Default)]
pub struct IpCity {
    pub city: String,
    pub region: String,
    pub country: String,
}

static MEMORY_CACHE: Lazy<Mutex<HashMap<String, (i64, IpCity)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub fn is_local_ip(ip: &str) -> bool {
    let ip = ip.trim();
    match ip.parse::<IpAddr>() {
        Ok(addr) => match addr {
            IpAddr::V4(v4) => {
                v4.is_private()
                    || v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_documentation()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        },
        Err(_) => true,
    }
}

async fn fetch_city_baidu(ip: &str) -> Option<IpCity> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(4))
        .user_agent("ArcaeaServer-LoginGuard/1.0")
        .build()
        .ok()?;
    let url = format!(
        "https://qifu-api.baidubce.com/ip/local/geo/v1/dip?ip={}",
        percent_encoding::utf8_percent_encode(ip, percent_encoding::NON_ALPHANUMERIC)
    );
    let body: serde_json::Value = client.get(&url).send().await.ok()?.json().await.ok()?;
    if body.get("code").and_then(|v| v.as_str()) != Some("Success") {
        return None;
    }
    let data = body.get("data")?;
    let city = data
        .get("city")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if city.is_empty() {
        return None;
    }
    Some(IpCity {
        city,
        region: data
            .get("prov")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        country: {
            let c = data
                .get("country")
                .and_then(|v| v.as_str())
                .unwrap_or("中国")
                .trim()
                .to_string();
            if c.is_empty() {
                "中国".into()
            } else {
                c
            }
        },
    })
}

async fn fetch_city_ipapi(ip: &str) -> Option<IpCity> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(4))
        .user_agent("ArcaeaServer-LoginGuard/1.0")
        .build()
        .ok()?;
    let url = format!("http://ip-api.com/json/{ip}");
    let body: serde_json::Value = client.get(&url).send().await.ok()?.json().await.ok()?;
    let city = body
        .get("city")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if city.is_empty() {
        return None;
    }
    Some(IpCity {
        city,
        region: body
            .get("regionName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        country: body
            .get("country")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
    })
}

async fn cache_ip_city(conn: Conn<'_>, ip: &str, result: &IpCity) {
    let _ = sqlx::query("replace into web_ip_city values(?,?,?,?,?)")
        .bind(ip)
        .bind(&result.city)
        .bind(&result.region)
        .bind(&result.country)
        .bind(now_secs())
        .execute(&mut **conn)
        .await;
}

pub async fn get_ip_city(conn: Conn<'_>, ip: &str) -> IpCity {
    let now = now_secs();
    {
        let mut cache = MEMORY_CACHE.lock();
        if let Some((expire, result)) = cache.get(ip) {
            if *expire > now {
                return result.clone();
            }
        }
        if cache.len() > 10000 {
            cache.clear();
        }
    }

    let db_row: Option<(String, String, String, Option<i64>)> =
        sqlx::query_as("select city, region, country, checked_at from web_ip_city where ip=?")
            .bind(ip)
            .fetch_optional(&mut **conn)
            .await
            .unwrap_or(None);
    if let Some((city, region, country, checked_at)) = db_row {
        let ttl = if city.trim().is_empty() {
            CACHE_TTL_FAIL
        } else {
            CACHE_TTL_SUCCESS
        };
        if now - checked_at.unwrap_or(0) < ttl {
            let result = IpCity {
                city,
                region,
                country,
            };
            MEMORY_CACHE
                .lock()
                .insert(ip.to_string(), (now + ttl, result.clone()));
            return result;
        }
    }

    let result = fetch_city_baidu(ip).await.or(None);
    let result = match result {
        Some(r) => Some(r),
        None => {
            // ip-api uses http; do it in a nested call
            fetch_city_ipapi(ip).await
        }
    };
    let result = result.unwrap_or_default();
    cache_ip_city(conn, ip, &result).await;
    let ttl = if result.city.trim().is_empty() {
        CACHE_TTL_FAIL
    } else {
        CACHE_TTL_SUCCESS
    };
    MEMORY_CACHE
        .lock()
        .insert(ip.to_string(), (now + ttl, result.clone()));
    result
}

pub async fn login_guard_ban_message(conn: Conn<'_>, user_id: i64) -> Option<String> {
    let r: Option<(i64,)> = sqlx::query_as(
        "select expires_at from web_ban_record where user_id=? and ban_source='auto_lending' and is_active=1 order by id desc limit 1",
    )
    .bind(user_id)
    .fetch_optional(&mut **conn)
    .await
    .ok()?;
    if let Some((expires_at,)) = r {
        if expires_at != 0 {
            let unban = chrono::DateTime::from_timestamp(expires_at / 1000, 0)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            return Some(format!(
                "疑似出现账号出借情况，按要求已被封禁，解封时间：{unban}，如有异议可提交申诉"
            ));
        }
    }
    None
}

async fn apply_login_guard_ban(conn: Conn<'_>, user_id: i64, now_ms: i64) -> Result<(), ArcError> {
    let ban_days = config().login_guard_ban_days.max(1);
    let expiry_ms = now_ms + ban_days * 86_400_000;

    sqlx::query("update user set ban_flag=? where user_id=?")
        .bind(format!("{ban_days}:{expiry_ms}"))
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    sqlx::query("delete from login where user_id=?")
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    sqlx::query("delete from api_login where user_id=?")
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    sqlx::query("update web_ban_record set is_active=0 where user_id=? and is_active=1")
        .bind(user_id)
        .execute(&mut **conn)
        .await?;
    sqlx::query(
        "insert into web_ban_record (user_id, reason, ban_type, duration_days, banned_by, banned_at, expires_at, is_active, ban_source) values (?,?,?,?,?,?,?,?,?)",
    )
    .bind(user_id)
    .bind(LOGIN_GUARD_BAN_REASON)
    .bind("temporary")
    .bind(ban_days)
    .bind(Option::<i64>::None)
    .bind(now_ms)
    .bind(expiry_ms)
    .bind(1)
    .bind("auto_lending")
    .execute(&mut **conn)
    .await?;

    let unban_text = chrono::DateTime::from_timestamp(expiry_ms / 1000, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    Err(ArcError::user_ban(format!(
        "疑似出现账号出借情况，按要求已被封禁，解封时间：{unban_text}，如有异议可提交申诉"
    ))
    .with_code(105)
    .extra(serde_json::json!({"remaining_ts": expiry_ms - now_ms})))
}

/// Login guard entry (check_login_guard).
pub async fn check_login_guard(
    conn: Conn<'_>,
    user_id: i64,
    ip: &str,
    device_id: &str,
    now_ms: i64,
) -> Result<(), ArcError> {
    if !config().enable_login_guard {
        return Ok(());
    }
    let ip = ip.trim();
    let device_id = device_id.trim();
    if ip.is_empty() || device_id.is_empty() || is_local_ip(ip) {
        return Ok(());
    }

    let city = get_ip_city(conn, ip).await.city.trim().to_string();
    if city.is_empty() {
        return Ok(());
    }

    let history: Vec<(String, String, i64)> = sqlx::query_as(
        "select login_ip, login_device, login_time from login where user_id=? order by login_time desc, id desc limit ?",
    )
    .bind(user_id)
    .bind(HISTORY_LIMIT)
    .fetch_all(&mut **conn)
    .await
    .unwrap_or_default();
    if history.is_empty() {
        return Ok(()); // first login: establish baseline
    }

    // 1) known device -> pass
    let known_devices: HashSet<&str> = history
        .iter()
        .filter(|(_, d, _)| !d.trim().is_empty())
        .map(|(_, d, _)| d.trim())
        .collect();
    if known_devices.contains(device_id) || known_devices.is_empty() {
        return Ok(());
    }

    // 2) different device -> compare cities of historical IPs
    let mut known_cities: HashSet<String> = HashSet::new();
    let mut seen_ips: HashSet<String> = HashSet::new();
    let mut checked = 0usize;
    for (hip, _, _) in &history {
        let hip = hip.trim();
        if hip.is_empty() || hip == ip || is_local_ip(hip) {
            continue;
        }
        if !seen_ips.insert(hip.to_string()) {
            continue;
        }
        if checked >= HISTORY_IP_LIMIT {
            break;
        }
        checked += 1;
        let hcity = get_ip_city(conn, hip).await.city.trim().to_string();
        if !hcity.is_empty() {
            known_cities.insert(hcity);
        }
    }

    if known_cities.is_empty() || known_cities.contains(&city) {
        return Ok(());
    }

    // 3) different device + different city -> ban
    apply_login_guard_ban(conn, user_id, now_ms).await
}

#[allow(dead_code)]
fn _touch_mysql_type() -> Option<MySql> {
    None
}
