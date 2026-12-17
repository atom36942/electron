# gaps
What projects needed that Electron lacks, ranked by how many of 11 sample apps (shop, booking, helpdesk, estate, classifieds, tracker, crm, social, dating, school, sensor; files and own SQL only, users of one role) hit each. Found before 1.0.0: check each against the guide before building it. The source for what to build next; a gap is built only when a real project needs it (AGENTS.md Rules), then removed here.

| # | Gap | Apps | A core feature could be |
|---|---|---|---|
| 1 | **Notifications** (mail, push, webhook) on an event | 8 | An outbox row is a trigger now; the sender is code (`electron guide code`), so a files-only project sends nothing |
| 2 | **Files** (pictures, attachments) | 7 | A file store: S3 or Blob, presigned URLs (AGENTS.md Not yet) |
| 3 | **Reads filtered through another table** (posts of people I follow; profiles by my swipes and blocks; rooms with no overlapping booking; the names of the people I write with); an inbox takes no check per conversation, so a blocked side still sees the latest message | 4 | Own SQL routes do it well; a `check_sql` per inbox row (`:user_id`) |
| 4 | **A rate limit per table**: a route's limit holds for every table under it (a contact shares `POST /my/object-create`'s with ads and reports, a like with posts) | 4 | `rate_limit` per table under `access` |
| 5 | **`users` under a copy of the admin read is a block list**: staff seeing a customer's `id`, `username`, `name` block every other column by name, and a column added to `users` later reaches them | 2 | `allowed_column` on `users` under a copy; a refusal that names `password` and `session` |
| 6 | **Writes across tables** (checkout: order, items, stock, cart; a reply that moves its ticket) | 2 | Own SQL does it well |
| 7 | **A message names no row and no user**: a message about an ad needs its own link table; names need an own route; no unread count per conversation (the latest row's `read_at` only) | 3 | A message `ref` column (table and id) checked by the send's `check_sql`; a relation to `users` on inbox and thread |
| 8 | **Relations under `/my` reach only the caller's rows** (cart to products, inquiry to listing, a manager's view of a rep's deal to its contact) | 3 | A relation under another tier's read, bounded by that route's `access` |
| 9 | **Datatypes**: ranges, geography, computed columns read live (age) | 3 | Range and point datatypes; generated columns (AGENTS.md Not yet) |
| 10 | **A computed column on a table that takes no update**: old rows cannot be filled once (`is_update_disabled`) and hold `null` | 1 | A one-time fill in a `sql` entry, or a generated column |
| 11 | **Columns hidden per reader** (who booked, a birth date) | 2 | Two reads merged on the page; a card route |
| 12 | **One each**: device keys and minute buckets; `obj_list` rows must name the same columns; a `where` on a column the update writes is refused even where a trigger keeps the row inside it; a create answers only `{"id"}` when its table is not under the tier's read; delete by a natural key | 1 each | API keys; a `minute` step; defaults in `obj_list` |

Stays a project's own SQL (not a gap): checkout and cancel, a reply that moves its ticket, free slots with no overlap, a feed of followed people, discover and match. Jobs (expiry, auto-close, reminders) are SQL jobs now (`docs/internal/statements.md`).
