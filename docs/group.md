# group
`GET /<tier>/object-group/<table>` for dashboards and filter choices.

```
GET /my/object-group/task?group=status,type&sum=amount&filter=[["deactivated_at","is null"]]
```

answers `{"rows": [{"status": 1, "type": 2, "count": 4, "amount_sum": 90}], "is_more": false}`, largest group first.

| Key | Value |
|---|---|
| `group` | Required: 1 to 3 columns, not JSON. A list column groups by its values (`group=tags`: each tag in use, counted; an empty list is in no group) |
| `sum`, `avg`, `min`, `max` | One column each, adds `<column>_sum`, ...; `sum`, `avg` of a number column |
| `filter` | As for a read |
| `limit` | Groups: 100, at most 1000; `is_more` says some were left out |
| `owner` | `/my`, as for a read |

- No pages or `after`: narrow with `filter`. Reads every matching row; stopped after 5 seconds (504): on a large table set `cache` on the route (`electron guide cache`).
- The table must be in the group route's `access` (its own).
- Refused, 400: a column named `count`, or a taken value named like a grouped column or the count.
