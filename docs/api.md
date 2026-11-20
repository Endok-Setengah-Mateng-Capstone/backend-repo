# Student API

JSON, camelCase. Errors: `{"error": "<pesan Indonesia>"}`. Auth: `Authorization: Bearer <sessionToken>`. (Completed in Task 5.)

## POST /auth/login
Body `{"nisn": "...", "password": "..."}` -> 200 `{"sessionToken": "...", "nisn": "...", "name": "..."}`.
401 wrong NISN/password, 403 inactive student, 422 malformed body, 429 after 5 failed attempts for a NISN in 10 minutes (even with the correct password). Token valid 14 days.

## GET /time
Requires session. 200 `{"serverNowMs": <epoch ms>}`. 401 missing/expired/unknown token, 403 inactive student.

## GET /exams
Requires session. 200 `[{"examId": uuid, "title": "...", "version": int, "startAt": <epoch ms>, "endAt": <epoch ms>}]`: only `PUBLISHED` exams whose class is empty or equals the student's class, latest version. 401/403 as `/time`.

## GET /exams/{id}/package
Requires session. 200 the latest `Envelope` JSON verbatim (never contains the token or answer-key data). 404 if the exam is unknown, malformed id, unpublished, or not eligible for the student's class. Does not bind a device. 401/403 as `/time`.
