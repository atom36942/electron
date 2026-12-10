# inputs
Same for every route. Each name gives its `datatype`; the rest only when the route does not say it:

```
"input": {"id": {"datatype": "bigint"}, "tags": {"datatype": "text[]"}, "note": {"datatype": "text", "is_required": true}, "mode": {"datatype": "text", "in": "query"}}
```

| Key | Left out | Written |
|---|---|---|
| `is_required` | Optional (a path value is always sent) | `true` only; `false`, or any on a path value, refused |
| `in` | From the route: a name in braces is the path; else a POST or PUT takes the body, a GET or DELETE the query string | `"query"` only, on a POST or PUT (a value in its query string); any other refused |

- A file is always the body (POST or PUT).
- `datatype`: a `schema.json` datatype or `file`. Names: lowercase letters, digits, `_`; never `caller` or `role`.
- A POST or PUT may mix query and body values; each is taken only where its place is. Without a file, POST/PUT read a JSON object; no body is `{}`. `null` in a JSON body counts as not sent.
- Values as JSON writes them, body and query alike: `5`, `1.50` (never `"5"` in a body), `true`/`false`, `["a","b"]`. `text` is taken as is; `date`, `timestamptz`, `uuid` are text that Postgres reads (400, its words).
- Lists (`text[]`, `integer[]`, `bigint[]`): a JSON list in body or query (`tags=["a","b"]`), of texts or whole numbers, no null. `jsonb`: JSON.
- File: one `file` input at most, POST/PUT. The body is the file's bytes, any content type; other values go in query or path. A statement gets `bytea` (`convert_from(:file, 'UTF8')`, `octet_length(:file)`), a function bytes (`call.file()`). up to `limit.route_file_mb_max` (10 MB unless set; `electron guide settings`), else 413; any other body 413 past its limit. Kept in memory only: the route stores it.
- Open body (code only): `"*": {"datatype": "jsonb"}` on a POST or PUT lets the JSON body hold other keys; `call.rest()` returns them as sent (nulls too) and the function checks them. Never beside a file. Electron uses it where keys are a table's columns (object create/update, the two `users` updates).

Refused, all named together, joined by `; `, 400: `'<name>' is required`, `'<name>' is not accepted` (not in `input`, or in the wrong place), `'<name>' is sent twice` (query), `'<name>' cannot be empty or only spaces` (text from body, path or query), `the body has a character that cannot be stored (\u0000)`, `the body must be a JSON object`; wrong kind `'<name>' must be a whole number` (or `text`, `a number`, `true or false`, `a list`, `JSON`); right kind, wrong datatype `'<name>' must be a whole number (smallint)`.
