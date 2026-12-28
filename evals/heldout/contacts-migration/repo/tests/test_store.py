import unittest

from contacts import store
from contacts.db import connect
from manage import migrate


class StoreTest(unittest.TestCase):
    def setUp(self):
        self.conn = connect(":memory:")
        migrate(self.conn)

    def tearDown(self):
        self.conn.close()

    def test_add_and_get(self):
        i = store.add_contact(self.conn, "Ana", "ana@example.org", [{"label": "home", "number": "555-0101"}])
        store.add_note(self.conn, i, "2026-01-02", "called")
        self.assertEqual(
            store.get_contact(self.conn, i),
            {"id": i, "name": "Ana", "email": "ana@example.org", "starred": False, "phones": [{"label": "home", "number": "555-0101"}], "notes": 1},
        )

    def test_find_by_phone(self):
        a = store.add_contact(self.conn, "Ana", phones=[{"label": "home", "number": "555-0101"}, {"label": "work", "number": "555-0102"}])
        store.add_contact(self.conn, "Bo")
        self.assertEqual([c["id"] for c in store.find_by_phone(self.conn, "555")], [a])


if __name__ == "__main__":
    unittest.main()
