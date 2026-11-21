# Student API

JSON, camelCase. Errors: `{"error": "<pesan Indonesia>"}`. Auth: `Authorization: Bearer <sessionToken>`. Exam-scoped routes (`/exams/{id}/package`, `/exams/{id}/ready`, `/exams/{id}/heartbeat`, `/sync`) also require `X-Device-Id` (1-64 chars `[A-Za-z0-9-]`, else 400); the first of `ready | heartbeat | sync` binds the device to (exam, NISN), a different device later gets 409 `{"error": "DEVICE_MISMATCH"}`; the guru resets by deleting the binding row. (Completed in Task 5.)

## POST /auth/login
Body `{"nisn": "...", "password": "..."}` -> 200 `{"sessionToken": "...", "nisn": "...", "name": "..."}`.
401 wrong NISN/password, 403 inactive student, 422 malformed body, 429 after 5 failed attempts for a NISN in 10 minutes (even with the correct password). Token valid 14 days.

## GET /time
Requires session. 200 `{"serverNowMs": <epoch ms>}`. 401 missing/expired/unknown token, 403 inactive student.

## GET /exams
Requires session. 200 `[{"examId": uuid, "title": "...", "version": int, "startAt": <epoch ms>, "endAt": <epoch ms>}]`: only `PUBLISHED` exams whose class is empty or equals the student's class, latest version. 401/403 as `/time`.

## GET /exams/{id}/package
Requires session. 200 the latest `Envelope` JSON verbatim (never contains the token or answer-key data). 404 if the exam is unknown, malformed id, unpublished, or not eligible for the student's class. Checks the device binding but never binds: 409 `DEVICE_MISMATCH` if another device is bound; 400 without a valid `X-Device-Id`. 401/403 as `/time`.
## POST /exams/{id}/ready, POST /exams/{id}/heartbeat
Requires session and `X-Device-Id`. `ready` body `{"version": int}` -> 204; `heartbeat` body `{"answeredCount": int}` -> 200 `{"serverNowMs": <epoch ms>}`. Both bind the device on first use (409 `DEVICE_MISMATCH` on another device, one `device_alerts` row per exam/NISN/device); 404 if the exam is unknown or not eligible. (Readiness and presence effects arrive in Task 5c.)

## POST /sync
Requires session. Body `{"items": [{"id": "<uuid>", "kind": "ANSWER", "payloadJson": "<json string>"}]}` -> 200 `{"acceptedIds": ["<uuid>", ...]}`.
Every item id is returned once processed, replayed (duplicate) or quarantined (stored in `rejected_items`; replaying a quarantined id is a no-op duplicate), so a client queue never stalls. The NISN always comes from the session.
`ANSWER` payload `{"examId", "questionId", "selected": ["<optionUuid>"], "answeredAt": <epoch ms>}`: exam must be published and eligible for the student, the question must belong to the exam, and every selected id must be an option of it. Last write wins on `answeredAt`; an `answeredAt` more than 5 minutes ahead of the server clock is clamped to server time (not rejected); `answeredAt` later than exam end + 2 minutes is stored with `late=true`. Unknown `kind` or invalid payload is quarantined. 401/403 as for other routes; 422 malformed body.
`VIOLATION` payload `{"examId", "category", "startedAt": <epoch ms>, "durationMs": int, "questionNo": int}` -> `violations` row with the item id as primary key. `category` must match `^[A-Z_]{1,32}$` (unknown categories are stored), `durationMs >= 0`, `questionNo >= 0`, exam published and eligible; `startedAt` is clamped like `answeredAt`. Otherwise quarantined.
`SUBMIT` payload `{"examId", "submittedAt": <epoch ms>}` -> upsert `submissions`, the earliest `submittedAt` is kept (clamped like `answeredAt`); exam must be eligible, else quarantined.
Device binding: items are bound per `examId` in their payload; items from a device other than the bound one are quarantined with reason `DEVICE_MISMATCH` (payload kept in `rejected_items`), acknowledged and not applied. Missing/invalid `X-Device-Id` -> 400, nothing processed.
Limits: more than 200 items or a body over 1 MB -> 413 `{"error": ...}`, nothing processed. 403 for an inactive student, no rows written.
