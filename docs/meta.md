# meta
Anything that is not a table, a route or access is a key here; a project never needs another file.

```json
{
  "label": {
    "task": {"status": {"1": "To do", "2": "Done"}},
    "users": {"role": {"2": "Member"}}
  },
  "country": ["India", "Japan"],
  "limit": {"title": 100}
}
```

- `label` (always written, `{}` for none): words for codes, by table and column. Codes are stored as numbers, never words, and pages never hard-code the words. The column must exist and be `smallint`, `integer` or `bigint`; it may be Electron's (`users.role`), but re-naming a code Electron names (`users.role` 1, `Admin`) stops the start.
- Every other key is the project's, any JSON (a dropdown list, a limit, a switch); Electron does not read it. 1 MB at most.
- `GET /info` answers anyone `version`, `signup_role`, `permission` (id and route of each permission route) and `meta` (labels laid on Electron's): a page reads `message.meta.label.task.status`. Nothing here touches the database.
- You decide: `meta.json` is public through `GET /info`: never a secret.
