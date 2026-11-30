//! Chinese phone-number shape, offline origin/yellow-page and optional crowd-tag lookup.
//!
//! [`PhoneChecker`] is immutable after construction and is safe to share between threads.
//! Offline lookups perform no I/O. Network access happens only in [`PhoneChecker::lookup_online`]
//! or when the CLI explicitly populates/refreshes its cache.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread;
use std::time::Duration;

pub mod ffi;

pub const DAT_URL: &str =
    "https://raw.githubusercontent.com/pangongzi/phone/master/src/data/phone.dat";
pub const VCARDS_TREE_URL: &str =
    "https://api.github.com/repos/metowolf/vCards/git/trees/master?recursive=1";
pub const VCARDS_RAW: &str = "https://raw.githubusercontent.com/metowolf/vCards/master/";
pub const DEFAULT_ONLINE_TIMEOUT: Duration = Duration::from_secs(6);

const TENCENT_REFERER: &str = "https://yun.m.qq.com/shouguan/audit/";
const UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36";
const COURIER_TAGS: &[&str] = &[
    "快递", "外卖", "送餐", "闪送", "跑腿", "骑手", "配送", "速递", "物流",
];
const HARASS_TAGS: &[&str] = &[
    "骚扰", "诈骗", "推销", "营销", "广告", "中介", "贷款", "催收", "保险", "理财", "招聘", "猎头",
    "房产", "培训", "作弊", "违法",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneCheckError(pub String);

impl fmt::Display for PhoneCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PhoneCheckError {}

impl From<std::io::Error> for PhoneCheckError {
    fn from(value: std::io::Error) -> Self {
        Self(value.to_string())
    }
}

impl From<serde_json::Error> for PhoneCheckError {
    fn from(value: serde_json::Error) -> Self {
        Self(value.to_string())
    }
}

pub type Result<T> = std::result::Result<T, PhoneCheckError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Mobile,
    Landline,
    #[serde(rename = "service95")]
    Service95,
    #[serde(rename = "service1010")]
    Service1010,
    #[serde(rename = "service400")]
    Service400,
    Short,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoInfo {
    pub prefix: String,
    pub province: String,
    pub city: String,
    pub zip: String,
    pub area_code: String,
    pub carrier: String,
    #[serde(rename = "virtual")]
    pub is_virtual: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YellowEntry {
    pub number: String,
    pub organization: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Area360 {
    pub province: String,
    pub city: String,
    pub sp: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TminiInfo {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub province: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_type: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Online {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tencent_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tencent_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tencent_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area360: Option<Area360>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmini: Option<TminiInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub label: String,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub number: String,
    pub shape: Shape,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geo: Option<GeoInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yellow: Option<YellowEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub online: Option<Online>,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVcard {
    pub organization: String,
    pub category: String,
    pub url: Option<String>,
    pub phones: Vec<String>,
}

fn is_unicode_format_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Strip the same decorations as the reference CLI, then remove a Chinese country-code prefix.
pub fn normalize(raw: &str) -> String {
    let mut s: String = raw
        .trim()
        .chars()
        .filter(|&c| {
            !c.is_whitespace()
                && !is_unicode_format_mark(c)
                && !matches!(c, '-' | '(' | ')' | '（' | '）')
        })
        .collect();
    if let Some(rest) = s.strip_prefix("+86") {
        s = rest.to_owned();
    } else if let Some(rest) = s.strip_prefix("0086") {
        s = rest.to_owned();
    } else if s.starts_with("86") && s.len() == 13 {
        s = s[2..].to_owned();
    }
    s
}

fn digits_of_len(s: &str, lengths: &[usize]) -> bool {
    lengths.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn classify_shape(n: &str) -> Shape {
    let bytes = n.as_bytes();
    if digits_of_len(n, &[11]) && bytes[0] == b'1' && (b'3'..=b'9').contains(&bytes[1]) {
        Shape::Mobile
    } else if digits_of_len(n, &[10, 11, 12]) && bytes[0] == b'0' {
        Shape::Landline
    } else if digits_of_len(n, &[5, 6]) && n.starts_with("95") {
        Shape::Service95
    } else if digits_of_len(n, &[8]) && n.starts_with("1010") {
        Shape::Service1010
    } else if digits_of_len(n, &[10]) && (n.starts_with("400") || n.starts_with("800")) {
        Shape::Service400
    } else if digits_of_len(n, &[3, 4, 5, 6]) {
        Shape::Short
    } else {
        Shape::Unknown
    }
}

fn carrier(card_type: u8) -> &'static str {
    match card_type {
        1 => "移动",
        2 => "联通",
        3 => "电信",
        4 => "电信虚拟",
        5 => "联通虚拟",
        6 => "移动虚拟",
        7 => "广电",
        8 => "广电虚拟",
        _ => "未知",
    }
}

#[derive(Debug, Clone)]
struct AreaRecord {
    province: String,
    city: String,
    zip: String,
}

#[derive(Debug)]
struct DatInner {
    bytes: Vec<u8>,
    index_start: usize,
    area_codes: OnceLock<HashMap<String, AreaRecord>>,
}

/// A validated, immutable `phone.dat` image. Its lazy area-code index is thread-safe.
#[derive(Debug, Clone)]
pub struct PhoneDat {
    inner: Arc<DatInner>,
}

impl PhoneDat {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        if bytes.len() < 8 || !bytes[..4].iter().all(u8::is_ascii_digit) || !bytes[..4].is_ascii() {
            return Err(PhoneCheckError(format!(
                "phone.dat download is not a phone.dat ({} bytes)",
                bytes.len()
            )));
        }
        let index_start = u32::from_le_bytes(
            bytes[4..8]
                .try_into()
                .map_err(|_| PhoneCheckError("phone.dat has a truncated header".to_owned()))?,
        ) as usize;
        if index_start < 8 || index_start >= bytes.len() || (bytes.len() - index_start) % 9 != 0 {
            return Err(PhoneCheckError(
                "phone.dat has an invalid index offset or length".to_owned(),
            ));
        }
        Ok(Self {
            inner: Arc::new(DatInner {
                bytes,
                index_start,
                area_codes: OnceLock::new(),
            }),
        })
    }

    pub fn version(&self) -> &str {
        // Construction validates these four ASCII digits.
        std::str::from_utf8(&self.inner.bytes[..4]).unwrap_or("????")
    }

    fn index_count(&self) -> usize {
        (self.inner.bytes.len() - self.inner.index_start) / 9
    }

    fn index_entry(&self, index: usize) -> Option<(u32, u32, u8)> {
        let at = self.inner.index_start.checked_add(index.checked_mul(9)?)?;
        let entry = self.inner.bytes.get(at..at + 9)?;
        Some((
            u32::from_le_bytes(entry[..4].try_into().ok()?),
            u32::from_le_bytes(entry[4..8].try_into().ok()?),
            entry[8],
        ))
    }

    fn record_fields(&self, offset: u32) -> Option<[String; 4]> {
        let offset = offset as usize;
        if offset < 8 || offset >= self.inner.index_start {
            return None;
        }
        let rest = self.inner.bytes.get(offset..self.inner.index_start)?;
        let end = rest.iter().position(|b| *b == 0)?;
        let record = String::from_utf8_lossy(&rest[..end]);
        let mut fields = record.split('|');
        Some([
            fields.next().unwrap_or_default().to_owned(),
            fields.next().unwrap_or_default().to_owned(),
            fields.next().unwrap_or_default().to_owned(),
            fields.next().unwrap_or_default().to_owned(),
        ])
    }

    pub fn lookup(&self, digits: &str) -> Option<GeoInfo> {
        let prefix = digits.as_bytes().get(..7)?;
        if !prefix.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let key = std::str::from_utf8(prefix).ok()?.parse::<u32>().ok()?;
        let (mut lo, mut hi) = (0usize, self.index_count());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (candidate, _, _) = self.index_entry(mid)?;
            if candidate < key {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let (candidate, record_offset, card_type) = self.index_entry(lo)?;
        if candidate != key {
            return None;
        }
        let [province, city, zip, area_code] = self.record_fields(record_offset)?;
        let carrier = carrier(card_type).to_owned();
        Some(GeoInfo {
            prefix: std::str::from_utf8(prefix).ok()?.to_owned(),
            province,
            city,
            zip,
            area_code,
            is_virtual: carrier.contains("虚拟"),
            carrier,
        })
    }

    fn area_codes(&self) -> &HashMap<String, AreaRecord> {
        self.inner.area_codes.get_or_init(|| {
            let mut map = HashMap::new();
            let mut seen = HashSet::new();
            for i in 0..self.index_count() {
                let Some((_, offset, _)) = self.index_entry(i) else {
                    continue;
                };
                if !seen.insert(offset) {
                    continue;
                }
                let Some([province, city, zip, area_code]) = self.record_fields(offset) else {
                    continue;
                };
                if !area_code.is_empty() {
                    map.entry(area_code).or_insert(AreaRecord {
                        province,
                        city,
                        zip,
                    });
                }
            }
            map
        })
    }

    pub fn landline_geo(&self, n: &str) -> Option<GeoInfo> {
        let map = self.area_codes();
        let a3 = n.get(..3);
        let a4 = n.get(..4);
        let (area_code, hit) = a3
            .and_then(|a| map.get(a).map(|hit| (a, hit)))
            .or_else(|| a4.and_then(|a| map.get(a).map(|hit| (a, hit))))?;
        Some(GeoInfo {
            prefix: area_code.to_owned(),
            province: hit.province.clone(),
            city: hit.city.clone(),
            zip: hit.zip.clone(),
            area_code: area_code.to_owned(),
            carrier: "固话".to_owned(),
            is_virtual: false,
        })
    }
}

fn unquote(value: &str) -> &str {
    let value = value
        .strip_prefix('"')
        .or_else(|| value.strip_prefix('\''))
        .unwrap_or(value);
    value
        .strip_suffix('"')
        .or_else(|| value.strip_suffix('\''))
        .unwrap_or(value)
}

/// Parse the small, fixed vCards YAML subset without adding a YAML dependency.
pub fn parse_vcard(text: &str, category: &str) -> Option<ParsedVcard> {
    let mut organization = None;
    let mut url = None;
    let mut phones = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(value) = line.strip_prefix("  organization:") {
            organization = Some(unquote(value.trim()).to_owned());
        } else if let Some(value) = line.strip_prefix("  url:") {
            url = value.split_whitespace().next().map(str::to_owned);
        } else if line
            .strip_prefix("  cellPhone:")
            .is_some_and(|value| value.trim().is_empty())
            && phones.is_none()
        {
            let mut values = Vec::new();
            while let Some(next) = lines.peek() {
                let Some(value) = next.strip_prefix("    - ") else {
                    break;
                };
                let number = normalize(unquote(value.trim()));
                if !number.is_empty() {
                    values.push(number);
                }
                lines.next();
            }
            phones = Some(values);
        }
    }
    let organization = organization?;
    if organization.is_empty() {
        return None;
    }
    Some(ParsedVcard {
        organization,
        category: category.to_owned(),
        url,
        phones: phones.unwrap_or_default(),
    })
}

pub fn lookup_yellow(entries: &[YellowEntry], n: &str) -> Option<YellowEntry> {
    entries.iter().find(|entry| entry.number == n).cloned()
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

/// Apply the reference verdict precedence: yellow page, crowd tags, then number shape.
pub fn decide(
    shape: Shape,
    geo: Option<&GeoInfo>,
    yellow: Option<&YellowEntry>,
    online: Option<&Online>,
) -> Verdict {
    let mut reasons = Vec::new();
    let mut tags = Vec::new();
    if let Some(text) = online.and_then(|on| on.tencent_text.as_ref()) {
        tags.push(text.clone());
    }
    if let Some(text) = online
        .and_then(|on| on.tmini.as_ref())
        .map(|t| t.text.clone())
    {
        tags.push(text);
    }
    match online.and_then(|on| on.tencent_code) {
        Some(2 | 4) => tags.push("营销".to_owned()),
        Some(1) => tags.push("机构".to_owned()),
        _ => {}
    }

    if let Some(yellow) = yellow {
        reasons.push(format!(
            "黄页命中 {}/{}",
            yellow.category, yellow.organization
        ));
        if contains_any(&yellow.category, &["快递", "外卖"]) {
            return Verdict {
                label: "快递/外卖（平台官方号）".to_owned(),
                reasons,
            };
        }
        return Verdict {
            label: format!("机构（{}：{}）", yellow.category, yellow.organization),
            reasons,
        };
    }

    let courier: Vec<&str> = tags
        .iter()
        .map(String::as_str)
        .filter(|tag| contains_any(tag, COURIER_TAGS))
        .collect();
    let harass: Vec<&str> = tags
        .iter()
        .map(String::as_str)
        .filter(|tag| contains_any(tag, HARASS_TAGS))
        .collect();
    if !courier.is_empty() {
        reasons.push(format!("众包标记 {}", courier.join("/")));
    }
    if !harass.is_empty() {
        reasons.push(format!("众包标记 {}", harass.join("/")));
    }
    if !courier.is_empty() && harass.is_empty() {
        return Verdict {
            label: "快递/外卖（众包标记）".to_owned(),
            reasons,
        };
    }
    if !harass.is_empty() {
        return Verdict {
            label: if courier.is_empty() {
                "骚扰/营销"
            } else {
                "骚扰/营销（与快递标记并存）"
            }
            .to_owned(),
            reasons,
        };
    }
    if tags.iter().any(|tag| tag == "机构" || tag == "商户认证") {
        return Verdict {
            label: format!(
                "机构（腾讯：{}）",
                online
                    .and_then(|on| on.tencent_note.as_deref())
                    .unwrap_or("未知")
            ),
            reasons,
        };
    }

    match shape {
        Shape::Service95 => Verdict {
            label: "企业 95xxx 客服号（非黄页）".to_owned(),
            reasons: vec!["95xxx 为工信部核配的全国统一客服号段".to_owned()],
        },
        Shape::Service1010 => Verdict {
            label: "企业 1010xxxx 总机号（非黄页）".to_owned(),
            reasons,
        },
        Shape::Service400 => Verdict {
            label: "企业 400/800 号（非黄页）".to_owned(),
            reasons,
        },
        Shape::Short => Verdict {
            label: "短号/政务热线（非黄页）".to_owned(),
            reasons,
        },
        Shape::Mobile => {
            if geo.is_some_and(|geo| geo.is_virtual) {
                reasons.push(
                    "虚拟运营商号段 → 常为隐私号（外卖/快递/网约车/中介外呼共用），不足以单独定性"
                        .to_owned(),
                );
            }
            if online.and_then(|on| on.tencent_code) == Some(0) {
                reasons.push("腾讯：无标记".to_owned());
            }
            Verdict {
                label: "普通手机号（无标记，可能是骑手/快递员本人或私人）".to_owned(),
                reasons,
            }
        }
        Shape::Landline => Verdict {
            label: "固话（无标记）".to_owned(),
            reasons: if geo.is_some() {
                Vec::new()
            } else {
                vec!["未知区号".to_owned()]
            },
        },
        Shape::Unknown => Verdict {
            label: "无法识别的号码形态".to_owned(),
            reasons,
        },
    }
}

/// Immutable lookup context. Cloning it is cheap; the DAT bytes and yellow entries are shared.
#[derive(Debug, Clone)]
pub struct PhoneChecker {
    dat: PhoneDat,
    yellow: Arc<Vec<YellowEntry>>,
}

impl PhoneChecker {
    pub fn new(dat: PhoneDat, yellow: Vec<YellowEntry>) -> Self {
        Self {
            dat,
            yellow: Arc::new(yellow),
        }
    }

    pub fn from_bytes(dat: Vec<u8>, vcards_json: &str) -> Result<Self> {
        Ok(Self::new(
            PhoneDat::from_bytes(dat)?,
            serde_json::from_str(vcards_json)?,
        ))
    }

    /// Load an existing cache without downloading or creating anything.
    pub fn from_cache_dir(cache_dir: impl AsRef<Path>) -> Result<Self> {
        let cache_dir = cache_dir.as_ref();
        let dat = fs::read(cache_dir.join("phone.dat"))?;
        let yellow = fs::read_to_string(cache_dir.join("vcards.json"))?;
        Self::from_bytes(dat, &yellow)
    }

    pub fn dat(&self) -> &PhoneDat {
        &self.dat
    }

    pub fn yellow_count(&self) -> usize {
        self.yellow.len()
    }

    /// Fast, deterministic, entirely offline lookup.
    pub fn lookup(&self, raw: &str) -> CheckResult {
        self.build_result(raw, None)
    }

    /// Explicitly opt into crowd-tag requests. No request is made by [`Self::lookup`].
    pub fn lookup_online(&self, raw: &str, timeout: Duration) -> CheckResult {
        self.lookup_online_with_base(raw, timeout, None)
    }

    #[doc(hidden)]
    pub fn lookup_online_with_base(
        &self,
        raw: &str,
        timeout: Duration,
        base_url: Option<&str>,
    ) -> CheckResult {
        let number = normalize(raw);
        let shape = classify_shape(&number);
        let online = lookup_online_with_base(&number, shape, timeout, base_url);
        self.build_result_normalized(number, shape, Some(online))
    }

    fn build_result(&self, raw: &str, online: Option<Online>) -> CheckResult {
        let number = normalize(raw);
        let shape = classify_shape(&number);
        self.build_result_normalized(number, shape, online)
    }

    fn build_result_normalized(
        &self,
        number: String,
        shape: Shape,
        online: Option<Online>,
    ) -> CheckResult {
        let geo = match shape {
            Shape::Mobile => self.dat.lookup(&number),
            Shape::Landline => self.dat.landline_geo(&number),
            _ => None,
        };
        let yellow = lookup_yellow(&self.yellow, &number);
        let verdict = decide(shape, geo.as_ref(), yellow.as_ref(), online.as_ref());
        CheckResult {
            number,
            shape,
            geo,
            yellow,
            online,
            verdict,
        }
    }
}

fn http_agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        .user_agent(UA)
        .build()
}

fn response_text(response: ureq::Response) -> Result<String> {
    response
        .into_string()
        .map_err(|error| PhoneCheckError(error.to_string()))
}

fn download(url: &str, what: &str, timeout: Duration) -> Result<Vec<u8>> {
    let response = http_agent(timeout)
        .get(url)
        .call()
        .map_err(|error| PhoneCheckError(format!("{what} download failed: {error} ({url})")))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut response.into_reader(), &mut bytes)
        .map_err(|error| PhoneCheckError(format!("{what} download failed: {error} ({url})")))?;
    Ok(bytes)
}

fn download_text(url: &str, what: &str, timeout: Duration) -> Result<String> {
    let response = http_agent(timeout)
        .get(url)
        .call()
        .map_err(|error| PhoneCheckError(format!("{what} download failed: {error} ({url})")))?;
    response_text(response)
        .map_err(|error| PhoneCheckError(format!("{what} download failed: {error} ({url})")))
}

fn ensure_dat(cache_dir: &Path, refresh: bool, dat_url: Option<&str>) -> Result<PhoneDat> {
    let path = cache_dir.join("phone.dat");
    if !refresh {
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(dat) = PhoneDat::from_bytes(bytes) {
                return Ok(dat);
            }
        }
    }
    let url = dat_url.unwrap_or(DAT_URL);
    let bytes = download(url, "phone.dat", Duration::from_secs(120))?;
    let dat = PhoneDat::from_bytes(bytes.clone())?;
    fs::create_dir_all(cache_dir)?;
    fs::write(path, bytes)?;
    Ok(dat)
}

fn encode_path(path: &str) -> String {
    let mut encoded = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn ensure_yellow(cache_dir: &Path, refresh: bool) -> Result<Vec<YellowEntry>> {
    let path = cache_dir.join("vcards.json");
    if !refresh {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(entries) = serde_json::from_str(&text) {
                return Ok(entries);
            }
        }
    }
    let tree_text = download_text(VCARDS_TREE_URL, "vCards tree", Duration::from_secs(20))?;
    let tree: Value = serde_json::from_str(&tree_text)?;
    let paths: Vec<String> = tree
        .get("tree")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("path").and_then(Value::as_str))
        .filter(|path| path.starts_with("data/") && path.ends_with(".yaml"))
        .map(str::to_owned)
        .collect();

    let agent = http_agent(Duration::from_secs(20));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = paths.len().clamp(1, 8);
    let (tx, rx) = mpsc::channel();
    let mut downloaded = thread::scope(|scope| {
        for _ in 0..workers {
            let tx = tx.clone();
            let agent = agent.clone();
            let paths = &paths;
            let next = &next;
            scope.spawn(move || loop {
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(path) = paths.get(index) else {
                    break;
                };
                let mut entries = Vec::new();
                if let Ok(response) = agent
                    .get(&format!("{VCARDS_RAW}{}", encode_path(path)))
                    .call()
                {
                    if let Ok(text) = response_text(response) {
                        let category = path.split('/').nth(1).unwrap_or_default();
                        if let Some(parsed) = parse_vcard(&text, category) {
                            entries.extend(parsed.phones.into_iter().map(|number| YellowEntry {
                                number,
                                organization: parsed.organization.clone(),
                                category: parsed.category.clone(),
                                url: parsed.url.clone(),
                            }));
                        }
                    }
                }
                let _ = tx.send((index, entries));
            });
        }
        drop(tx);
        rx.into_iter().collect::<Vec<(usize, Vec<YellowEntry>)>>()
    });
    downloaded.sort_by_key(|(index, _)| *index);
    let entries: Vec<YellowEntry> = downloaded
        .into_iter()
        .flat_map(|(_, entries)| entries)
        .collect();
    if entries.is_empty() {
        return Err(PhoneCheckError(
            "vCards download produced no entries".to_owned(),
        ));
    }
    fs::create_dir_all(cache_dir)?;
    fs::write(path, serde_json::to_vec(&entries)?)?;
    Ok(entries)
}

fn get_optional(agent: &ureq::Agent, url: &str, referer: Option<&str>) -> Option<String> {
    let mut request = agent.get(url);
    if let Some(referer) = referer {
        request = request.set("Referer", referer);
    }
    response_text(request.call().ok()?).ok()
}

fn encode_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn jsonp(text: Option<String>) -> Option<Value> {
    let text = text?;
    let trimmed = text.trim();
    // Plain JSON is valid too; parentheses inside one of its strings must not trigger JSONP slicing.
    if let Ok(value) = serde_json::from_str(trimmed) {
        return Some(value);
    }
    let body = match (trimmed.find('('), trimmed.rfind(')')) {
        (Some(open), Some(close)) if close > open => &trimmed[open + 1..close],
        _ => trimmed,
    };
    serde_json::from_str(body).ok()
}

/// Remove ANSI escape sequences and control characters before any remote text reaches output.
fn sanitize_online_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for code in chars.by_ref() {
                        if ('@'..='~').contains(&code) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    let mut escaped = false;
                    for code in chars.by_ref() {
                        if code == '\u{7}' || (escaped && code == '\\') {
                            break;
                        }
                        escaped = code == '\u{1b}';
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

fn parse_online(
    tx_mobile: Option<String>,
    tx_landline: Option<String>,
    area360: Option<String>,
    tmini: Option<String>,
) -> Online {
    let mut out = Online::default();
    if let Some(data) = jsonp(tx_mobile).and_then(|value| value.get("data").and_then(Value::as_i64))
    {
        out.tencent_code = Some(data);
        out.tencent_note = Some(
            match data {
                0 => "无标记",
                1 => "机构电话",
                2 => "广告营销",
                4 => "商业营销",
                5 => "商户认证",
                _ => "未知代码",
            }
            .to_owned(),
        );
    }
    if let Some(value) = jsonp(tx_landline) {
        if value.get("reCode").and_then(Value::as_i64) == Some(0) {
            out.tencent_text = value
                .get("data")
                .and_then(Value::as_str)
                .map(sanitize_online_text);
        }
    }
    if let Ok(value) = serde_json::from_str::<Value>(&area360.unwrap_or_default()) {
        if let Some(data) = value.get("data") {
            let province = data.get("province").and_then(Value::as_str);
            let sp = data.get("sp").and_then(Value::as_str);
            if province.is_some_and(|p| !p.is_empty())
                || (province.is_some() && sp.is_some_and(|s| !s.is_empty()))
            {
                out.area360 = Some(Area360 {
                    province: sanitize_online_text(province.unwrap_or_default()),
                    city: sanitize_online_text(
                        data.get("city").and_then(Value::as_str).unwrap_or_default(),
                    ),
                    sp: sanitize_online_text(sp.unwrap_or_default()),
                });
            }
        }
    }
    if let Ok(value) = serde_json::from_str::<Value>(&tmini.unwrap_or_default()) {
        if let Some(data) = value.get("data") {
            if let Some(text) = data.get("Text").and_then(Value::as_str) {
                // Empty Text is intentionally retained: the CLI renders it as (无标签).
                out.tmini = Some(TminiInfo {
                    text: sanitize_online_text(text).trim().to_owned(),
                    province: data
                        .get("Province")
                        .and_then(Value::as_str)
                        .map(sanitize_online_text),
                    city: data
                        .get("City")
                        .and_then(Value::as_str)
                        .map(sanitize_online_text),
                    card_type: data
                        .get("CardType")
                        .and_then(Value::as_str)
                        .map(sanitize_online_text),
                });
            }
        }
    }
    out
}

/// Query Tencent, 360 and tmini concurrently. Every source is optional and failures are omitted.
pub fn lookup_online(n: &str, shape: Shape, timeout: Duration) -> Online {
    lookup_online_with_base(n, shape, timeout, None)
}

/// The optional base URL exists for mirrors and hermetic loopback tests. Production paths,
/// including Tencent's historical `moblie_phone_type` spelling and its Referer, stay unchanged.
#[doc(hidden)]
pub fn lookup_online_with_base(
    n: &str,
    shape: Shape,
    timeout: Duration,
    base_url: Option<&str>,
) -> Online {
    let agent = http_agent(timeout);
    let n = encode_component(n);
    let base = base_url.unwrap_or("").trim_end_matches('/');
    let (tencent_base, area_base, tmini_base) = if base.is_empty() {
        (
            "https://yun.m.qq.com",
            "https://cx.shouji.360.cn",
            "https://tmini.net",
        )
    } else {
        (base, base, base)
    };
    let tencentable = matches!(
        shape,
        Shape::Mobile | Shape::Service95 | Shape::Service1010 | Shape::Short
    );
    let (tx_mobile, tx_landline, area360, tmini) = thread::scope(|scope| {
        let mobile_agent = agent.clone();
        let landline_agent = agent.clone();
        let area_agent = agent.clone();
        let tmini_agent = agent.clone();
        let mobile_n = n.clone();
        let landline_n = n.clone();
        let area_n = n.clone();
        let tmini_n = n.clone();
        let mobile = scope.spawn(move || {
            tencentable.then(|| {
                get_optional(
                    &mobile_agent,
                    &format!(
                        "{tencent_base}/core/sjg/moblie_phone_type?phone={mobile_n}&callback=cb"
                    ),
                    Some(TENCENT_REFERER),
                )
            })?
        });
        let landline = scope.spawn(move || {
            (shape == Shape::Landline).then(|| {
                get_optional(
                    &landline_agent,
                    &format!(
                        "{tencent_base}/core/sjg/phone_type_uncode?phone={landline_n}&callback=cb"
                    ),
                    Some(TENCENT_REFERER),
                )
            })?
        });
        let area = scope.spawn(move || {
            get_optional(
                &area_agent,
                &format!("{area_base}/phonearea.php?number={area_n}"),
                None,
            )
        });
        let tmini = scope.spawn(move || {
            get_optional(
                &tmini_agent,
                &format!("{tmini_base}/api/PhoneInfo?phone={tmini_n}"),
                None,
            )
        });
        (
            mobile.join().unwrap_or(None),
            landline.join().unwrap_or(None),
            area.join().unwrap_or(None),
            tmini.join().unwrap_or(None),
        )
    });
    parse_online(tx_mobile, tx_landline, area360, tmini)
}

pub fn default_cache_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".cache").join("phone-check")
    } else if let Some(home) = std::env::var_os("USERPROFILE") {
        PathBuf::from(home).join(".cache").join("phone-check")
    } else {
        PathBuf::from(".cache").join("phone-check")
    }
}

/// Populate or refresh the CLI cache. This is the only high-level library operation that downloads
/// offline data; it is deliberately not used by [`PhoneChecker::from_cache_dir`] or FFI constructors.
pub fn ensure_cache(
    cache_dir: &Path,
    refresh: bool,
    dat_url: Option<&str>,
) -> Result<PhoneChecker> {
    // DAT is deliberately completed first: a DAT URL failure cannot trigger the vCards downloads.
    let dat = ensure_dat(cache_dir, refresh, dat_url)?;
    let yellow = ensure_yellow(cache_dir, refresh)?;
    Ok(PhoneChecker::new(dat, yellow))
}

/// Serialize one result for FFI and other JSON-oriented embedders.
pub fn result_json(result: &CheckResult) -> Result<String> {
    Ok(serde_json::to_string(result)?)
}

/// JSON envelope returned by the C lookup functions.
pub fn ffi_success_json(result: &CheckResult) -> String {
    json!({ "ok": true, "result": result }).to_string()
}

pub fn ffi_error_json(error: impl fmt::Display) -> String {
    json!({ "ok": false, "error": error.to_string() }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic phone.dat: four record strings and sorted uint32 index entries. No network or
    /// real cache is used anywhere in the Rust test suite.
    pub(crate) fn build_dat(records: &[(u32, u8, &str)]) -> Vec<u8> {
        let mut records_region = Vec::new();
        let mut offsets = HashMap::new();
        for (_, _, text) in records {
            if offsets.contains_key(*text) {
                continue;
            }
            offsets.insert(*text, 8 + records_region.len() as u32);
            records_region.extend_from_slice(text.as_bytes());
            records_region.push(0);
        }
        let index_start = 8 + records_region.len() as u32;
        let mut sorted = records.to_vec();
        sorted.sort_by_key(|(prefix, _, _)| *prefix);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"2502");
        bytes.extend_from_slice(&index_start.to_le_bytes());
        bytes.extend_from_slice(&records_region);
        for (prefix, card_type, text) in sorted {
            bytes.extend_from_slice(&prefix.to_le_bytes());
            bytes.extend_from_slice(&offsets[text].to_le_bytes());
            bytes.push(card_type);
        }
        bytes
    }

    pub(crate) fn synthetic_dat() -> PhoneDat {
        PhoneDat::from_bytes(build_dat(&[
            (1380013, 1, "北京|北京|100000|010"),
            (1381111, 1, "上海|上海|200000|021"),
            (1381234, 1, "江苏|连云港|222000|0518"),
            (1382222, 2, "广东|深圳|518000|0755"),
            (1651234, 6, "北京|北京|100000|010"),
        ]))
        .expect("synthetic DAT is valid")
    }

    fn yellow(number: &str, organization: &str, category: &str) -> YellowEntry {
        YellowEntry {
            number: number.to_owned(),
            organization: organization.to_owned(),
            category: category.to_owned(),
            url: None,
        }
    }

    #[test]
    fn normalize_strips_country_codes_and_formatting() {
        assert_eq!(normalize("+86 138-0013-8000"), "13800138000");
        assert_eq!(normalize("8613800138000"), "13800138000");
        assert_eq!(normalize("008613800138000"), "13800138000");
        assert_eq!(normalize("(020) 1234 5678"), "02012345678");
        assert_eq!(normalize("0755-1234 5678"), "075512345678");
        assert_eq!(
            normalize("\u{202A}+86 138-0013-8000\u{202C}"),
            "13800138000"
        );
        assert_eq!(normalize("\u{2068}(020) 1234 5678\u{2069}"), "02012345678");
        assert_eq!(normalize("\u{200E}95338\u{200F}"), "95338");
    }

    #[test]
    fn classify_shape_names_each_shape() {
        assert_eq!(classify_shape("13800138000"), Shape::Mobile);
        assert_eq!(classify_shape("02012345678"), Shape::Landline);
        assert_eq!(classify_shape("95338"), Shape::Service95);
        assert_eq!(classify_shape("950616"), Shape::Service95);
        assert_eq!(classify_shape("10109777"), Shape::Service1010);
        assert_eq!(classify_shape("4008507777"), Shape::Service400);
        assert_eq!(classify_shape("96110"), Shape::Short);
        assert_eq!(classify_shape("12345"), Shape::Short);
        assert_eq!(classify_shape("123456789012"), Shape::Unknown);
        assert_eq!(classify_shape(&normalize("Mom")), Shape::Unknown);
        assert_eq!(classify_shape(&normalize("张三")), Shape::Unknown);
    }

    #[test]
    fn dat_binary_search_and_card_types_match_reference() {
        let dat = synthetic_dat();
        let geo = dat.lookup("13800138000").expect("prefix exists");
        assert_eq!(geo.province, "北京");
        assert_eq!(geo.carrier, "移动");
        assert!(!geo.is_virtual);
        assert_eq!(dat.lookup("13812345678").expect("prefix").city, "连云港");
        let virtual_geo = dat.lookup("16512345678").expect("virtual prefix");
        assert_eq!(virtual_geo.carrier, "移动虚拟");
        assert!(virtual_geo.is_virtual);
        assert!(dat.lookup("13899990000").is_none());
        assert_eq!(dat.lookup("1380013").expect("bare prefix").province, "北京");
        assert!(dat.lookup("138001").is_none());
    }

    #[test]
    fn landline_geo_uses_the_dat_area_codes() {
        let dat = synthetic_dat();
        let shanghai = dat.landline_geo("02112345678").expect("area code");
        assert_eq!(shanghai.city, "上海");
        assert_eq!(shanghai.area_code, "021");
        let shenzhen = dat.landline_geo("075512345678").expect("area code");
        assert_eq!(shenzhen.city, "深圳");
        assert_eq!(shenzhen.area_code, "0755");
        assert!(dat.landline_geo("02912345678").is_none());
    }

    #[test]
    fn vcard_parser_reads_the_supported_yaml_subset() {
        let parsed = parse_vcard(
            concat!(
                "basic:\n",
                "  organization: 示例物流\n",
                "  cellPhone:\n",
                "    - 95338\n",
                "    - \"400-811-1111\"\n",
                "  workEmail:\n",
                "    - email: nobody@example.invalid\n",
                "      label: x\n",
                "  url: https://example.invalid/hotline\n",
            ),
            "快递物流",
        )
        .expect("organization exists");
        assert_eq!(parsed.organization, "示例物流");
        assert_eq!(parsed.category, "快递物流");
        assert_eq!(
            parsed.url.as_deref(),
            Some("https://example.invalid/hotline")
        );
        assert_eq!(parsed.phones, ["95338", "4008111111"]);
        assert!(parse_vcard("basic:\n  name: x\n", "x").is_none());
        assert!(parse_vcard("basic:\n  organization:   \n", "x").is_none());
    }

    #[test]
    fn verdict_precedence_matches_reference() {
        let courier_yellow = yellow("95338", "示例物流", "快递物流");
        assert_eq!(
            decide(Shape::Service95, None, Some(&courier_yellow), None).label,
            "快递/外卖（平台官方号）"
        );
        let bank = yellow("95555", "示例银行", "金融银行");
        assert_eq!(
            decide(Shape::Service95, None, Some(&bank), None).label,
            "机构（金融银行：示例银行）"
        );
        let courier_online = Online {
            tmini: Some(TminiInfo {
                text: "快递送餐".to_owned(),
                province: None,
                city: None,
                card_type: None,
            }),
            ..Online::default()
        };
        assert_eq!(
            decide(Shape::Mobile, None, None, Some(&courier_online)).label,
            "快递/外卖（众包标记）"
        );
        let harass_online = Online {
            tencent_text: Some("商业营销".to_owned()),
            tmini: Some(TminiInfo {
                text: "广告推销".to_owned(),
                province: None,
                city: None,
                card_type: None,
            }),
            ..Online::default()
        };
        assert_eq!(
            decide(Shape::Landline, None, None, Some(&harass_online)).label,
            "骚扰/营销"
        );
        let mixed = Online {
            tencent_code: Some(4),
            ..courier_online.clone()
        };
        assert!(decide(Shape::Mobile, None, None, Some(&mixed))
            .label
            .contains("并存"));
        let virtual_geo = GeoInfo {
            prefix: "1651234".to_owned(),
            province: "北京".to_owned(),
            city: "北京".to_owned(),
            zip: "100000".to_owned(),
            area_code: "010".to_owned(),
            carrier: "移动虚拟".to_owned(),
            is_virtual: true,
        };
        let unmarked = Online {
            tencent_code: Some(0),
            ..Online::default()
        };
        let verdict = decide(Shape::Mobile, Some(&virtual_geo), None, Some(&unmarked));
        assert!(verdict.label.contains("普通手机号"));
        assert!(verdict.reasons.iter().any(|r| r.contains("虚拟运营商")));
        assert_eq!(
            decide(Shape::Unknown, None, None, None).label,
            "无法识别的号码形态"
        );
    }

    #[test]
    fn online_parsers_accept_json_and_jsonp_without_network() {
        let parsed = parse_online(
            Some("cb({\"data\":4,\"reCode\":0});".to_owned()),
            Some("cb({\"data\":\"商业营销\",\"reCode\":0});".to_owned()),
            Some("{\"code\":0,\"data\":{\"province\":\"北京\",\"city\":\"\",\"sp\":\"移动\"}}".to_owned()),
            Some("{\"code\":0,\"data\":{\"Province\":\"北京\",\"City\":\"北京\",\"CardType\":\"移动\",\"Text\":\" 广告推销 \"}}".to_owned()),
        );
        assert_eq!(parsed.tencent_code, Some(4));
        assert_eq!(parsed.tencent_note.as_deref(), Some("商业营销"));
        assert_eq!(parsed.tencent_text.as_deref(), Some("商业营销"));
        assert_eq!(parsed.area360.expect("360 data").province, "北京");
        assert_eq!(parsed.tmini.expect("tmini data").text, "广告推销");
    }

    #[test]
    fn checker_is_send_sync_and_offline_lookup_is_repeatable() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<PhoneChecker>();
        let checker = PhoneChecker::new(synthetic_dat(), Vec::new());
        let first = checker.lookup("+86 138-0013-8000");
        let second = checker.lookup("+86 138-0013-8000");
        assert_eq!(first, second);
        assert!(first.online.is_none());
        assert_eq!(first.geo.expect("offline geo").province, "北京");
    }

    #[test]
    fn malformed_dat_is_rejected_without_panicking() {
        assert!(PhoneDat::from_bytes(Vec::new()).is_err());
        assert!(PhoneDat::from_bytes(b"2502\0\0\0\0".to_vec()).is_err());
        assert!(PhoneDat::from_bytes(b"2502\x08\0\0\0".to_vec()).is_err());
        let mut index_record = build_dat(&[(1380013, 1, "北京|北京|100000|010")]);
        let index_start =
            u32::from_le_bytes(index_record[4..8].try_into().expect("header")) as usize;
        index_record[index_start + 4..index_start + 8]
            .copy_from_slice(&(index_start as u32).to_le_bytes());
        let index_record = PhoneDat::from_bytes(index_record).expect("structurally valid index");
        assert!(index_record.lookup("13800138000").is_none());
        let complete = build_dat(&[(1380013, 1, "北京|北京|100000|010")]);
        for length in 0..complete.len() {
            if let Ok(truncated) = PhoneDat::from_bytes(complete[..length].to_vec()) {
                let _ = truncated.lookup("13800138000");
                let _ = truncated.landline_geo("01012345678");
            }
        }
    }

    #[test]
    fn plain_json_with_parentheses_is_not_mistaken_for_jsonp() {
        let parsed = parse_online(
            Some("{\"data\":\"商业(营销)\",\"reCode\":0}".to_owned()),
            None,
            None,
            None,
        );
        assert_eq!(parsed.tencent_code, None);
        let landline = parse_online(
            None,
            Some("{\"data\":\"商业(营销)\",\"reCode\":0}".to_owned()),
            None,
            None,
        );
        assert_eq!(landline.tencent_text.as_deref(), Some("商业(营销)"));
    }

    #[test]
    fn online_text_strips_ansi_and_controls_but_keeps_empty_label() {
        let parsed = parse_online(
            None,
            Some("cb({\"data\":\"商业\\u001b[31m营销\\n\",\"reCode\":0});".to_owned()),
            None,
            Some("{\"data\":{\"Text\":\"\"}}".to_owned()),
        );
        assert_eq!(parsed.tencent_text.as_deref(), Some("商业营销"));
        assert_eq!(parsed.tmini.expect("empty label is retained").text, "");
    }
}
