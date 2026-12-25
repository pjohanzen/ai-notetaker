-- Phase 6: distinguish quick mic-only voice memos from full meetings.
ALTER TABLE meetings
ADD COLUMN kind TEXT NOT NULL DEFAULT 'meeting'
CHECK (kind IN ('meeting', 'voice_memo'));
