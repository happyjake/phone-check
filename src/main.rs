use phone_check::{
    default_cache_dir, ensure_cache, normalize, CheckResult, DEFAULT_ONLINE_TIMEOUT,
};
use serde::Serialize;
use std::collections::HashSet;
use std::env;
use std::path::PathBuf;

const HELP: &str = r#"phone-check <number>... [--online] [--json] [--refresh]
  归属地/运营商（离线 phone.dat）+ 黄页（metowolf/vCards）+ 众包标记（--online）→ 快递外卖 / 骚扰营销 / 机构
  --online    also query Tencent 手机管家, 360 and tmini (network)
  --json      machine-readable output
  --refresh   re-download phone.dat and the 黄页
Env: PHONE_CHECK_CACHE    cache dir, default ~/.cache/phone-check
      PHONE_CHECK_DAT_URL  another phone.dat to download, default pangongzi/phone on GitHub"#;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliOutput<'a> {
    dat_version: &'a str,
    yellow_count: usize,
    online: bool,
    results: &'a [CheckResult],
}

fn print_result(result: &CheckResult) {
    println!("\n{}  [{}]", result.number, shape_name(result));
    if let Some(geo) = &result.geo {
        println!(
            "  归属地: {} {}  {}{}  区号 {}  邮编 {}",
            geo.province,
            geo.city,
            geo.carrier,
            if geo.is_virtual {
                "（虚拟运营商）"
            } else {
                ""
            },
            geo.area_code,
            geo.zip
        );
    } else if let Some(area) = result.online.as_ref().and_then(|on| on.area360.as_ref()) {
        println!("  归属地(360): {} {} {}", area.province, area.city, area.sp);
    }
    if let Some(yellow) = &result.yellow {
        println!(
            "  黄页: {} / {}{}",
            yellow.category,
            yellow.organization,
            yellow
                .url
                .as_ref()
                .map(|url| format!(" {url}"))
                .unwrap_or_default()
        );
    }
    if let Some(online) = &result.online {
        if online.tencent_note.is_some() || online.tencent_text.is_some() {
            println!(
                "  腾讯: {}",
                [&online.tencent_note, &online.tencent_text]
                    .into_iter()
                    .filter_map(|value| value.as_deref())
                    .collect::<Vec<_>>()
                    .join(" / ")
            );
        }
        if let Some(tmini) = &online.tmini {
            println!(
                "  tmini: {}  {} {} {}",
                if tmini.text.is_empty() {
                    "(无标签)"
                } else {
                    &tmini.text
                },
                tmini.province.as_deref().unwrap_or_default(),
                tmini.city.as_deref().unwrap_or_default(),
                tmini.card_type.as_deref().unwrap_or_default()
            );
        }
    }
    println!("  ⇒ {}", result.verdict.label);
    for reason in &result.verdict.reasons {
        println!("     - {reason}");
    }
}

fn shape_name(result: &CheckResult) -> &'static str {
    match result.shape {
        phone_check::Shape::Mobile => "mobile",
        phone_check::Shape::Landline => "landline",
        phone_check::Shape::Service95 => "service95",
        phone_check::Shape::Service1010 => "service1010",
        phone_check::Shape::Service400 => "service400",
        phone_check::Shape::Short => "short",
        phone_check::Shape::Unknown => "unknown",
    }
}

fn run(args: &[String]) -> i32 {
    let flags: HashSet<&str> = args
        .iter()
        .filter(|arg| arg.starts_with("--"))
        .map(String::as_str)
        .collect();
    if flags.contains("--help") || args.iter().any(|arg| arg == "-h") {
        println!("{HELP}");
        return 0;
    }
    let numbers: Vec<&str> = args
        .iter()
        .filter(|arg| !arg.starts_with("--"))
        .map(String::as_str)
        .filter(|raw| !normalize(raw).is_empty())
        .collect();
    if numbers.is_empty()
        || flags
            .iter()
            .any(|flag| !matches!(*flag, "--online" | "--json" | "--refresh"))
    {
        eprintln!("{HELP}");
        return 2;
    }

    let cache_dir = env::var_os("PHONE_CHECK_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(default_cache_dir);
    let dat_url = env::var("PHONE_CHECK_DAT_URL").ok();
    let checker = match ensure_cache(&cache_dir, flags.contains("--refresh"), dat_url.as_deref()) {
        Ok(checker) => checker,
        Err(error) => {
            eprintln!("phone-check: {error}");
            return 1;
        }
    };
    let online = flags.contains("--online");
    let online_base = env::var("PHONE_CHECK_ONLINE_BASE").ok();
    let results: Vec<CheckResult> = numbers
        .iter()
        .map(|number| {
            if online {
                checker.lookup_online_with_base(
                    number,
                    DEFAULT_ONLINE_TIMEOUT,
                    online_base.as_deref(),
                )
            } else {
                checker.lookup(number)
            }
        })
        .collect();

    if flags.contains("--json") {
        let output = CliOutput {
            dat_version: checker.dat().version(),
            yellow_count: checker.yellow_count(),
            online,
            results: &results,
        };
        match serde_json::to_string_pretty(&output) {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("phone-check: JSON encoding failed: {error}");
                return 1;
            }
        }
    } else {
        println!(
            "phone.dat {} · 黄页 {} 条{}",
            checker.dat().version(),
            checker.yellow_count(),
            if online {
                " · 在线已查"
            } else {
                " · 离线（加 --online 查众包标记）"
            }
        );
        for result in &results {
            print_result(result);
        }
    }
    0
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    std::process::exit(run(&args));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_names_match_json_and_reference_cli() {
        let result = CheckResult {
            number: "100000".to_owned(),
            shape: phone_check::Shape::Short,
            geo: None,
            yellow: None,
            online: None,
            verdict: phone_check::Verdict {
                label: "短号/政务热线（非黄页）".to_owned(),
                reasons: Vec::new(),
            },
        };
        assert_eq!(shape_name(&result), "short");
    }
}
