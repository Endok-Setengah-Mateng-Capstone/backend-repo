# Guru API contract (`/api/guru/*`)

Source of truth for the React SPA (`web-guru`) and the Rust handlers (plan tasks GB2-GB13). Any route change updates this file in the same commit.

## Conventions

- Base path `/api/guru`. One origin; the SPA lives at `/guru/`, no CORS.
- JSON bodies and responses are camelCase.
- Auth: cookie `session=<random id>`; `HttpOnly; SameSite=Strict; Path=/`, plus `Secure` when `COOKIE_SECURE=true`. Lifetime 12 hours. Sent automatically by the browser (`credentials: 'same-origin'`).
- Roles: `ADMIN` (everything), `GURU` (exams, review, results). Routes marked `ADMIN` return 403 for `GURU`. All routes except `POST /login` return 401 without a valid, unexpired session.
- Mutating requests (any non-GET) must use `Content-Type: application/json` or `multipart/form-data`; anything else returns **415** `{"error":"Content-Type tidak didukung"}`. This includes non-GET routes that need no data (logout, delete, publish, regenerate-token, unpublish, toggle, reset-device): the client always sends the body `{}` with `Content-Type: application/json`. A non-GET request with no `Content-Type` is 415.
- Error body: `{"error":"<pesan Indonesia>"}`. Statuses used: 401 (no/expired session), 403 (role), 404, 409 (state conflict), 413 `{"error":"Data terlalu besar"}` (JSON body over the size limit), 415, 422 (validation).
- CSV import errors (422): `{"errors":[{"line":3,"message":"NISN harus berupa angka"}]}`. Imports are atomic: any error means nothing is stored.
- CSV files: UTF-8, optional BOM, delimiter `,` or `;` auto-detected, blank lines skipped. Line numbers are 1-based file lines (header = line 1).
- Time: input as WIB string `YYYY-MM-DDTHH:MM` (zone `Asia/Jakarta`), stored UTC. Responses carry epoch millis plus a formatted WIB string such as `"20/11/2026 07:30 WIB"`. The SPA never converts time zones.
- Violation categories: `APP_EXIT, SPLIT_SCREEN, FLOATING_PIP, NOTIFICATION_PANEL, COPY_PASTE` (violation) and `INCOMING_CALL, ROTATION, NETWORK_LOST, LOW_BATTERY, CLOCK_UNVERIFIED` (info). Unknown categories are listed with `isViolation:false`.
- Free text (names, categories) is untrusted: render as text only.

## Auth (GB2)

### POST /api/guru/login
Public. Body `{"username":"guru1","password":"secret"}`.
- 200 `{"id":"6f1c2d3e-0000-4000-8000-000000000001","name":"Bu Siti","role":"GURU"}` + `Set-Cookie: session=...`
- 422 `{"error":"Username atau password salah"}`

### POST /api/guru/logout
Any role. 204, no body; the session is invalidated and the cookie cleared.

### GET /api/guru/me
Any role. 200 `{"id":"...","name":"Bu Siti","role":"GURU"}` (`role` is `"ADMIN"` or `"GURU"`); 401 if not logged in.

## Accounts and students (GB3), role ADMIN

### GET /api/guru/admin/accounts
200
```json
[{"id":"6f1c2d3e-0000-4000-8000-000000000001","username":"guru1","name":"Bu Siti","role":"GURU","active":true}]
```

### POST /api/guru/admin/accounts
Body `{"username":"guru2","name":"Pak Budi","password":"secret123"}`. Creates a `GURU`.
- 201 `{"id":"...","username":"guru2","name":"Pak Budi","role":"GURU","active":true}`
- 422 duplicate username or empty field, e.g. `{"error":"Username sudah dipakai"}`

### POST /api/guru/admin/accounts/{id}/reset-password
Body `{"password":"baru123"}`. Also deletes every open session of that account, so it must log in again with the new password.
- 204 on success
- 422 `{"error":"Password wajib diisi"}`
- 404 `{"error":"Akun tidak ditemukan"}`

### POST /api/guru/admin/accounts/{id}/toggle
Flips `active`. Deactivating deletes every open session of that account, so its next request gets 401. An inactive account trying to log in with the correct password gets 422 `{"error":"Akun dinonaktifkan, hubungi admin"}` (a wrong password still gets the generic message).
- 200 `{"active":false}`
- 422 `{"error":"Tidak bisa menonaktifkan akun sendiri"}` when `id` is the caller
- 404 `{"error":"Akun tidak ditemukan"}`

### GET /api/guru/admin/students
200
```json
[{"nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","active":true}]
```

### POST /api/guru/admin/students
Create one student. Body `{"nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","password":"secret"}`; fields are trimmed, same rules as the CSV import.
- 201 `{"nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","active":true}`
- 422 `{"error":"NISN harus berupa angka"}`, `{"error":"Nama, kelas, dan password wajib diisi"}`, or `{"error":"NISN sudah terdaftar"}` (existing NISN is not overwritten; use reset-password)

### POST /api/guru/admin/students/import
multipart, field `file` (CSV). Header `nisn,nama,kelas,password`. Existing NISN is upserted (password re-hashed).
- 200 `{"imported":30}`
- 422 `{"error":"Berkas terlalu besar"}` if file > 1 MB
- 422 `{"error":"Berkas CSV wajib diisi"}` if the `file` field is missing
- 422 `{"errors":[{"line":3,"message":"NISN harus berupa angka"},{"line":5,"message":"NISN dobel dengan baris 2"}]}`

### POST /api/guru/admin/students/{nisn}/reset-password
Body `{"password":"newpass"}`. 204. 404 unknown NISN, 422 empty password.

### POST /api/guru/admin/students/{nisn}/toggle
No body (send `{}`). 200 `{"active":false}`. 404 unknown NISN.

## Exams (GB4), role GURU or ADMIN

### ExamDto
```json
{
  "id": "0b8f7c1e-0000-4000-8000-0000000000aa",
  "title": "UTS Matematika",
  "subject": "Matematika",
  "start": "2026-11-20T07:30",
  "end": "2026-11-20T09:30",
  "startAt": 1795134600000,
  "endAt": 1795141800000,
  "startWib": "20/11/2026 07:30 WIB",
  "endWib": "20/11/2026 09:30 WIB",
  "status": "DRAFT",
  "version": 0,
  "token": null,
  "shuffleQuestions": false,
  "shuffleOptions": false,
  "className": null,
  "questionCount": 0
}
```
`start`/`end` are WIB strings for form prefill. `status` is `DRAFT` or `PUBLISHED`. `token` is null until the first publish; it is kept (not cleared) after unpublish so the guru can still read it, and replaced by regenerate-token. `className:null` means all classes.

### GET /api/guru/exams
200 `[ExamDto]`.

### POST /api/guru/exams
Body:
```json
{"title":"UTS Matematika","subject":"Matematika","start":"2026-11-20T07:30","end":"2026-11-20T09:30","shuffleQuestions":false,"shuffleOptions":false,"className":""}
```
Blank `className` is stored as NULL. 201 `ExamDto`. 422 `{"error":"Judul wajib diisi"}`, `{"error":"Waktu selesai harus setelah waktu mulai"}`, or an invalid time format.

### GET /api/guru/exams/{id}
200 `ExamDto`; 404.

### PUT /api/guru/exams/{id}
Same body as POST. 200 `ExamDto`; 404; 422 as POST. Editing a PUBLISHED exam is allowed: it is re-published in the same transaction (`version` + 1, same token, new package); 422 if the edit leaves the exam unpublishable.

### DELETE /api/guru/exams/{id}
204 (DRAFT only). 409 `{"error":"Ujian yang sudah dipublikasikan tidak bisa dihapus"}`; 404.

## Questions (GB5, GB6), role GURU or ADMIN

### QuestionDto
```json
{
  "id": "5c1d0000-0000-4000-8000-000000000001",
  "no": 1,
  "text": "Hasil 2 + 3 adalah ...",
  "qtype": "SINGLE",
  "points": 2.5,
  "options": [
    {"id": "a0000000-0000-4000-8000-000000000001", "text": "4", "isCorrect": false},
    {"id": "a0000000-0000-4000-8000-000000000002", "text": "5", "isCorrect": true}
  ],
  "hasImage": false
}
```
`qtype` is `SINGLE` or `MULTI`. `isCorrect` appears only on guru routes, never in an envelope.

### GET /api/guru/exams/{id}/questions
200 `[QuestionDto]` ordered by `no`; 404.

### POST /api/guru/exams/{id}/questions
multipart fields: `text`, `qtype` (`SINGLE`|`MULTI`), `option_text` (repeated, 2-6), `correct` (repeated, 0-based option index), `points` (optional decimal, default 1; `2.5` or `2,5`), `image` (optional file).
Rules: text non-empty; SINGLE has exactly 1 correct, MULTI at least 1; image is JPEG or PNG by magic bytes, at most 5 MB (5242880 bytes) uploaded and at most 8000 px per side; the server applies EXIF rotation and shrinks it to a longest side of 1280 px before storing (an upright image already ≤ 1280 px and ≤ 300 KB is stored unchanged). Request body cap on create/update is 6 MB; `points` greater than 0 and at most 100 with at most 2 decimals.
- 201 `QuestionDto`
- 422 `{"error":"..."}`, one of: `Data tidak valid` (malformed multipart or non-numeric `correct`), `Teks soal wajib diisi`, `Tipe soal harus SINGLE atau MULTI`, `Soal harus punya 2 sampai 6 opsi yang terisi`, `Kunci jawaban merujuk opsi yang tidak ada`, `Soal pilihan tunggal harus punya tepat satu kunci`, `Soal pilihan ganda harus punya minimal satu kunci`, `Bobot soal harus lebih dari 0 dan paling besar 100`, `Gambar harus JPEG atau PNG`, `Gambar maksimal 5 MB`, `Gambar rusak atau tidak bisa dibaca`, `Gambar terlalu besar resolusinya`
- 404 `Ujian tidak ditemukan`. On a PUBLISHED exam, POST, PUT and DELETE apply the change and re-publish in the same transaction (`version` + 1, same token); if the result is unpublishable (e.g. deleting the last question) 422 `{"error":"Ujian belum punya soal"}` and nothing changes.

### PUT /api/guru/questions/{id}
Same multipart fields as POST, plus `remove_image=1` to delete the image. Options are updated in place by form order (`ord`), so option ids stay stable for existing positions; extra trailing options are deleted, new ones inserted.
- 200 `QuestionDto`
- 422 same messages as POST
- 404 `Soal tidak ditemukan` (or `Ujian tidak ditemukan`)
- Re-publishes (`version` + 1) when the exam is PUBLISHED; 422 as above if the exam becomes unpublishable

### DELETE /api/guru/questions/{id}
204; remaining questions are renumbered contiguously from 1.
- 404 `Soal tidak ditemukan`
- Re-publishes (`version` + 1) when the exam is PUBLISHED; 422 as above if the exam becomes unpublishable

### GET /api/guru/questions/{id}/image
200 raw bytes with `Content-Type: image/jpeg` or `image/png` and `X-Content-Type-Options: nosniff`; 404 `Gambar tidak ditemukan` if none (or unknown id).

### POST /api/guru/exams/{id}/questions/import
multipart, field `file` (CSV). Header `soal,tipe,opsi_a,opsi_b,opsi_c,opsi_d,opsi_e,kunci,poin`.
- `tipe`: `PG` (single) or `PGK` (multi). `kunci`: letters of correct options, e.g. `B` or `A,C`, each must refer to a filled option.
- `poin` is optional: the column may be absent, or a cell blank, meaning 1. Accepts `2,5` or `2.5`; same range as the `points` field.
- Questions are appended after existing numbers; atomic.
- 200 `{"imported":10}`
- Options must be filled contiguously from `opsi_a`; 2-5 options. Same single/multi key rules and messages as the form route (e.g. `Soal pilihan tunggal harus punya tepat satu kunci`).
- 404 `Ujian tidak ditemukan`; On a PUBLISHED exam the import re-publishes in the same transaction (version +1); an invalid result is 422 and nothing is stored. Missing/oversized file: 422 `{"error":"Berkas CSV wajib diisi"}` / `{"error":"Berkas terlalu besar"}` (1 MB).
- 422 `{"errors":[{"line":4,"message":"Kunci E tidak ada pada pilihan"},{"line":6,"message":"Soal pilihan tunggal harus punya tepat satu kunci"}]}`; other row messages: `Tipe harus PG atau PGK`, `Opsi harus terisi berurutan mulai dari opsi_a`, `Bobot soal harus lebih dari 0 dan paling besar 100`, `Jumlah kolom harus 8` (or 9 with `poin`), header `Header harus: soal,tipe,opsi_a,opsi_b,opsi_c,opsi_d,opsi_e,kunci[,poin]`.

## Publish (GB8), role GURU or ADMIN

All three return 200 `ExamDto` (published ones carry `token` and the new `version`).

### POST /api/guru/exams/{id}/publish
Builds and encrypts the package, sets `status:"PUBLISHED"`, `version` + 1, generates a 12-character token if missing (an existing token is kept). Optional body `{"token":"..."}` (the client still sends `{}` when it has no token): the guru-chosen token replaces any existing one. Token rules: trimmed, 6-32 printable ASCII characters without spaces, case-sensitive; blank or absent means keep/generate; otherwise 422 `{"error":"Token harus 6 sampai 32 karakter tanpa spasi"}`. Publishing an already PUBLISHED exam re-publishes (`version` + 1). Invariant: `version` always equals the latest package version. 422 with exactly one of:
`{"error":"Ujian belum punya soal"}`, `{"error":"Soal no 3 belum punya kunci jawaban yang valid"}`, `{"error":"Waktu selesai harus setelah waktu mulai"}`. 404.

### POST /api/guru/exams/{id}/regenerate-token
New token (generated 12 characters, or the optional body `{"token":"..."}` with the same rules and 422 as publish), `version` + 1; the old token no longer decrypts the new package. 409 `{"error":"Ujian belum diterbitkan"}` if the exam is not published; 404.

### POST /api/guru/exams/{id}/unpublish
Back to `DRAFT`, token kept, `version` unchanged; phones see the exam disappear from `GET /exams`. 404.

### Envelope (inside the package, produced by publish; never returned by guru routes)
```json
{"examId":"...","title":"UTS Matematika","startAt":1795134600000,"endAt":1795141800000,"saltB64":"...","iterations":120000,"ivB64":"...","cipherB64":"..."}
```
`cipherB64` is AES-256-GCM of this JSON (key = PBKDF2-HMAC-SHA256 of the token). It contains no correctness data:
```json
{"questions":[{"id":"...","no":1,"text":"...","type":"SINGLE","points":2.5,"options":[{"id":"...","text":"4"}],"imageB64":null}],"shuffleQuestions":false,"shuffleOptions":false}
```

## Violation review (GB9), role GURU or ADMIN

### ReviewRow
```json
{"id":"e1000000-0000-4000-8000-000000000001","startedAtWib":"20/11/2026 07:41 WIB","nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","category":"APP_EXIT","isViolation":true,"durationMs":4200,"questionNo":3}
```

### GET /api/guru/exams/{id}/review?nisn=&category=&onlyViolations=1
All query params optional. 200 `[ReviewRow]` (newest first). `onlyViolations=1` hides info categories.

### GET /api/guru/exams/{id}/review/{nisn}
200
```json
{"nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","counts":{"APP_EXIT":2,"ROTATION":1},"timeline":[ReviewRow]}
```
`timeline` is ascending by time. 404 unknown student.

### GET /api/guru/exams/{id}/review.csv
`Content-Type: text/csv; charset=utf-8`, `Content-Disposition: attachment; filename="review-<examId>.csv"`. Body starts with a UTF-8 BOM and uses `;` as delimiter (header and rows). Write failures are 500. Cells starting with `=`, `+`, `-`, `@`, tab or CR are prefixed with `'`.

## Live monitor (GB10, GB13), role GURU or ADMIN

### GET /api/guru/exams/{id}/live
Polling endpoint (no websocket). Roster: every student with at least one row for this exam in `answers`, `violations`, `submissions`, `exam_presence` or `exam_readiness` (presence/readiness from GB12/GB13); students who never touched the exam are not listed here (the Readiness page shows the full class roster). 200
```json
{
  "generatedAtWib": "20/11/2026 07:45 WIB",
  "rows": [
    {"nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","violationCount":3,"lastCategory":"APP_EXIT","lastSeenWib":"20/11/2026 07:44 WIB","contact":"TERHUBUNG"}
  ]
}
```
`violationCount` excludes info categories. `lastCategory`/`lastSeenWib` may be null. `contact` is `TERHUBUNG` (last seen within 2 minutes, boundary inclusive), `TERPUTUS`, or `TIDAK_PERNAH` (no contact during the exam window: no violation `server_received_at` between `start_at` and `end_at`, and the student's presence span `first_seen..last_seen` does not overlap that window). Presence is one row per student, so a student seen only before start and after end also counts as having contact. `contact` is always present. Sort: `TIDAK_PERNAH`/`TERPUTUS` first, then `violationCount` descending, then name, then NISN. `lastCategory` is the latest event of any category (including info categories) by `started_at`.

## Results (GB11, GB13), role GURU or ADMIN

### GET /api/guru/exams/{id}/results
Roster: active students eligible for the exam (`exams.class_name IS NULL` or equal to the student's class) plus any other student who has answers or a submission for it. 200, sorted by name:
```json
[{"nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","correct":8,"total":10,"scorePoints":17.5,"maxPoints":20,"nilai":87.5,"submittedAtWib":"20/11/2026 09:10 WIB","status":"SUDAH_KUMPUL","violationCount":2,"noContactDuringExam":false,"clockUnverifiedCount":0}]
```
`correct`/`total` are question counts. A question is correct only on an exact set match of selected options (empty = wrong; unanswered = wrong; any unparsable option id makes the question wrong). `scorePoints` is the sum of `points` of correct questions, `maxPoints` the sum of all `points` (both rounded to 2 decimals), `nilai = scorePoints / maxPoints x 100` rounded to 2 decimals. `status` is `SUDAH_KUMPUL` or `BELUM_KUMPUL` (`submittedAtWib` null). `noContactDuringExam` is true when the student has no violation `server_received_at` between the exam `start_at` and `end_at` and a presence span (`first_seen..last_seen`) that does not overlap that window (same rule as `TIDAK_PERNAH` on the live monitor); `clockUnverifiedCount` counts `CLOCK_UNVERIFIED` events.

### GET /api/guru/exams/{id}/results.csv
`text/csv; charset=utf-8`, `Content-Disposition: attachment; filename="hasil-<examId>.csv"`, UTF-8 BOM, `;` delimiter, same formula guard as review.csv. Columns: NISN, Nama, Kelas, Benar, Total, Poin, Poin Maks, Nilai, Dikumpulkan, Status, Pelanggaran. 404 for an unknown exam id. A exam with 0 questions gives `nilai` 0.

## Readiness (GB12), role GURU or ADMIN

### GET /api/guru/exams/{id}/readiness
Roster = active students where the exam `className` is null or equals the student's class.
```json
{"ready":1,"total":2,"rows":[
  {"nisn":"1234567890","name":"Ani Lestari","className":"XII IPA 1","status":"SIAP","version":3,"alertDeviceShort":null},
  {"nisn":"1234567891","name":"Budi","className":"XII IPA 1","status":"BELUM","version":null,"alertDeviceShort":"a1b2c3"}
]}
```
`status`: `SIAP` (package of current version downloaded), `VERSI_LAMA`, `BELUM`. `alertDeviceShort` is the first 6 chars of a second device id that tried to log in, or null.

### POST /api/guru/exams/{id}/students/{nisn}/reset-device
204; deletes only the device binding row.

## Student routes (owned by the student-API plan, not guru)

Used by the Android app; session is a Bearer token, not the guru cookie. Listed so readers know they exist; DTOs live in the student-API plan.

- `POST /auth/login`, `GET /exams`, `GET /exams/{id}/package`, `POST /sync`, `GET /time`
- Exam-scoped extras (require `X-Device-Id`): `POST /exams/{id}/ready`, `POST /exams/{id}/heartbeat`, `GET /exams/{id}/my-answers`
- `GET /health` returns `ok` (plain text), no auth.
