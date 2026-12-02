# API Standard

Source: the user's instruction in the terminal session, 2026-12-01. The rules below are the user's text, unchanged in meaning. Added by Claude: the status note, the headings, and the "Open points" section.

> **Status: approved by the user on 2026-12-01 (KEPUTUSAN-678, 735 and 739, ADR-034), being implemented.** The format replaces the current one in place, without API versioning. Until the code work is merged, the running API follows ADR-023. Code work is done now on branch `api-standard` (KEPUTUSAN-739); the tax, payments, journal and email branches adapt when they are merged. ADR-034 lists the approved exceptions, which win over this file where they differ.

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
| `1xxx` | Request / validation | `1001` invalid input, `1002` missing mandatory field, `1003` request cannot be read (KEPUTUSAN-778), `1005` request or file too large, every 413 (KEPUTUSAN-779), `1006` rate limit exceeded (KEPUTUSAN-778) |
| `2xxx` | Auth | `2001` invalid or expired token (KEPUTUSAN-778), `2002` not used, `2003` access denied |
| `3xxx` | Business rule | `3001` data not found, `3002` duplicate data, `3003` insufficient balance, `3004` limit exceeded |
| `4xxx` | Third party / upstream | `4001` upstream timeout, `4002` upstream rejected, `4003` upstream unavailable |
| `9xxx` | System | `9001` internal error, `9002` not used, `9003` service unavailable, including database errors (KEPUTUSAN-778), `9999` unknown error |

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

## 7. Resolved points

All six open points from the Phase 1 report were decided by the user ("use your recommendation for all questions"): see ADR-034 (replaced in place without a new version, health included, cursor pagination, dropped fields, file endpoints, Indonesian messages, `application/json` errors, 404 for 405).
