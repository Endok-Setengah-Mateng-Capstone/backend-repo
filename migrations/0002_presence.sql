CREATE TABLE exam_readiness (
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  nisn text NOT NULL REFERENCES students(nisn) ON DELETE CASCADE,
  version int NOT NULL,
  device_id text NOT NULL,
  ready_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (exam_id, nisn)
);
CREATE TABLE exam_presence (
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  nisn text NOT NULL REFERENCES students(nisn) ON DELETE CASCADE,
  first_seen timestamptz NOT NULL DEFAULT now(),
  last_seen timestamptz NOT NULL DEFAULT now(),
  answered_count int NOT NULL DEFAULT 0,
  PRIMARY KEY (exam_id, nisn)
);
CREATE TABLE device_bindings (
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  nisn text NOT NULL REFERENCES students(nisn) ON DELETE CASCADE,
  device_id text NOT NULL,
  bound_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (exam_id, nisn)
);
CREATE TABLE device_alerts (
  id uuid PRIMARY KEY,
  exam_id uuid NOT NULL REFERENCES exams(id) ON DELETE CASCADE,
  nisn text NOT NULL REFERENCES students(nisn) ON DELETE CASCADE,
  device_id text NOT NULL,
  at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (exam_id, nisn, device_id)
);
