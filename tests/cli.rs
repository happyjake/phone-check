use phone_check::YellowEntry;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

fn build_dat(records: &[(u32, u8, &str)]) -> Vec<u8> {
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

fn synthetic_cache() -> TempDir {
    let cache = tempfile::tempdir().expect("temporary cache");
    let dat = build_dat(&[
        (1380013, 1, "北京|北京|100000|010"),
        (1381111, 1, "上海|上海|200000|021"),
        (1383333, 2, "广东|广州|510000|020"),
        (1382222, 2, "广东|深圳|518000|0755"),
        (1651234, 6, "北京|北京|100000|010"),
    ]);
    fs::write(cache.path().join("phone.dat"), dat).expect("synthetic DAT");
    let yellow = [
        YellowEntry {
            number: "95338".to_owned(),
            organization: "示例快递".to_owned(),
            category: "快递物流".to_owned(),
            url: Some("https://example.invalid/courier".to_owned()),
        },
        YellowEntry {
            number: "057188808880".to_owned(),
            organization: "示例政务".to_owned(),
            category: "政府机构".to_owned(),
            url: Some("https://example.invalid/government".to_owned()),
        },
    ];
    fs::write(
        cache.path().join("vcards.json"),
        serde_json::to_vec(&yellow).expect("yellow JSON"),
    )
    .expect("synthetic yellow cache");
    cache
}

fn run(cache: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_phone-check"))
        .args(args)
        .env("PHONE_CHECK_CACHE", cache)
        // No proxy or endpoint inherited from the environment can turn an offline test into a fetch.
        .env_remove("PHONE_CHECK_DAT_URL")
        .env_remove("PHONE_CHECK_ONLINE_BASE")
        .output()
        .expect("run Rust CLI")
}

#[test]
fn offline_cli_matches_reference_json_with_synthetic_cache_only() {
    let cache = synthetic_cache();
    let output = run(
        cache.path(),
        &[
            "+86 138-0013-8000",
            "16512345678",
            "13899990000",
            "95338",
            "021-12345678",
            "0571-8880-8880",
            "020-1234-5678",
            "+868613800138000",
            "--json",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let out: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(out["datVersion"], "2502");
    assert_eq!(out["online"], false);
    let results = out["results"].as_array().expect("results array");
    assert_eq!(results[0]["geo"]["province"], "北京");
    assert_eq!(results[0]["geo"]["carrier"], "移动");
    assert_eq!(results[0]["geo"]["areaCode"], "010");
    assert!(results[0].get("online").is_none());
    assert_eq!(results[1]["geo"]["virtual"], true);
    assert!(results[1]["verdict"]["label"]
        .as_str()
        .expect("label")
        .contains("普通手机号"));
    assert!(results[2].get("geo").is_none());
    assert_eq!(results[3]["yellow"]["organization"], "示例快递");
    assert_eq!(results[3]["verdict"]["label"], "快递/外卖（平台官方号）");
    assert_eq!(results[4]["geo"]["city"], "上海");
    assert_eq!(results[4]["geo"]["areaCode"], "021");
    assert_eq!(results[5]["verdict"]["label"], "机构（政府机构：示例政务）");
    assert_eq!(results[6]["number"], "02012345678");
    assert_eq!(results[6]["geo"]["city"], "广州");
    assert_eq!(results[6]["geo"]["areaCode"], "020");
    assert_eq!(results[7]["number"], "8613800138000");
    assert_eq!(results[7]["shape"], "unknown");
}

#[test]
fn offline_cli_prints_readable_report_and_rejects_bad_usage_without_http() {
    let cache = synthetic_cache();
    let report = run(cache.path(), &["95338"]);
    assert!(report.status.success());
    let stdout = String::from_utf8(report.stdout).expect("UTF-8 report");
    assert!(stdout.contains("phone.dat 2502 · 黄页 2 条 · 离线"));
    assert!(stdout.contains("95338  [service95]"));
    assert!(stdout.contains("⇒ 快递/外卖（平台官方号）"));

    assert_eq!(run(cache.path(), &[]).status.code(), Some(2));
    assert_eq!(run(cache.path(), &["--bogus"]).status.code(), Some(2));
    let help = Command::new(env!("CARGO_BIN_EXE_phone-check"))
        .arg("--help")
        .output()
        .expect("help");
    assert!(help.status.success());
}

fn read_request(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 2048];
    while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
        let count = stream.read(&mut buffer).expect("read request");
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8(bytes).expect("HTTP request text")
}

fn write_response(stream: &mut TcpStream, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream
        .write_all(response.as_bytes())
        .expect("mock response");
}

/// One loopback server supplies all three sources for one mobile --online call. No external
/// network is touched, and the Tencent path/Referer are asserted from the actual requests.
fn online_mock() -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener");
    let base = format!(
        "http://{}",
        listener.local_addr().expect("listener address")
    );
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().expect("mock connection");
            let request = read_request(&mut stream);
            let body = if request.starts_with("GET /core/sjg/moblie_phone_type?") {
                "cb({\"data\":0,\"reCode\":0});"
            } else if request.starts_with("GET /phonearea.php?") {
                "{\"code\":0,\"data\":{\"province\":\"北京\",\"city\":\"北京\",\"sp\":\"移动\"}}"
            } else if request.starts_with("GET /api/PhoneInfo?") {
                "{\"code\":0,\"data\":{\"Province\":\"北京\",\"City\":\"北京\",\"CardType\":\"移动\",\"Text\":\"\"}}"
            } else {
                panic!("unexpected mock request: {request}");
            };
            write_response(&mut stream, body);
            requests.push(request);
        }
        requests
    });
    (base, server)
}

#[test]
fn online_cli_uses_only_loopback_and_preserves_empty_tmini_label() {
    for json in [false, true] {
        let cache = synthetic_cache();
        let (base, server) = online_mock();
        let mut args = vec!["13800138000", "--online"];
        if json {
            args.push("--json");
        }
        let output = Command::new(env!("CARGO_BIN_EXE_phone-check"))
            .args(&args)
            .env("PHONE_CHECK_CACHE", cache.path())
            .env("PHONE_CHECK_ONLINE_BASE", &base)
            .env_remove("PHONE_CHECK_DAT_URL")
            .output()
            .expect("online CLI with loopback mock");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
        if json {
            let value: Value = serde_json::from_str(&stdout).expect("online JSON");
            assert_eq!(value["results"][0]["online"]["tmini"]["text"], "");
            assert_eq!(value["results"][0]["online"]["tencentCode"], 0);
        } else {
            assert!(stdout.contains("tmini: (无标签)"));
            assert!(stdout.contains("腾讯: 无标记"));
        }
        let requests = server.join().expect("loopback server");
        assert_eq!(requests.len(), 3);
        let tencent = requests
            .iter()
            .find(|request| request.starts_with("GET /core/sjg/moblie_phone_type?"))
            .expect("Tencent typo endpoint");
        assert!(tencent.contains("Referer: https://yun.m.qq.com/shouguan/audit/"));
    }
}
