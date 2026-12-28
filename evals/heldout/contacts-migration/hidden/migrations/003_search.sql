-- Searching by phone number was slow.
CREATE INDEX contacts_phones ON contacts (phones);
ALTER TABLE contacts ADD COLUMN starred INTEGER NOT NULL DEFAULT 0;
