// Routes in code: for work one statement can't do (here: a setting, an uploaded file; really: another system).
// The middleware already checked the request against `api.json`; which rows the caller may see or change is each statement's job.

use electron::serde_json::json;
use electron::{Answer, Call, Failure, StatusCode};

// File read whole, rows in one transaction.
const IMPORT_LINES_MAX: usize = 1000;
// Per call.
const DETAIL_KEYS_MAX: usize = 20;

// Always present: these entries have `is_token: true`.
fn caller(call: &Call) -> Result<i64, Failure> {
    call.user().map(|user| user.id).ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token missing"))
}

// POST /note: a note of the caller's, `source` from the project setting.
pub async fn create(call: Call) -> Result<Answer, Failure> {
    let (owner, title) = (caller(&call)?, call.text("title").unwrap_or_default());
    let postgres = call.postgres().await?;
    let row = postgres
        .query_one("INSERT INTO example_note (created_by_id, title, source) VALUES ($1, $2, $3) RETURNING id", &[&owner, &title, &call.setting("app_note_source")])
        .await
        .map_err(Failure::postgres)?;
    Ok(Answer::json(json!({"id": row.get::<_, i64>(0), "title": title, "source": call.setting("app_note_source")})))
}

// POST /note/import: text file, one note per line, all or none; `prefix` before each.
// A duplicate is refused by the statement (`electron_refuse`: its own status and words), which `Failure::postgres` answers as an SQL route would.
pub async fn import(call: Call) -> Result<Answer, Failure> {
    let owner = caller(&call)?;
    let text = std::str::from_utf8(call.file().unwrap_or_default()).map_err(|_| Failure::new(StatusCode::BAD_REQUEST, "the file must be text (UTF-8)"))?;
    let titles: Vec<String> = text.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| format!("{}{line}", call.text("prefix").unwrap_or_default())).collect();
    if titles.is_empty() || titles.len() > IMPORT_LINES_MAX {
        return Err(Failure::new(StatusCode::BAD_REQUEST, format!("the file holds {} notes: 1 to {IMPORT_LINES_MAX} are taken", titles.len())));
    }
    let mut postgres = call.postgres().await?;
    let transaction = postgres.transaction().await.map_err(Failure::postgres)?;
    for title in &titles {
        transaction.execute(IMPORT, &[&owner, title, &call.setting("app_note_source")]).await.map_err(Failure::postgres)?;
    }
    transaction.commit().await.map_err(Failure::postgres)?;
    Ok(Answer::json(json!({"created": titles.len()})))
}

const IMPORT: &str = "INSERT INTO example_note (created_by_id, title, source) SELECT $1, $2, $3 \
    WHERE (SELECT CASE WHEN EXISTS (SELECT 1 FROM example_note WHERE created_by_id = $1 AND title = $2) THEN electron_refuse(409, 'a note of the file is already there: ' || $2) ELSE true END)";

// PUT /note/{id}/detail: any keys kept with the caller's note. Input has `*`: extra keys come via `rest()` as sent, checked here.
// `is_merged=true` (query) merges; otherwise replaces.
pub async fn detail(call: Call) -> Result<Answer, Failure> {
    let (owner, id, is_merged) = (caller(&call)?, call.int("id").unwrap_or_default(), call.flag("is_merged").unwrap_or(false));
    if call.rest().is_empty() || call.rest().len() > DETAIL_KEYS_MAX {
        return Err(Failure::new(StatusCode::BAD_REQUEST, format!("send 1 to {DETAIL_KEYS_MAX} keys to keep with the note")));
    }
    let given = electron::serde_json::Value::Object(call.rest().clone()).to_string();
    let row = call
        .postgres()
        .await?
        .query_opt("UPDATE example_note SET detail = CASE WHEN $4 THEN coalesce(detail, '{}'::jsonb) || $3::text::jsonb ELSE $3::text::jsonb END WHERE id = $1 AND created_by_id = $2 RETURNING detail::text", &[&id, &owner, &given, &is_merged])
        .await
        .map_err(Failure::postgres)?;
    let Some(row) = row else { return Err(Failure::new(StatusCode::NOT_FOUND, "not found")) };
    let detail: electron::serde_json::Value = electron::serde_json::from_str(row.get::<_, &str>(0)).unwrap_or_default();
    Ok(Answer::json(json!({"id": id, "detail": detail})))
}

// GET /note/download: the caller's notes as a text file, one per line.
pub async fn download(call: Call) -> Result<Answer, Failure> {
    let owner = caller(&call)?;
    let rows = call.postgres().await?.query("SELECT title FROM example_note WHERE created_by_id = $1 ORDER BY id LIMIT $2", &[&owner, &(IMPORT_LINES_MAX as i64)]).await.map_err(Failure::postgres)?;
    let text: String = rows.iter().map(|row| format!("{}\n", row.get::<_, String>(0))).collect();
    Ok(Answer::file(text, "text/plain; charset=utf-8", Some("note.txt")))
}
