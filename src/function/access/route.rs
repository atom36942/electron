// The route table: one fact per route of Electron's that takes `access` (`ROUTE`), the copies a project registers, and what
// each route is (read, write, paged, ...), asked by the checks in `access.rs`, its siblings and the router.

use crate::constant::USERS_ACTIVE_ONLY;
use crate::function::object::{Import, Switch};
use super::Access;

pub const MY_PROFILE: &str = "GET /my/profile";
pub const MY_PROFILE_UPDATE: &str = "PUT /my/profile-update";
pub const ADMIN_USER_READ: &str = "GET /admin/user-read";
pub const PUBLIC_USER_READ: &str = "GET /public/user-read";
pub const PRIVATE_USER_READ: &str = "GET /private/user-read";
pub const ADMIN_USER_UPDATE: &str = "PUT /admin/user-update";
pub const SIGNUP: &str = "POST /signup";

pub const PUBLIC_OBJECT_READ: &str = "GET /public/object-read/{table}";
pub const PRIVATE_OBJECT_READ: &str = "GET /private/object-read/{table}";
pub const MY_OBJECT_READ: &str = "GET /my/object-read/{table}";
pub const ADMIN_OBJECT_READ: &str = "GET /admin/object-read/{table}";
pub const PUBLIC_OBJECT_GROUP: &str = "GET /public/object-group/{table}";
pub const PRIVATE_OBJECT_GROUP: &str = "GET /private/object-group/{table}";
pub const MY_OBJECT_GROUP: &str = "GET /my/object-group/{table}";
pub const ADMIN_OBJECT_GROUP: &str = "GET /admin/object-group/{table}";
pub const PUBLIC_OBJECT_EXPORT: &str = "GET /public/object-export/{table}";
pub const PRIVATE_OBJECT_EXPORT: &str = "GET /private/object-export/{table}";
pub const MY_OBJECT_EXPORT: &str = "GET /my/object-export/{table}";
pub const ADMIN_OBJECT_EXPORT: &str = "GET /admin/object-export/{table}";
pub const PUBLIC_OBJECT_CREATE: &str = "POST /public/object-create/{table}";
pub const MY_OBJECT_CREATE: &str = "POST /my/object-create/{table}";
pub const ADMIN_OBJECT_CREATE: &str = "POST /admin/object-create/{table}";
pub const MY_OBJECT_UPDATE: &str = "PUT /my/object-update/{table}";
pub const ADMIN_OBJECT_UPDATE: &str = "PUT /admin/object-update/{table}";
pub const MY_OBJECT_DELETE: &str = "DELETE /my/object-delete/{table}";
pub const MY_OBJECT_IMPORT_CREATE: &str = "POST /my/object-import-create/{table}";
pub const ADMIN_OBJECT_IMPORT_CREATE: &str = "POST /admin/object-import-create/{table}";
pub const ADMIN_OBJECT_IMPORT_UPDATE: &str = "PUT /admin/object-import-update/{table}";
pub const ADMIN_OBJECT_IMPORT_DELETE: &str = "POST /admin/object-import-delete/{table}";
pub const ADMIN_OBJECT_DELETE: &str = "DELETE /admin/object-delete/{table}";
pub const MY_OBJECT_DEACTIVATE: &str = "PUT /my/object-deactivate/{table}";
pub const MY_OBJECT_ACTIVATE: &str = "PUT /my/object-activate/{table}";
pub const ADMIN_OBJECT_DEACTIVATE: &str = "PUT /admin/object-deactivate/{table}";
pub const ADMIN_OBJECT_ACTIVATE: &str = "PUT /admin/object-activate/{table}";

#[derive(Clone, Copy, PartialEq)]
pub enum Tier {
    Public,
    Private,
    My,
    Admin,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Work {
    UserRead,
    Profile,
    ProfileUpdate,
    UserUpdate,
    // the new user's own row: profile columns beside the login fields, none unless `users` is written
    Signup,
    ObjectRead,
    Group,
    Export,
    Create,
    Update,
    Switch(Switch),
    Delete,
    Import(Import),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Write {
    Create,
    // update: key + columns; import: file whose first line names the key
    Keyed,
    // named by key alone (delete, switch): takes no column
    Named,
}

// Single source for route functions (`router/mod.rs`), `openapi.rs` and the checks below.
#[derive(Clone, Copy)]
pub struct Route {
    pub key: &'static str,
    pub tier: Tier,
    pub work: Work,
    // every table but `users` names `owner_column`
    pub is_owned: bool,
    // `users` names `allowed_column`: reads showing a user to others (/public, /private user reads; object reads of /public, /private, /my via relation), signup and the two user-changing routes.
    // /my/profile and admin reads name `blocked_column`
    pub is_users_allowed: bool,
    // `users` must be listed; elsewhere it's only a relation. Public user read ships off (no table)
    pub is_users_required: bool,
}

pub const ROUTE: [Route; 34] = [
    Route { key: SIGNUP, tier: Tier::Public, work: Work::Signup, is_owned: false, is_users_allowed: true, is_users_required: false },
    Route { key: PUBLIC_USER_READ, tier: Tier::Public, work: Work::UserRead, is_owned: false, is_users_allowed: true, is_users_required: false },
    Route { key: PUBLIC_OBJECT_READ, tier: Tier::Public, work: Work::ObjectRead, is_owned: false, is_users_allowed: true, is_users_required: false },
    Route { key: PUBLIC_OBJECT_GROUP, tier: Tier::Public, work: Work::Group, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PUBLIC_OBJECT_EXPORT, tier: Tier::Public, work: Work::Export, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PUBLIC_OBJECT_CREATE, tier: Tier::Public, work: Work::Create, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PRIVATE_USER_READ, tier: Tier::Private, work: Work::UserRead, is_owned: false, is_users_allowed: true, is_users_required: true },
    Route { key: PRIVATE_OBJECT_READ, tier: Tier::Private, work: Work::ObjectRead, is_owned: false, is_users_allowed: true, is_users_required: false },
    Route { key: PRIVATE_OBJECT_GROUP, tier: Tier::Private, work: Work::Group, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PRIVATE_OBJECT_EXPORT, tier: Tier::Private, work: Work::Export, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: MY_PROFILE, tier: Tier::My, work: Work::Profile, is_owned: false, is_users_allowed: false, is_users_required: true },
    Route { key: MY_PROFILE_UPDATE, tier: Tier::My, work: Work::ProfileUpdate, is_owned: false, is_users_allowed: true, is_users_required: true },
    Route { key: MY_OBJECT_READ, tier: Tier::My, work: Work::ObjectRead, is_owned: true, is_users_allowed: true, is_users_required: false },
    Route { key: MY_OBJECT_GROUP, tier: Tier::My, work: Work::Group, is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_EXPORT, tier: Tier::My, work: Work::Export, is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_CREATE, tier: Tier::My, work: Work::Create, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_UPDATE, tier: Tier::My, work: Work::Update, is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_DEACTIVATE, tier: Tier::My, work: Work::Switch(Switch::Off), is_owned: true, is_users_allowed: false, is_users_required: false },
    // only rows the caller deactivated (`deactivated_by_id`)
    Route { key: MY_OBJECT_ACTIVATE, tier: Tier::My, work: Work::Switch(Switch::On), is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_DELETE, tier: Tier::My, work: Work::Delete, is_owned: true, is_users_allowed: false, is_users_required: false },
    // rows the caller creates, as the create
    Route { key: MY_OBJECT_IMPORT_CREATE, tier: Tier::My, work: Work::Import(Import::Create), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_USER_READ, tier: Tier::Admin, work: Work::UserRead, is_owned: false, is_users_allowed: false, is_users_required: true },
    Route { key: ADMIN_USER_UPDATE, tier: Tier::Admin, work: Work::UserUpdate, is_owned: false, is_users_allowed: true, is_users_required: true },
    Route { key: ADMIN_OBJECT_READ, tier: Tier::Admin, work: Work::ObjectRead, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_GROUP, tier: Tier::Admin, work: Work::Group, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_EXPORT, tier: Tier::Admin, work: Work::Export, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_CREATE, tier: Tier::Admin, work: Work::Create, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_UPDATE, tier: Tier::Admin, work: Work::Update, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_DEACTIVATE, tier: Tier::Admin, work: Work::Switch(Switch::Off), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_ACTIVATE, tier: Tier::Admin, work: Work::Switch(Switch::On), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_DELETE, tier: Tier::Admin, work: Work::Delete, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_IMPORT_CREATE, tier: Tier::Admin, work: Work::Import(Import::Create), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_IMPORT_UPDATE, tier: Tier::Admin, work: Work::Import(Import::Update), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_IMPORT_DELETE, tier: Tier::Admin, work: Work::Import(Import::Delete), is_owned: false, is_users_allowed: false, is_users_required: false },
];

// A project's copy of one of Electron's object routes or user reads (`core` in its entry, `load::api_read`): its own key, the
// copied route's tier and work, and only the access written (no default reach, nothing followed). Registered as api.json is
// read, so every lookup by key finds it; each kept for the process (a start registers a few, once). By key: the route and the
// key copied.
static COPY: std::sync::RwLock<Vec<(&'static Route, &'static str)>> = std::sync::RwLock::new(Vec::new());

// the routes a copy may take: object routes and user reads (staff listing colleagues); never the own row or a change of a user
fn is_copyable(route: &Route) -> bool {
    !route.is_users_only()
}

// `key` behaving as Electron's `core`; an existing copy of the key is replaced (a reading of api.json again, as tests do)
pub fn copy_add(key: &str, core: &str) -> Result<(), String> {
    let Some(copied) = ROUTE.iter().find(|route| route.key == core).filter(|route| is_copyable(route)) else {
        let copyable: Vec<&str> = ROUTE.iter().filter(|route| is_copyable(route)).map(|route| route.key).collect();
        return Err(format!("'{key}': core '{core}' is not one of Electron's object routes or user reads, which a copy takes: {}", copyable.join(", ")));
    };
    let mut copies = COPY.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    copies.retain(|(route, _)| route.key != key);
    let route: &'static Route = Box::leak(Box::new(Route { key: Box::leak(key.to_string().into_boxed_str()), ..*copied }));
    copies.push((route, copied.key));
    Ok(())
}

pub fn route(key: &str) -> Option<&'static Route> {
    ROUTE.iter().find(|route| route.key == key).or_else(|| COPY.read().unwrap_or_else(std::sync::PoisonError::into_inner).iter().find(|(route, _)| route.key == key).map(|(route, _)| *route))
}

// the key of Electron's route a copy behaves as; None for any other route
pub fn core_of(key: &str) -> Option<&'static str> {
    COPY.read().unwrap_or_else(std::sync::PoisonError::into_inner).iter().find(|(route, _)| route.key == key).map(|(_, core)| *core)
}

// Electron's routes, then the copies `access` holds: every route whose tables are read and checked
pub fn routes(access: &Access) -> Vec<&'static Route> {
    ROUTE.iter().chain(access.keys().filter(|key| core_of(key).is_some()).filter_map(|key| route(key))).collect()
}

impl Route {
    // read: blocked column not answered; write: refused
    pub(super) fn is_read(&self) -> bool {
        matches!(self.work, Work::UserRead | Work::Profile | Work::ObjectRead | Work::Group | Work::Export)
    }

    pub(super) fn is_users_only(&self) -> bool {
        matches!(self.work, Work::Profile | Work::ProfileUpdate | Work::UserUpdate | Work::Signup)
    }

    // never `users` or the log (Electron writes those); None: writes no object
    pub fn write(&self) -> Option<Write> {
        match self.work {
            Work::Create | Work::Import(Import::Create) => Some(Write::Create),
            Work::Update | Work::Import(Import::Update | Import::Delete) => Some(Write::Keyed),
            Work::Switch(_) | Work::Delete => Some(Write::Named),
            _ => None,
        }
    }

    // needs one key column, not update disabled; a switch counts as an update
    pub(super) fn is_update(&self) -> bool {
        matches!(self.work, Work::Update | Work::Switch(_) | Work::Import(Import::Update))
    }

    // needs one key column, not delete disabled, no blocked column
    pub(super) fn is_delete(&self) -> bool {
        matches!(self.work, Work::Delete | Work::Import(Import::Delete))
    }

    // no relations; never `users` (only a relation could bring it)
    pub(super) fn is_export(&self) -> bool {
        matches!(self.work, Work::Group | Work::Export)
    }

    // an /admin route reaching tables by `{table}`: every table of the project's own unless closed; a copy only what it writes
    pub(super) fn is_admin_object(&self) -> bool {
        self.tier == Tier::Admin && !matches!(self.work, Work::UserRead | Work::UserUpdate) && !self.is_copy()
    }

    // a project's copy of one of Electron's routes (`copy_add`)
    pub fn is_copy(&self) -> bool {
        core_of(self.key).is_some()
    }

    // a /my write a sent parent column is checked on (`parent_owner`): create, update, import-create
    pub(super) fn is_parent_owned(&self) -> bool {
        self.tier == Tier::My && matches!(self.work, Work::Create | Work::Update | Work::Import(Import::Create))
    }

    // `where` reaches the rows it reads or names by key; never a create (no row to filter yet) or a users route
    pub(super) fn is_fixed(&self) -> bool {
        matches!(self.work, Work::UserRead | Work::ObjectRead | Work::Group | Work::Export | Work::Update | Work::Switch(_) | Work::Delete | Work::Import(Import::Update | Import::Delete))
    }

    // reads in pages (an export in the same order), ended by the primary key
    pub(super) fn is_paged(&self) -> bool {
        matches!(self.work, Work::UserRead | Work::ObjectRead | Work::Export)
    }

    pub fn is_engine_read(&self) -> bool {
        matches!(self.work, Work::UserRead | Work::ObjectRead | Work::Group | Work::Export)
    }

    // only an admin sees deactivated users
    pub(super) fn users_only(&self) -> Option<&'static str> {
        (matches!(self.work, Work::UserRead | Work::ObjectRead) && self.tier != Tier::Admin).then_some(USERS_ACTIVE_ONLY)
    }

    // a write answers the row as its tier's object read
    pub fn read_route(&self) -> &'static str {
        ROUTE.iter().find(|route| route.tier == self.tier && route.work == Work::ObjectRead).map_or("", |route| route.key)
    }
}
