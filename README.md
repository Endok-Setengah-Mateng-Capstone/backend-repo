# Backend Ujian MAN 3 Merangin

Rust (Axum + SQLx + PostgreSQL) server for the guru web app (`/guru/`, JSON API `/api/guru/*`) and the student Android app (student API). Contracts: `docs/guru-api.md`, `docs/api.md`.

## Development

Docker runs only inside the WSL distro `Ubuntu` (never Docker Desktop):

```
wsl -d Ubuntu --cd /mnt/d/capstone/backend -e docker compose up -d db
```

`.env` (not committed) for `cargo run`:

```
DATABASE_URL=postgres://ujian:ujian@localhost:5432/ujian
ADMIN_USERNAME=admin
ADMIN_PASSWORD=<strong password>
```

The first admin is created only when the `users` table is empty and both values are non-empty. Tests: `cargo test` (needs `DATABASE_URL`; `#[sqlx::test]` creates throwaway databases).

## Deployment

`docker compose` runs three services: `db` (Postgres 16, named volume `pgdata`), `app` (this server, non-root, `COOKIE_SECURE=true`, migrations run on start) and `caddy` (serves `web-guru/dist` at `/guru/`, proxies everything else to `app`, redirects `/` to `/guru/`).

1. Build the guru web app: `cd ../web-guru && npm ci && npm run build`.
2. Create `backend/.env` for compose (not committed):
   ```
   POSTGRES_PASSWORD=<strong random password>
   ADMIN_USERNAME=admin
   ADMIN_PASSWORD=<strong password>
   SITE_ADDRESS=ujian.man3merangin.sch.id
   ```
   Without `SITE_ADDRESS` Caddy serves plain HTTP on port 80 (local check only). `POSTGRES_PASSWORD` is applied only when the `pgdata` volume is first created.
3. Start: `wsl -d Ubuntu --cd /mnt/d/capstone/backend -e docker compose up -d --build`.
4. Local check: `curl http://localhost/health` -> `ok`; `curl http://localhost/guru/` -> the guru app HTML.

### HTTPS on the school domain (operator)

The Android app refuses plain HTTP, so production must be HTTPS:
- DNS `A` record of the domain points to the server's public IP; ports 80 and 443 are open to the internet (Caddy uses them to obtain the certificate).
- Set `SITE_ADDRESS` to the domain and restart: `docker compose up -d`. Caddy obtains and renews the certificate itself (`docker compose logs caddy` shows the result).
- Check from another network: `curl https://<domain>/health` -> `ok`, and open `https://<domain>/guru/` in a browser.
- The Android release build must point to the same `https://<domain>` base URL.

Backups: `docker compose exec db pg_dump -U ujian ujian > backup.sql`. Never run `docker compose down -v` or `docker volume rm` on the server: that deletes all exam data.

## Guru / operator runbook: second device

Each student is bound to one phone per exam: the first `ready`, `heartbeat` or `/sync` from a phone binds it.

- A second phone that calls `ready`, `heartbeat`, `my-answers` or downloads the package gets `DEVICE_MISMATCH`; the app shows "Perangkat ini belum diizinkan". The readiness page (**Kesiapan**) shows the first characters of that phone's id under **Perangkat**.
- A second phone that syncs before it ever received that error still gets its items acknowledged, but they are **not applied**: they are quarantined in `rejected_items` with reason `DEVICE_MISMATCH`, payload kept. Nothing is deleted and nothing is applied automatically; the guru decides what happens.

Find the quarantined items of a student:

```sql
SELECT id, received_at, payload
FROM rejected_items
WHERE reason = 'DEVICE_MISMATCH' AND nisn = '<NISN>'
ORDER BY received_at;
```

Run it with `wsl -d Ubuntu --cd /mnt/d/capstone/backend -e docker compose exec db psql -U ujian ujian` (on the server: `docker compose exec db psql -U ujian ujian`). Each `payload` is the original item JSON (answer, violation or submit) with its `examId`.

Allow a new phone (e.g. the student's phone broke): on **Kesiapan** press **Izinkan perangkat baru** for the student and confirm. This deletes only the binding; the next `ready`/`heartbeat`/`sync` binds the new phone, and the app restores the student's saved answers from the server. Items quarantined before the reset stay in `rejected_items` for the guru to review.
