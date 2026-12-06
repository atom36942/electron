# inputs
Same for every route. Each name gives datatype, whether required, and where sent, always all three:

```
"input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}, "tags": {"datatype": "text[]", "is_required": false, "in": "query"}, "note": {"datatype": "text", "is_required": true, "in": "body"}}
```

| `in` | Sent | Rule |
|---|---|---|
| `"path"` | In the path | Exactly the names in braces, each once, `is_required: true` |
| `"query"` | Query string | Any route |
| `"body"` | JSON body; a `file` is the whole body | POST or PUT only |

- `datatype`: a `schema.json` datatype or `file`. Names: lowercase letters, digits, `_`; never `caller` or `role`.
- A POST or PUT may mix query and body values; each is taken only where its `in` says. Without a file, POST/PUT read a JSON object; no body is `{}`. `null` in a JSON body counts as not sent.
- Values as JSON writes them, body and query alike: `5`, `1.50` (never `"5"` in a body), `true`/`false`, `["a","b"]`. `text` is taken as is; `date`, `timestamptz`, `uuid` are text that Postgres reads (400, its words).
- Lists (`text[]`, `integer[]`, `bigint[]`): a JSON list in body or query (`tags=["a","b"]`), of texts or whole numbers, no null. `jsonb`: JSON.
- File: one `file` input at most, `"in": "body"`, POST/PUT. The body is the file's bytes, any content type; other values go in query or path. A statement gets `bytea` (`convert_from(:file, 'UTF8')`, `octet_length(:file)`), a function bytes (`call.file()`). 10 MB at most (`constant_route_file_mb_max`), else 413; any other body 413 past its limit. Kept in memory only: the route stores it.
- Open body (code only): `"*": {"datatype": "jsonb", "is_required": false, "in": "body"}` lets the JSON body hold other keys; `call.rest()` returns them as sent (nulls too) and the function checks them. Never beside a file. Electron uses it where keys are a table's columns (object create/update, the two `users` updates).

Refused, all named together, joined by `; `, 400: `'<name>' is required`, `'<name>' is not accepted` (not in `input`, or in the wrong place), `'<name>' is sent twice` (query), `'<name>' cannot be empty or only spaces` (text in a JSON body), `the body has a character that cannot be stored (\u0000)`, `the body must be a JSON object`; wrong kind `'<name>' must be a whole number` (or `text`, `a number`, `true or false`, `a list`, `JSON`); right kind, wrong datatype `'<name>' must be a whole number (smallint)`.
