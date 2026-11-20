CREATE TABLE student_sessions (
  token_hash text PRIMARY KEY,
  nisn text NOT NULL REFERENCES students(nisn) ON DELETE CASCADE,
  expires_at timestamptz NOT NULL
);
CREATE TABLE login_attempts (
  nisn text NOT NULL,
  at timestamptz NOT NULL DEFAULT now(),
  ok bool NOT NULL
);
CREATE INDEX login_attempts_nisn_at ON login_attempts (nisn, at);
CREATE TABLE processed_items (
  id uuid PRIMARY KEY,
  nisn text NOT NULL,
  kind text NOT NULL,
  received_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE rejected_items (
  id uuid PRIMARY KEY,
  nisn text NOT NULL,
  reason text NOT NULL,
  payload text NOT NULL,
  received_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE answers ADD COLUMN late bool NOT NULL DEFAULT false;
