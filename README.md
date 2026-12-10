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

## Deployment (staging and production on one server)

One `docker-compose.yml`, one env file per stack. `COMPOSE_PROJECT_NAME` in the env file keeps containers and volumes apart (`ujian-prod_pgdata`, `ujian-staging_pgdata`). Each stack runs `db` (Postgres 16) and `app` (this server, non-root, migrations run on start). Only production runs `caddy` (profile `edge`, ports 80/443): it serves `/guru/` from the web-guru dist, proxies everything else, and serves **both** domains, reaching the staging app over the shared network `ujian-edge` by container name (`ujian-staging-app-1`).

| Variable | Meaning |
|---|---|
| `COMPOSE_PROJECT_NAME` | `ujian-prod` / `ujian-staging` |
| `COMPOSE_PROFILES` | `edge` in production only |
| `POSTGRES_USER`, `POSTGRES_DB`, `POSTGRES_PASSWORD` | database credentials (password applied only when the volume is first created) |
| `DB_PORT` | host port on 127.0.0.1 for the database (5432 prod, 5433 staging) |
| `COOKIE_SECURE` | default `true`; never `false` outside local dev |
| `ADMIN_USERNAME`, `ADMIN_PASSWORD` | first admin, created only when `users` is empty |
| `SITE_ADDRESS`, `STAGING_SITE_ADDRESS` | domains served by Caddy (unset: `:80` / internal `:8081`, plain HTTP) |
| `APP_UPSTREAM`, `STAGING_APP_UPSTREAM` | backend container per site (`ujian-prod-app-1:3000`, `ujian-staging-app-1:3000`) |
| `WEB_DIST`, `STAGING_WEB_DIST` | web-guru `dist` directory per site |

Steps (commands run in WSL as `wsl -d Ubuntu --cd /mnt/d/capstone/backend -e ...` on the dev machine):

1. Once per server: `docker network create ujian-edge`.
2. Build web-guru for each checkout: `cd ../web-guru && npm ci && npm run build` (no env needed; the app calls `/api` on its own origin).
3. `cp .env.staging.example .env.staging` and `cp .env.production.example .env.production`; fill every `<...>`. Staging passwords must differ from production. Never commit these files.
4. Start staging, then production:
   ```
   docker compose --env-file .env.staging up -d --build
   docker compose --env-file .env.production up -d --build
   ```
5. Check: `curl https://<domain>/health` and `curl https://staging.<domain>/health` -> `ok`.

Always pass `--env-file`: without it compose uses project `backend` (the local dev stack). If production was deployed before staging existed, its data is in the volume `backend_pgdata`: keep `COMPOSE_PROJECT_NAME=backend` and `APP_UPSTREAM=backend-app-1:3000` in `.env.production` instead of moving data.

### HTTPS (operator)

The Android app refuses plain HTTP outside debug builds, so both sites must be HTTPS:
- DNS `A` records of both domains point to the server's public IP; ports 80 and 443 are open to the internet (Caddy uses them to obtain certificates).
- Caddy obtains and renews certificates itself (`docker compose --env-file .env.production logs caddy`).

### Android builds per environment

`app/build.gradle` reads the API base URL per build type from `local.properties`, a `-P` Gradle property or an env var:
- `debug`: `API_BASE_URL_DEBUG` (default `http://10.0.2.2:3000`, emulator to local backend).
- `staging`: `API_BASE_URL_STAGING=https://staging.<domain>`; app id `id.sch.man3merangin.ujian.staging`, installs next to production. `./gradlew assembleStaging`.
- `release`: `API_BASE_URL_RELEASE=https://<domain>`. `./gradlew assembleRelease`.

Staging and release builds stop with an error unless their URL starts with `https://`.

### Backups

`docker compose --env-file .env.production exec db pg_dump -U ujian ujian > backup.sql`. Never run `docker compose down -v` or `docker volume rm` on the server: that deletes all exam data.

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
