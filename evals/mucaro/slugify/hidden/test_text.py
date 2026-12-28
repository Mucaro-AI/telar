import unittest
from text import slugify


class T(unittest.TestCase):
    def test_slugify(self):
        self.assertEqual(slugify("Hello, World!"), "hello-world")
        self.assertEqual(slugify("  Many   spaces  "), "many-spaces")
        self.assertEqual(slugify("Café au lait"), "caf-au-lait")
        self.assertEqual(slugify("v2.0 -- release"), "v2-0-release")
        self.assertEqual(slugify("---"), "")


if __name__ == "__main__":
    unittest.main()
