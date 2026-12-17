#!/usr/bin/env python3
"""Offline regression tests for Forgejo publishing."""
import importlib.util
import io
import tempfile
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
        api.find_draft.return_value = None
        return api

    def test_draft_then_upload_then_publish(self):
        api = self.api()
        assets = [Path("package.deb"), Path("package.deb.asc"), Path("SHA256SUMS")]
        publisher.publish(api, "v1.2.3", "notes", assets)
        calls = api.method_calls
        creation = api.json_request.call_args_list[0]
        self.assertEqual(creation.args[2]["draft"], True)
        self.assertEqual(creation.args[2]["target_commitish"], "a" * 40)
        self.assertEqual(calls[-1].args, ("PATCH", "/releases/7", {"draft": False}))
        self.assertEqual(api.upload.call_count, 3)

    def test_existing_release_uploads_only_missing(self):
        api = self.api({"id": 7, "draft": False})
        remote = {"name": "package.deb"}
        api.list_assets.return_value = [remote]
        api.matching_asset.return_value = True
        publisher.publish(api, "v1.2.3", "notes", [Path("package.deb"), Path("package.deb.asc")])
        api.matching_asset.assert_called_once_with(remote, Path("package.deb"))
        api.upload.assert_called_once_with(7, Path("package.deb.asc"))
        api.json_request.assert_not_called()

    def test_conflict_aborts_before_uploading_missing_files(self):
        api = self.api({"id": 7})
        api.list_assets.return_value = [{"name": "package.deb"}]
        api.matching_asset.return_value = False
        with self.assertRaisesRegex(RuntimeError, "differs"):
            publisher.publish(api, "v1.2.3", "notes", [Path("missing.asc"), Path("package.deb")])
        api.upload.assert_not_called()
        api.json_request.assert_not_called()

    def test_existing_draft_is_not_published(self):
        api = self.api({"id": 7, "draft": True})
        api.list_assets.return_value = []
        publisher.publish(api, "v1.2.3", "notes", [Path("package.deb")])
        api.upload.assert_called_once()
        api.json_request.assert_not_called()

    def test_complete_release_is_noop(self):
        api = self.api({"id": 7})
        api.list_assets.return_value = [{"name": "package.deb"}]
        api.matching_asset.return_value = True
        publisher.publish(api, "v1.2.3", "notes", [Path("package.deb")])
        api.upload.assert_not_called()
        api.json_request.assert_not_called()

    def test_hidden_draft_is_resumed(self):
        api = self.api()
        api.find_draft.return_value = {"id": 7, "draft": True}
        api.list_assets.return_value = []
        publisher.publish(api, "v1.2.3", "notes", [Path("package.deb")])
        api.upload.assert_called_once_with(7, Path("package.deb"))
        api.json_request.assert_not_called()

    def test_draft_lookup_pagination(self):
        api = publisher.Forgejo("example.com", "apps/test", "fake-token")
        draft = {"id": 7, "tag_name": "v1.2.3", "draft": True}
        api.request = Mock(side_effect=[[{"tag_name": "v1.2.2"}], [draft]])
        self.assertEqual(api.find_draft("v1.2.3"), draft)
        self.assertIn("page=2", api.request.call_args.args[1])

    def test_asset_pagination(self):
        api = publisher.Forgejo("example.com", "apps/test", "fake-token")
        api.request = Mock(side_effect=[[{"name": "one"}], [{"name": "two"}], []])
        self.assertEqual(len(api.list_assets(7)), 2)
        self.assertIn("page=3", api.request.call_args.args[1])

    def test_asset_bytes_and_download_origin(self):
        api = publisher.Forgejo("example.com", "apps/test", "fake-token")
        api.opener = Mock()
        with tempfile.TemporaryDirectory() as directory:
            asset = Path(directory) / "package.deb"
            asset.write_bytes(b"abc")
            remote = {"size": 3, "browser_download_url": "https://example.com/attachments/123"}
            for content, expected in [(b"abc", True), (b"abd", False), (b"abcd", False), (b"ab", False)]:
                api.opener.open.return_value = io.BytesIO(content)
                self.assertEqual(api.matching_asset(remote, asset), expected)
            for url in ["https://other.example/file", "http://example.com/file", "https://user@example.com/file"]:
                api.opener.reset_mock()
                with self.assertRaisesRegex(RuntimeError, "unexpected origin"):
                    api.matching_asset(dict(remote, browser_download_url=url), asset)
                api.opener.open.assert_not_called()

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
