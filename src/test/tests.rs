use super::*;

fn api() -> Api {
    crate::load::api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).expect("the empty project's api.json is accepted").0
}

const GOOD: &str = r#"{
      "user": {"ravi": {"role": 2, "permissions": ["GET /admin/user-read"]}, "asha": {"role": 3}},
      "test": {
        "write and read": [
          {"as": "ravi", "call": "PUT /my/profile-update", "body": {"name": "Ravi"}, "status": 200, "answer": {"status": 1}, "keep": {"ravi_id": "message.id"}},
          {"as": "asha", "call": "GET /admin/user-read", "query": {"filter": [["id", "=", "{ravi_id}"]]}, "status": 200}
        ],
        "health": [
          {"call": "GET /health", "status": 200}
        ]
      }
    }"#;

#[test]
fn a_good_file_is_read() {
    let tests = parse(GOOD, &api()).unwrap();
    assert_eq!((tests.user.len(), tests.user[0].role, tests.test.len(), tests.test[0].1.len()), (2, 2, 2, 2));
    assert_eq!((tests.user[0].permissions.len(), tests.user[1].permissions.len()), (1, 0));
    assert_eq!(tests.test[0].1[0].keep, vec![("ravi_id".to_string(), "message.id".to_string())]);
    let step = &tests.test[0].1[1];
    assert!(step.body.is_none() && step.answer.is_none() && step.keep.is_empty() && matches!(step.caller, Caller::User(_)));
    assert!(matches!(tests.test[1].1[0].caller, Caller::Nobody) && tests.test[1].1[0].query.is_empty());
    assert!(parse(r#"{"test": {"t": [{"call": "GET /health", "status": 200}]}}"#, &api()).is_ok());
}

// a chunk may end inside a character: the bytes are joined before they are read as text
#[test]
fn a_chunked_answer_is_joined_as_bytes() {
    assert_eq!(unchunked(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), b"hello world");
    assert_eq!(unchunked(b"1\r\n\xc3\r\n2\r\n\xa9!\r\n0\r\n\r\n"), "\u{e9}!".as_bytes());
    assert_eq!(unchunked(b"3\r\nab"), b"");
}

// every problem named up front, by test and step, before running
#[test]
fn a_bad_file_is_refused_with_every_problem() {
    let bad = r#"{"user": {"admin": {"role": 1, "permissions": ["GET /health"]}, "ravi": {"permissions": []}}, "test": {"t": [
            {"as": "nobody", "call": "GET /nothing", "query": {"a": null}, "body": {"x": 1}, "status": 1000, "keep": {"Bad": "message"}},
            {"as": null, "call": "GET /health", "query": {}, "status": 200, "answer": {"id": "{unkept}", "who": "{nobody.id}"}, "keep": {}, "more": 1}
        ]}, "extra": 1}"#;
    let problems = parse(bad, &api()).err().expect("refused");
    for problem in [
        "unknown key 'extra'",
        "user 'admin': a user is named in lowercase letters, digits and _, starting with a letter, 3 to 100 characters (a username), and is not 'admin' (the root user, named by \"as\": \"admin\")",
        "user 'admin': role must be a whole number from 2 to 32767",
        "user 'admin': permission \"GET /health\" is no route with is_permission true",
        "user 'ravi': missing key 'role'",
        "user 'ravi': 'permissions' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)",
        "'t': step 1: 'as' must be \"admin\" or a user of 'user' (left out: no token), got \"nobody\"",
        "'t': step 1: 'call' GET /nothing is no route of api.json (Electron's or the project's)",
        "'t': step 1: 'query' must be an object of values by name: a text, number or boolean as it is, a list or object as its JSON text (left out for none)",
        "'t': step 1: 'status' must be an HTTP status code (200)",
        "'t': step 1: 'keep' Bad: a name in lowercase letters, digits and _, to a path in the answer (\"message.id\", \"message.0.id\")",
        "'t': step 2: unknown key 'more'",
        "'t': step 2: 'as' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)",
        "'t': step 2: 'query' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)",
        "'t': step 2: 'keep' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)",
    ] {
        assert!(problems.contains(&problem.to_string()), "{problem} not in {problems:#?}");
    }
    assert_eq!(parse(r#"{"test": {"t": [{"call": "GET /health", "body": {"a": 1}, "status": 200, "answer": {"x": "{nope}", "y": "{nobody.id}", "z": "{admin.id}"}}]}}"#, &api()).err().expect("refused"), ["'t': step 1: 'body' is left out on a GET route (it reads no body)", "'t': step 1: {nobody.id} names no user of 'user' (nor \"admin\")", "'t': step 1: {nope} is used and no earlier step keeps 'nope'"]);
    assert_eq!(parse(r#"{"test": {"t": [{"as": "admin"}]}}"#, &api()).err().expect("refused"), ["'t': step 1: missing key 'call'", "'t': step 1: missing key 'status'"]);
    // a username's length, before the database is made
    assert_eq!(parse(r#"{"user": {"ab": {"role": 2}}, "test": {"t": [{"call": "GET /health", "status": 200}]}}"#, &api()).err().expect("refused"), ["user 'ab': a user is named in lowercase letters, digits and _, starting with a letter, 3 to 100 characters (a username), and is not 'admin' (the root user, named by \"as\": \"admin\")"]);
    assert!(parse(r#"{"user": {"a1": {"role": 2}, "a1": {"role": 3}}, "test": {}}"#, &api()).err().expect("refused")[0].contains("key 'a1' is written twice"));
    assert_eq!(parse(r#"{"user": {}, "test": {}}"#, &api()).err().expect("refused"), ["'user' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)", "test must be an object of tests by name, one at least"]);
}

// route braces match any value; the call's `{name}` stands for one
#[test]
fn a_call_is_matched_to_its_route() {
    assert!(is_route("GET /my/object-read/{table}", "GET", "/my/object-read/task"));
    assert!(is_route("PUT /task/{id}/close", "PUT", "/task/{task_id}/close"));
    assert!(!is_route("PUT /task/{id}/close", "PUT", "/task//close"));
    assert!(!is_route("GET /task/{id}", "POST", "/task/1"));
}

// kept value alone keeps its kind; inside text becomes text
#[test]
fn kept_values_fill_texts() {
    let kept = HashMap::from([("id".to_string(), json!(7)), ("name".to_string(), json!("a b"))]);
    assert_eq!(fill(&json!({"id": "{id}", "list": ["#{id}", "{name}"], "raw": "{x", "json": "{\"a\": 1}"}), &kept, false), json!({"id": 7, "list": ["#7", "a b"], "raw": "{x", "json": "{\"a\": 1}"}));
    assert_eq!(fill(&json!("PUT /task/{id}/{name}"), &kept, true), json!("PUT /task/7/a%20b"));
    assert_eq!(names(&json!({"a": ["{one}", "x{two}y"], "b": "{Three}", "c": "{ravi.id}", "d": "{a.b}"})), ["one", "two", "ravi.id"]);
    // a list or object in a query is sent as its JSON text, filled
    assert_eq!(plain(&fill(&json!([["id", "=", "{id}"]]), &kept, false)), r#"[["id","=",7]]"#);
}

// object keys as subset; lists same length, item by item
#[test]
fn an_answer_is_matched_as_written() {
    let got = json!({"status": 1, "message": [{"id": 1, "title": "a"}, {"id": 2, "title": "b"}]});
    assert_eq!(differs(&json!({"message": [{"id": 1}, {"title": "b"}]}), &got, "answer".to_string()), None);
    assert_eq!(differs(&json!({"message": [{"id": 1}]}), &got, "answer".to_string()), Some(("answer.message length".to_string(), json!(1), json!(2))));
    assert_eq!(differs(&json!({"message": [{"id": 1}, {"title": "c"}]}), &got, "answer".to_string()), Some(("answer.message.1.title".to_string(), json!("c"), json!("b"))));
    assert_eq!(differs(&json!({"nope": null}), &got, "answer".to_string()), Some(("answer.nope".to_string(), json!(null), json!("(missing)"))));
}

#[test]
fn the_tests_database_is_named_beside_the_one_of_env() {
    let (url, name, maintenance) = throwaway("postgresql://user:secret@localhost:5432/shop?sslmode=disable").unwrap();
    assert!(name.starts_with("electron_test_shop_") && name.len() == "electron_test_shop_".len() + 16, "{name}");
    assert_eq!(url, format!("postgresql://user:secret@localhost:5432/{name}?sslmode=disable"));
    assert_eq!(maintenance, "postgresql://user:secret@localhost:5432/postgres?sslmode=disable");
    assert!(throwaway(&format!("postgres://localhost/{}", "a".repeat(80))).unwrap().1.len() <= POSTGRES_NAME_LENGTH_MAX);
    assert!(throwaway("postgres://localhost").is_err() && throwaway("postgres://localhost/").is_err());
    // a database named again by a parameter, plainly or encoded, would be the one connected to: refused
    for url in ["postgres://localhost/shop?dbname=shop", "postgres://localhost/shop?sslmode=disable&%64bname=shop"] {
        assert_eq!(throwaway(url).err().unwrap(), "'config_postgres_url' names its database again in a parameter (dbname): name it only in the path, so the tests' own is made beside it (see 'electron guide test')", "{url}");
    }
}

// local server only: databases are made and dropped there
#[test]
fn only_a_local_server_is_tested_on() {
    for url in ["postgres://localhost/shop", "postgresql://u:p@127.0.0.1:5432/shop?sslmode=disable", "postgres://u@[::1]:5432/shop", "postgres://%2Ftmp/shop", "postgres:///shop", "postgres://u@/shop?host=/var/run/postgresql", "postgres://localhost,127.0.0.1:5433/shop"] {
        assert_eq!(local(url), Ok(()), "{url}");
    }
    for (url, host) in [("postgres://u:p@db.example.com:5432/shop?sslmode=require", "db.example.com"), ("postgres://10.0.0.5/shop", "10.0.0.5"), ("postgres://localhost,db.example.com/shop", "db.example.com"), ("postgres://localhost/shop?host=db.example.com", "db.example.com"), ("postgres://[2001:db8::1]/shop", "2001:db8::1"), ("postgres://localhost/shop?hostaddr=10.1.2.3", "10.1.2.3"), ("postgres://local%68ost.example.com/shop", "localhost.example.com"), ("postgres://localhost/shop?h%6Fst=db.example.com", "db.example.com"), ("postgres://localhost/shop?host=localhost&hostaddr=10.1.2.3", "10.1.2.3")] {
        assert_eq!(local(url), Err(format!("'config_postgres_url' names the host '{host}': electron test makes and drops databases on its server, so it runs only on a local Postgres (localhost, 127.0.0.1, ::1, or a unix socket), never a hosted one: point .env at a local server (see 'electron guide test')")), "{url}");
    }
    assert!(local("host=localhost password=secret dbname=shop").unwrap_err().starts_with("'config_postgres_url' is no URL whose host can be read: "));
}
