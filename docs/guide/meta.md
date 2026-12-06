# meta
Anything that is not a table, a route or access is a key here; a project never needs another file.

```json
{
  "label": {
    "task": {"status": {"1": "To do", "2": "Done"}},
    "users": {"role": {"2": "Member"}}
  },
  "country": ["India", "Japan"],
  "title_length_max": 100
}
```

- `label` (always written, `{}` for none): words for codes, by table and column. Codes are stored as numbers, never words, and pages never hard-code the words. The column must exist and be `smallint`, `integer` or `bigint`; it may be Electron's (`users.role`), but re-naming a code Electron names (`users.role` 1, `Admin`) stops the start.
- Every other key is the project's own setting, any JSON (a dropdown list, a limit, a switch): add it here, never in a new file. Electron does not read it. 1 MB at most. A secret goes in `.env` as `app_<name>` instead (`electron guide code`).
- `GET /info` answers anyone `version`, `signup_role`, `limit` (what a page checks before a call, the values this server holds: `password_length_min` 8, `password_length_max` 200, `read_limit_default` 100, `read_limit_max` 1000, `export_row_max` 1000000, `request_body_bytes_max`, `import_row_max` 100000, `import_body_bytes_max`, `route_file_bytes_max`; a `constant_` setting in `.env` shows here), `permission` (id and route of each permission route) and `meta` (labels laid on Electron's): a page reads `message.meta.label.task.status`, a key of its own as `message.meta.<key>`. Nothing here touches the database.
- You decide: `meta.json` is public through `GET /info`: never a secret.
