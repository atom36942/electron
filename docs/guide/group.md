# group
`GET /<tier>/object-group/<table>` for dashboards and filter choices.

```
GET /my/object-group/task?group=status,type&sum=amount&filter=[["deactivated_at","is null"]]
```

answers `{"rows": [{"status": 1, "type": 2, "count": 4, "amount_sum": 90}], "is_more": false}`, largest group first.

| Key | Value |
|---|---|
| `group` | Required: 1 to 3 columns, not JSON. A list column groups by its values (`group=tags`: each tag in use, counted; an empty or null list is in no group). A `timestamptz` column written `created_at:hour`, `:day`, `:week` or `:month` groups by the step's start, in UTC whatever `server.timezone` says, a week from Monday (a `date` column: `day`, `week`, `month`, answered as a date); its key is the name as written (`"created_at:day": "2026-12-07T00:00:00+00:00"`) |
| `sum`, `avg`, `min`, `max` | One column each, adds `<column>_sum`, ...; `sum`, `avg` of a number column; none of a list, JSON, boolean or uuid column |
| `filter` | As for a read |
| `limit` | Groups: `limit.read_limit_default` (100), at most `limit.read_limit_max` (1000); `is_more` says some were left out |
| `owner` | `/my`, as for a read (`any` too) |

- No pages or `after`: narrow with `filter`. Reads every matching row; stopped after 5 seconds (504): on a large table set `cache` on the route (`electron guide cache`).
- At most 2 at once on a server; more wait up to 5 seconds, then 503 `<N> groups are running, ...`.
- The table must be reached by the route's `access` (by default its tier's read's: `electron guide access`).
- Refused, 400: a column named `count`, or a taken value named like a grouped column or the count; a key over 63 characters (Postgres would cut it).
