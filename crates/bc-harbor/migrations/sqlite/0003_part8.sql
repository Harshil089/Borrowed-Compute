-- PART 8: the finding's notes travel with the row. Out-of-scope passes reached under
-- an explicit opt-in land here as explicit notes, never silent. SQLite flavour.

ALTER TABLE findings ADD COLUMN notes_json TEXT NOT NULL DEFAULT '[]';