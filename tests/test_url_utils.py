"""Unit tests for URL/SN normalization and Cookie parsing."""

import unittest

from ani_gamer_client import DEFAULT_URL
from ani_gamer_client.url_utils import (
    extract_sn,
    normalize_target_url,
    parse_cookie_input,
)


class TestUrlUtils(unittest.TestCase):
    def test_extract_sn(self) -> None:
        self.assertEqual(extract_sn("53391"), "53391")
        self.assertEqual(extract_sn("sn=53391"), "53391")
        self.assertEqual(
            extract_sn("https://ani.gamer.com.tw/animeVideo.php?sn=53391"),
            "53391",
        )
        self.assertIsNone(extract_sn("https://ani.gamer.com.tw/"))

    def test_normalize_target_url(self) -> None:
        self.assertEqual(normalize_target_url(""), DEFAULT_URL)
        self.assertEqual(
            normalize_target_url("53391"),
            "https://ani.gamer.com.tw/animeVideo.php?sn=53391",
        )
        self.assertEqual(
            normalize_target_url("sn=53391"),
            "https://ani.gamer.com.tw/animeVideo.php?sn=53391",
        )
        self.assertEqual(
            normalize_target_url("http://ani.gamer.com.tw/animeVideo.php?sn=53391&extra=1"),
            "https://ani.gamer.com.tw/animeVideo.php?sn=53391",
        )
        self.assertEqual(
            normalize_target_url("ani.gamer.com.tw/animeVideo.php?sn=53391"),
            "https://ani.gamer.com.tw/animeVideo.php?sn=53391",
        )
        self.assertEqual(
            normalize_target_url("https://user.gamer.com.tw/login.php"),
            "https://user.gamer.com.tw/login.php",
        )

    def test_normalize_rejects_unknown_domain(self) -> None:
        with self.assertRaises(ValueError):
            normalize_target_url("https://example.com/animeVideo.php?sn=53391")

    def test_parse_cookie_header_string(self) -> None:
        cookies = parse_cookie_input("Cookie: BAHAID=myuser; BAHARUNE=abc123; empty=")
        self.assertEqual(len(cookies), 3)
        self.assertEqual(cookies[0].name, "BAHAID")
        self.assertEqual(cookies[0].value, "myuser")
        self.assertEqual(cookies[0].domain, ".gamer.com.tw")
        self.assertEqual(cookies[1].name, "BAHARUNE")
        self.assertEqual(cookies[1].value, "abc123")

    def test_parse_cookie_json_list(self) -> None:
        raw = '[{"name": "BAHAID", "value": "u1", "domain": ".gamer.com.tw", "path": "/", "secure": true}]'
        cookies = parse_cookie_input(raw)
        self.assertEqual(len(cookies), 1)
        self.assertEqual(cookies[0].name, "BAHAID")
        self.assertEqual(cookies[0].value, "u1")
        self.assertTrue(cookies[0].secure)


if __name__ == "__main__":
    unittest.main()
