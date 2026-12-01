# API Standard

Source: the user's instruction in the terminal session, 2026-12-01. The rules below are the user's text, unchanged in meaning. Added by Claude: the status note, the headings, and the "Open points" section.

> **Status: target, not implemented.** The running API follows ADR-023 and `docs/05-response-codes.md` (approved at gates 4 and 5). Where this document and ADR-023 disagree, the code keeps following ADR-023 until the user approves the replacement and the rollout (Phase 1 report, 2026-12-01). Agents must not implement this document from this file alone.

## 1. Target format

Every response, success or failure, has exactly this shape:

```json
{
  "metadata": { "rc": "0000", "message": "Success" },
  "data": { }
}
```

## 2. Rules

1. `metadata.rc` is a string of exactly 4 digits (regex `^[0-9]{4}$`). Never serialize it as a number. `"0000"` is the only success code; any other value means failure.
2. `metadata.message` is a short human-readable text. Never put stack traces, SQL, or internal details in it.
3. `data` is always present and always a JSON object. Use `{}` when there is nothing to return, including on every failure. Never null, never a bare array, never omitted.
4. Lists go inside `data` as `items`, with pagination beside it:

   ```json
   { "data": { "items": [], "page": 1, "per_page": 20, "total": 135 } }
   ```

   An empty list is `"items": []` with `"total": 0`.
5. Field-level validation errors go in `metadata.errors` as an array of `{ "field": "...", "message": "..." }`. Omit `errors` when there are none.
6. HTTP status codes still reflect the outcome (200/201, 400, 401, 403, 404, 422, 500). Keep the status each endpoint returns today unless it is clearly wrong; report those cases instead of changing them silently.

## 3. RC catalogue

| Range | Meaning | Codes |
| --- | --- | --- |
| `0000` | Success | `0000` success |
| `1xxx` | Request / validation | `1001` invalid input, `1002` missing mandatory field, `1003` invalid format |
| `2xxx` | Auth | `2001` invalid token, `2002` token expired, `2003` access denied |
| `3xxx` | Business rule | `3001` data not found, `3002` duplicate data, `3003` insufficient balance, `3004` limit exceeded |
| `4xxx` | Third party / upstream | `4001` upstream timeout, `4002` upstream rejected, `4003` upstream unavailable |
| `9xxx` | System | `9001` internal error, `9002` database error, `9999` unknown error |

Define these once, as constants or an enum, in a single file. For an error case that fits none of them, propose a new code in the right range rather than reusing an existing one for a different meaning.

## 4. How responses are built

- One central response helper (success, successList, fail) and one global exception handler. No controller builds the envelope by hand.
- Framework-generated errors (validation, 404 route not found, 405, auth failures, uncaught exceptions) go through the same envelope. No endpoint may return the framework's default error body.
- Business logic, field names inside the payload and database queries do not change because of this format.
- API documentation is updated to match.

## 5. Tests

For every endpoint, on a success path and at least one failure path: `metadata.rc` is a 4-digit string, `metadata.message` is a string, and `data` is an object.

## 6. Rollout constraints

- This changes the response contract, so existing consumers break. If API versioning exists, the new format goes in a new version and the old one stays untouched; otherwise the rollout is asked, not assumed.
- No deploy, push, or migration as part of this change. Small local commits, one module per commit.
- Anything ambiguous is asked, not guessed.

## 7. Open points (not decided)

These come from the Phase 1 inventory. None has been resolved, and none changes a rule above.

| # | Open point |
| --- | --- |
| 1 | Replacing ADR-023 and the 44 registered `response_code` values needs the user's approval and an ADR. |
| 2 | Rule 4 needs `page` and `total`; the 7 paginated lists use cursors (`next_cursor`, `has_more`) and have no total, and section 4 says queries do not change. |
| 3 | 2 endpoints return files on success (audit export CSV, public content images), so their success bodies cannot be a JSON envelope. |
| 4 | Existing payload elements with no place in this format: `correlation_id`, RFC 9457 `type` and `instance`, per-field `errors[].code`. |
| 5 | Language of `metadata.message`: the running API answers in Indonesian (ADR-023 item 4), the example here is English. |
| 6 | 405 is answered as 404 today, so that "does not exist" and "not allowed" cannot be told apart (KU-03). |
