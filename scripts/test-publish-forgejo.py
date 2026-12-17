#!/usr/bin/env python3
"""Offline regression tests for Forgejo publishing."""
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location("publisher", Path(__file__).with_name("publish-forgejo.py"))
publisher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publisher)


class PublishTests(unittest.TestCase):
    def test_tokens_are_selected_by_host(self):
        with patch.dict(publisher.os.environ, {
            "FORGEJO_PUBLIC_TOKEN": "public-test-token",
            "FORGEJO_TOKEN": "internal-test-token",
        }, clear=True):
            self.assertEqual(publisher.token_for_host("git.r4ven.me"), "public-test-token")
            self.assertEqual(publisher.token_for_host("forgejo.r4ven.lan"), "internal-test-token")
            self.assertEqual(publisher.token_for_host("GIT.R4VEN.ME"), "public-test-token")
            with self.assertRaisesRegex(ValueError, "No credential mapping"):
                publisher.token_for_host("example.com")

    def test_missing_token_never_falls_back(self):
        for host, required, other in [
            ("git.r4ven.me", "FORGEJO_PUBLIC_TOKEN", "FORGEJO_TOKEN"),
            ("forgejo.r4ven.lan", "FORGEJO_TOKEN", "FORGEJO_PUBLIC_TOKEN"),
        ]:
            for value in ("", "invalid\ntoken"):
                with self.subTest(host=host, value=value):
                    with patch.dict(publisher.os.environ, {other: "other-token", required: value}, clear=True):
                        with self.assertRaisesRegex(ValueError, required):
                            publisher.token_for_host(host)
            with patch.dict(publisher.os.environ, {other: "other-token"}, clear=True):
                with self.assertRaisesRegex(ValueError, required):
                    publisher.token_for_host(host)

    def api(self, existing=None):
        api = Mock()
        api.request.side_effect = [{"commit": {"sha": "a" * 40}}, existing]
        api.json_request.return_value = {"id": 7}
        return api

    def test_draft_then_upload_then_publish(self):
        api = self.api()
        assets = [Path("package.deb"), Path("package.deb.asc"), Path("SHA256SUMS")]
        publisher.publish(api, "v1.2.3", "notes", assets)
        calls = api.method_calls
        self.assertEqual(calls[2].args[2]["draft"], True)
        self.assertEqual(calls[2].args[2]["target_commitish"], "a" * 40)
        self.assertEqual(calls[-1].args, ("PATCH", "/releases/7", {"draft": False}))
        self.assertEqual(api.upload.call_count, 3)

    def test_existing_release_is_not_modified(self):
        api = self.api({"id": 7})
        with self.assertRaisesRegex(RuntimeError, "already exists"):
            publisher.publish(api, "v1.2.3", "notes", [])
        api.json_request.assert_not_called()
        api.upload.assert_not_called()

    def test_failed_upload_stays_draft(self):
        api = self.api()
        api.upload.side_effect = RuntimeError("upload failed")
        with self.assertRaisesRegex(RuntimeError, "upload failed"):
            publisher.publish(api, "v1.2.3", "notes", [Path("package.deb")])
        self.assertEqual(api.json_request.call_count, 1)

    def test_missing_tag_aborts(self):
        api = self.api()
        api.request.side_effect = RuntimeError("HTTP 404")
        with self.assertRaises(RuntimeError):
            publisher.publish(api, "v1.2.3", "notes", [])
        api.json_request.assert_not_called()

    def test_prerelease(self):
        api = self.api()
        publisher.publish(api, "v1.2.3-rc1", "notes", [])
        self.assertTrue(api.json_request.call_args_list[0].args[2]["prerelease"])

    def test_invalid_config(self):
        for host, repo, token in [("example.com/path", "apps/test", "token"),
                                  ("example.com", "../test", "token"),
                                  ("example.com", "apps/test", ""),
                                  ("example.com", "apps/test", "token\nInjected: yes")]:
            with self.assertRaises(ValueError):
                publisher.Forgejo(host, repo, token)

    def test_redirect_refused(self):
        with self.assertRaisesRegex(RuntimeError, "redirect refused"):
            publisher.NoRedirect().redirect_request(None, None, 302, "", {}, "https://example.com")


if __name__ == "__main__":
    unittest.main()
