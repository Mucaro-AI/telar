CREATE TABLE notes (
    id INTEGER PRIMARY KEY,
    contact_id INTEGER NOT NULL REFERENCES contacts (id) ON DELETE CASCADE,
    written TEXT NOT NULL,
    body TEXT NOT NULL
);
CREATE INDEX notes_contact ON notes (contact_id);
