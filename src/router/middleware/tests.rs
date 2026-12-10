use super::*;

// every read the user check runs beside is one of Electron's routes, a GET answered without a file
#[test]
fn the_check_runs_beside_reads_only() {
    let api: serde_json::Map<String, serde_json::Value> = serde_json::from_str(include_str!("../../../api.json")).unwrap();
    for code in USER_CHECK_ALONGSIDE_CODE {
        let key = api.iter().find(|(_, entry)| entry["code"] == code).map(|(key, _)| key).unwrap_or_else(|| panic!("{code}: no route"));
        assert!(key.starts_with("GET ") && !key.contains("export"), "{key}");
    }
}

// a body past the cap (axum's plain 413) names the route's max; a 413 a route raised keeps its words (before, replaced)
#[test]
fn a_routes_own_413_keeps_its_words() {
    let words = |response: Response| response.extensions().get::<FailureMessage>().map(|message| message.0.clone());
    let plain = (StatusCode::PAYLOAD_TOO_LARGE, "length limit exceeded").into_response();
    assert_eq!(words(too_large(plain, 2048)), Some("the body is larger than 2048 bytes".to_string()));
    let own = Failure::new(StatusCode::PAYLOAD_TOO_LARGE, "photo over 5 MB").into_response();
    assert_eq!(words(too_large(own, 2048)), Some("photo over 5 MB".to_string()));
}

#[test]
fn an_ipv6_caller_is_counted_by_its_network() {
    let of = |text: &str| network(text.parse().unwrap()).to_string();
    assert_eq!((of("2001:db8:1:2:aaaa:bbbb:cccc:dddd"), of("2001:db8:1:2::1"), of("2001:db8:1:3::1"), of("203.0.113.9")), ("2001:db8:1:2::".to_string(), "2001:db8:1:2::".to_string(), "2001:db8:1:3::".to_string(), "203.0.113.9".to_string()));
}

// the routes topic has a row for every key an entry may hold
#[test]
fn every_key_is_in_the_guides_table() {
    let guide = include_str!("../../../docs/guide/routes.md");
    for key in ENTRY_KEY {
        assert!(guide.contains(&format!("| `{key}` |")), "no row for `{key}` in docs/guide/routes.md");
    }
}

// a key left out means nothing; an unknown one is refused, naming every key (`ENTRY_KEY` but `access`, split out before)
#[test]
fn a_key_left_out_means_nothing() {
    let entry = serde_json::from_str::<Entry>(r#"{"id": 1, "code": "a"}"#).unwrap();
    assert!(!entry.is_public && !entry.is_off && !entry.is_unlogged && !entry.is_permission && !entry.is_one_row && entry.role.is_none() && entry.cache.is_none() && entry.body_mb.is_none() && entry.check_sql.is_none() && entry.core.is_none() && entry.input.is_empty());
    let unknown = serde_json::from_str::<Entry>(r#"{"id": 1, "timeout": 5}"#).unwrap_err().to_string();
    let named: Vec<&str> = unknown.split("expected one of ").nth(1).unwrap().split(", ").map(|name| name.trim_matches(|letter: char| letter == '`' || !letter.is_ascii() || letter.is_whitespace()).split('`').next().unwrap()).collect();
    assert_eq!(named, ENTRY_KEY[..ENTRY_KEY.len() - 1], "{unknown}");
    assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "user_check_mode": "memory"}"#).unwrap_err().to_string().contains("unknown variant `memory`"));
    assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "cache": {"ttl_sec": 60}}"#).unwrap_err().to_string().contains("missing field `is_per_user`"));
    assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "rate_limit": {"limit": 5}}"#).unwrap_err().to_string().contains("missing field `window_sec`"));
}

#[test]
fn the_caller_is_the_proxy_header_only_behind_a_proxy() {
    let connecting = IpAddr::from([10, 0, 0, 9]);
    let with = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(PROXY_ADDRESS_HEADER, value.parse().unwrap());
        headers
    };
    let from = |is_behind_proxy, headers: &HeaderMap| super::caller(is_behind_proxy, connecting, headers);
    // direct: header ignored
    assert_eq!(from(false, &with("1.2.3.4")), connecting);
    // behind a proxy: last entry, with or without port; earlier claims untrusted
    assert_eq!(from(true, &with("1.2.3.4")), IpAddr::from([1, 2, 3, 4]));
    assert_eq!(from(true, &with("9.9.9.9, 1.2.3.4:5678")), IpAddr::from([1, 2, 3, 4]));
    assert_eq!(from(true, &with("2001:db8::1")), "2001:db8::1".parse::<IpAddr>().unwrap());
    // a second line, as a proxy adds its own: its last entry, never the caller's line
    let mut two = with("1.2.3.4");
    two.append(PROXY_ADDRESS_HEADER, "5.6.7.8".parse().unwrap());
    assert_eq!(from(true, &two), IpAddr::from([5, 6, 7, 8]));
    // no header or not an address: the connecting address
    assert_eq!(from(true, &HeaderMap::new()), connecting);
    assert_eq!(from(true, &with("unknown")), connecting);
}

#[tokio::test]
async fn a_route_that_crashes_answers_500() {
    let answered = caught(async { StatusCode::OK.into_response() }).await;
    assert_eq!(answered.status(), StatusCode::OK);
    let crashed = caught(async { panic!("a crash inside a route") }).await;
    assert_eq!(crashed.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

// Cache keeps body and type only: a download (file name header), compressed, or failed answer is not kept.
#[test]
fn a_download_is_never_kept_by_the_cache() {
    let plain = ([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], "id\n1\n").into_response();
    assert!(is_kept(&plain));
    let download = ([(header::CONTENT_TYPE, "text/csv; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"test.csv\"")], "id\n1\n").into_response();
    assert!(!is_kept(&download));
    assert!(!is_kept(&([(header::CONTENT_ENCODING, "gzip")], "x").into_response()));
    assert!(!is_kept(&StatusCode::NOT_FOUND.into_response()));
}

#[test]
fn the_routes_that_ask_for_a_permission_are_listed_by_id() {
    let entry = |id: i16, is_permission: bool| format!(r#""GET /{id}": {{"id": {id}, "is_permission": {is_permission}, "user_check_mode": "postgres", "code": "a"}}"#);
    let api: Api = serde_json::from_str(&format!("{{{}}}", [entry(30, true), entry(4, false), entry(12, true)].join(", "))).unwrap();
    assert_eq!(permission_ids(&api), [12, 30]);
}
