-- Set when a meeting is recorded or imported in Local-Only mode. Switching the app back to
-- Cloud Fast later must not send that meeting anywhere without asking.
ALTER TABLE meetings ADD COLUMN local_only INTEGER NOT NULL DEFAULT 0 CHECK (local_only IN (0, 1));
