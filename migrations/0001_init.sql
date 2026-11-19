CREATE TABLE users (
  id uuid PRIMARY KEY,
  username text NOT NULL UNIQUE,
  name text NOT NULL,
  role text NOT NULL CHECK (role IN ('ADMIN','GURU')),
  password_hash text NOT NULL
);
CREATE TABLE sessions (
  id text PRIMARY KEY,
  user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at timestamptz NOT NULL
);
CREATE TABLE students (
  nisn text PRIMARY KEY,
  name text NOT NULL,
  class_name text NOT NULL,
  password_hash text NOT NULL,
  active bool NOT NULL DEFAULT true
);
CREATE TABLE exams (
  id uuid PRIMARY KEY,
  title text NOT NULL,
  subject text NOT NULL DEFAULT '',
  start_at timestamptz NOT NULL,
  end_at timestamptz NOT NULL,
  status text NOT NULL DEFAULT 'DRAFT' CHECK (status IN ('DRAFT','PUBLISHED')),
  version int NOT NULL DEFAULT 0,
  token text NULL,
  created_by uuid NOT NULL REFERENCES users(id),
  shuffle_questions bool NOT NULL DEFAULT false,
  shuffle_options bool NOT NULL DEFAULT false,
  class_name text NULL
);
CREATE TABLE questions (
  id uuid PRIMARY KEY,
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  no int NOT NULL,
  text text NOT NULL,
  qtype text NOT NULL CHECK (qtype IN ('SINGLE','MULTI')),
  image bytea NULL,
  image_mime text NULL,
  points numeric(6,2) NOT NULL DEFAULT 1 CHECK (points > 0 AND points <= 100),
  UNIQUE (exam_id, no)
);
CREATE TABLE options (
  id uuid PRIMARY KEY,
  question_id uuid NOT NULL REFERENCES questions(id) ON DELETE CASCADE,
  ord int NOT NULL,
  text text NOT NULL,
  is_correct bool NOT NULL DEFAULT false
);
CREATE TABLE exam_packages (
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  version int NOT NULL,
  envelope jsonb NOT NULL,
  PRIMARY KEY (exam_id, version)
);
CREATE TABLE violations (
  id uuid PRIMARY KEY,
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  nisn text NOT NULL,
  category text NOT NULL,
  started_at timestamptz NOT NULL,
  duration_ms bigint NOT NULL DEFAULT 0,
  question_no int NOT NULL DEFAULT 0,
  server_received_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE answers (
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  nisn text NOT NULL,
  question_id uuid NOT NULL,
  selected text NOT NULL,
  answered_at timestamptz NOT NULL,
  PRIMARY KEY (exam_id, nisn, question_id)
);
CREATE TABLE submissions (
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  nisn text NOT NULL,
  submitted_at timestamptz NOT NULL,
  PRIMARY KEY (exam_id, nisn)
);
