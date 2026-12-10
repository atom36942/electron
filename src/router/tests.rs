use super::*;
use crate::router::input::Place;

// closed loop: each api.json entry names a registered function or packed statement, each named by exactly one entry
#[test]
fn every_function_of_electrons_is_the_work_of_one_entry() {
    let (names, statements) = (electron_names(), crate::core::statement_names());
    for (position, name) in names.iter().enumerate() {
        assert!(!names[..position].contains(name), "'{name}' is registered twice");
    }
    let written = crate::load::repo_routes();
    assert_eq!(written.len(), names.len() + statements.len());
    assert_eq!(crate::function::route::together(&written, &names, &[], &statements), Vec::<String>::new());
    // one taken out of either side is named
    assert_eq!(crate::function::route::together(&written, &names[1..], &[], &statements), ["'GET /': code 'index' is not a function of Electron's: router/mod.rs registers each by its name"]);
    assert_eq!(crate::function::route::together(&written[1..], &names, &[], &statements), ["Electron's function 'index' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"]);
    assert_eq!(crate::function::route::together(&written, &names, &[], &statements[1..]), ["'POST /my/message-send': sql 'my_message_send' is not a statement of Electron's: core.rs packs each by its name"]);
    let without: Vec<_> = crate::load::repo_routes().into_iter().filter(|written| written.route.key != "POST /my/message-send").collect();
    assert_eq!(crate::function::route::together(&without, &names, &[], &statements), ["Electron's statement 'my_message_send' is packed (core.rs) and no entry of its api.json names it: a statement is the work of one route"]);
}

// `{name}` in the key = path input; every other input is query or body
#[test]
fn every_path_name_is_declared() {
    for written in crate::load::repo_routes() {
        let route = &written.route;
        // `{*path}` takes the rest
        let named: Vec<&str> = route.key.split('/').filter_map(|part| part.strip_prefix('{')?.strip_suffix('}')).map(|name| name.trim_start_matches('*')).collect();
        let declared: Vec<&str> = route.input.taken.iter().filter(|taken| taken.place == Place::Path).map(|taken| taken.name.as_str()).collect();
        assert_eq!(named, declared, "{}", route.key);
        assert!(route.is_core, "{}", route.key);
    }
}

// user updates take the columns their access allows, typed by column: a new `users` column is a field once the entry names it, never before
#[test]
fn a_users_update_takes_the_columns_its_entry_allows() {
    use crate::function::access::{parse, Users, ADMIN_USER_UPDATE, MY_PROFILE_UPDATE};
    use crate::router::input::Kind;
    let text = crate::core::repo_schema().replace(r#"{"name":"parent_id","#, r#"{"name": "city", "datatype": "text"}, {"name": "tags", "datatype": "text[]"}, {"name":"parent_id","#);
    let schema = crate::postgres::schema::read(&text).expect("the schema with two more columns is accepted");
    let taken = |access: &crate::function::access::Access, route: &str| { let users = Users::new(access, &schema); if route == ADMIN_USER_UPDATE { users.admin_update } else { users.my_update } };
    let names = |access: &crate::function::access::Access, route: &str| taken(access, route).iter().map(|field| field.name.clone()).collect::<Vec<_>>();
    let shipped = parse(&crate::core::repo_access(), &schema).expect("Electron's access is accepted");
    assert_eq!(names(&shipped, MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
    assert_eq!(names(&shipped, ADMIN_USER_UPDATE), ["name", "email", "mobile", "parent_id"]);
    let mut whole: Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
    whole[ADMIN_USER_UPDATE] = serde_json::json!({"users": {"allowed_column": ["name", "city", "tags", "parent_id"]}});
    let access = parse(&whole.to_string(), &schema).expect("the changed access is accepted");
    let fields = taken(&access, ADMIN_USER_UPDATE);
    let kind = |name: &str| fields.iter().find(|field| field.name == name).map(|field| Kind::of(&field.datatype));
    assert!(kind("city") == Some(Kind::Text) && kind("tags") == Some(Kind::List) && fields.iter().all(|field| !field.is_required && field.place == Place::Body));
    assert!(kind("parent_id") == Some(Kind::Int) && kind("name") == Some(Kind::Text) && kind("email").is_none());
    // the row is named by `id`, never one of the columns
    for never in crate::constant::SYSTEM_COLUMN.iter().chain(&crate::constant::USERS_SYSTEM_COLUMN).chain(&crate::constant::USERS_OWN_ROUTE_COLUMN) {
        assert!(kind(never).is_none(), "{never}");
    }
    let admin = crate::load::repo_routes().into_iter().find(|written| written.route.key == ADMIN_USER_UPDATE).expect("the route has its entry");
    assert!(admin.route.input.is_open && admin.route.input.taken.iter().map(|taken| (taken.name.as_str(), taken.is_required)).collect::<Vec<_>>() == [("id", true)]);
    // the owner's fields are their own entry's, not what an admin was given
    assert_eq!(names(&access, MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
}

#[test]
fn a_permission_list_names_known_ids_each_once() {
    let checked = |permissions: Value| permissions_check(&permissions, &[12, 15]).map_err(|failure| failure.1);
    assert_eq!(checked(serde_json::json!([15, 12])), Ok(()));
    assert_eq!(checked(serde_json::json!([])), Ok(()));
    assert_eq!(checked(serde_json::json!([9])).unwrap_err(), "'permissions' has an unknown id: 9 (no route with is_permission true has it)");
    assert_eq!(checked(serde_json::json!([15, 15])).unwrap_err(), "'permissions' has 15 more than once");
}
