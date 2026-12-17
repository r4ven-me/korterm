#!/usr/bin/env python3
"""Upload a verified release bundle to Forgejo without exposing credentials in argv."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import sys
import urllib.error
import urllib.parse
import urllib.request


def token_for_host(host):
    variables = {
        "git.r4ven.me": "FORGEJO_PUBLIC_TOKEN",
        "forgejo.r4ven.lan": "FORGEJO_TOKEN",
    }
    variable = variables.get(host.lower())
    if variable is None:
        raise ValueError("No credential mapping for FORGEJO_HOST")
    token = os.environ.get(variable, "")
    if not token or any(ord(char) < 33 or ord(char) > 126 for char in token):
        raise ValueError(f"Set {variable} to a valid repository-write API token")
    return token


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise RuntimeError("Forgejo API redirect refused")


class Forgejo:
    def __init__(self, host, repo, token):
        if not re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?", host):
            raise ValueError("Invalid FORGEJO_HOST (expected a hostname)")
        if not re.fullmatch(r"[A-Za-z0-9._-]+/[A-Za-z0-9._-]+", repo) or any(
            part in (".", "..") for part in repo.split("/")
        ):
            raise ValueError("Invalid repository (expected owner/name)")
        if not token or any(ord(char) < 33 or ord(char) > 126 for char in token):
            raise ValueError("Invalid repository-write API token")
        self.base = f"https://{host.lower()}/api/v1/repos/{repo}"
        self.token = token
        self.opener = urllib.request.build_opener(NoRedirect())

    def request(self, method, path, data=None, content_type="application/json", missing=False):
        request = urllib.request.Request(
            self.base + path, data=data, method=method,
            headers={"Authorization": f"token {self.token}", "Content-Type": content_type},
        )
        try:
            with self.opener.open(request, timeout=120) as response:
                body = response.read()
                return json.loads(body) if body else None
        except urllib.error.HTTPError as error:
            if missing and error.code == 404:
                return None
            raise RuntimeError(f"Forgejo {method} request failed (HTTP {error.code})") from None
        except urllib.error.URLError:
            raise RuntimeError("Forgejo connection failed") from None

    def json_request(self, method, path, payload):
        return self.request(method, path, json.dumps(payload).encode())

    def matching_asset(self, remote, asset):
        url = remote.get("browser_download_url", "")
        parsed = urllib.parse.urlsplit(url)
        origin = urllib.parse.urlsplit(self.base)
        if (parsed.scheme != "https" or parsed.netloc != origin.netloc
                or parsed.username or parsed.password or parsed.fragment):
            raise RuntimeError("Refusing asset download from an unexpected origin")
        expected_size = asset.stat().st_size
        if remote.get("size") != expected_size:
            return False
        local_hash = hashlib.sha256()
        with asset.open("rb") as source:
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                local_hash.update(chunk)
        request = urllib.request.Request(url, headers={"Authorization": f"token {self.token}"})
        digest = hashlib.sha256()
        size = 0
        try:
            with self.opener.open(request, timeout=120) as response:
                while chunk := response.read(min(1024 * 1024, expected_size - size + 1)):
                    size += len(chunk)
                    if size > expected_size:
                        return False
                    digest.update(chunk)
        except urllib.error.URLError:
            raise RuntimeError("Unable to verify existing release asset") from None
        return size == expected_size and digest.digest() == local_hash.digest()

    def find_draft(self, tag):
        # Some server versions omit drafts from the lookup-by-tag endpoint.
        page = 1
        while True:
            releases = self.request("GET", f"/releases?limit=50&page={page}")
            if not isinstance(releases, list):
                raise RuntimeError("Invalid release list returned by Forgejo")
            if not releases:
                return None
            matches = [release for release in releases if release.get("tag_name") == tag]
            if matches:
                if len(matches) != 1:
                    raise RuntimeError("Multiple releases for tag; inspect before retrying")
                return matches[0]
            page += 1

    def list_assets(self, release_id):
        assets = []
        page = 1
        while True:
            batch = self.request("GET", f"/releases/{release_id}/assets?limit=50&page={page}")
            if not isinstance(batch, list):
                raise RuntimeError("Invalid asset list returned by Forgejo")
            if not batch:
                return assets
            assets.extend(batch)
            page += 1

    def upload(self, release_id, asset):
        boundary = secrets.token_hex(24)
        body = (
            f'--{boundary}\r\nContent-Disposition: form-data; name="attachment"; '
            f'filename="{asset.name}"\r\nContent-Type: application/octet-stream\r\n\r\n'
        ).encode() + asset.read_bytes() + f"\r\n--{boundary}--\r\n".encode()
        self.request("POST", f"/releases/{release_id}/assets", body,
                     f"multipart/form-data; boundary={boundary}")


def publish(api, tag, notes, assets):
    # Never let the API silently create a tag at the repository's default branch.
    remote_tag = api.request("GET", "/tags/" + urllib.parse.quote(tag, safe=""))
    commit = remote_tag["commit"]["sha"]
    if not re.fullmatch(r"[0-9a-f]{40,64}", commit):
        raise RuntimeError("Invalid remote tag commit")
    release = api.request("GET", "/releases/tags/" + urllib.parse.quote(tag, safe=""), missing=True)
    if release is None:
        release = api.find_draft(tag)
    created = release is None
    if created:
        release = api.json_request("POST", "/releases", {
            "tag_name": tag, "target_commitish": commit, "name": tag, "body": notes, "draft": True,
            "prerelease": "-" in tag,
        })
    release_id = release["id"]
    if type(release_id) is not int or release_id <= 0:
        raise RuntimeError("Invalid release ID returned by Forgejo")
    pending = list(assets)
    if not created:
        existing = {}
        for remote in api.list_assets(release_id):
            name = remote["name"]
            if name in existing:
                raise RuntimeError("Duplicate asset names in release; inspect before retrying")
            existing[name] = remote
        pending = []
        # Check every collision before uploading anything; never delete or replace assets.
        for asset in assets:
            remote = existing.get(asset.name)
            if remote is None:
                pending.append(asset)
            elif not api.matching_asset(remote, asset):
                raise RuntimeError(f"Existing asset differs: {asset.name}; refusing to overwrite")
            else:
                print(f"Verified existing asset: {asset.name}")
    try:
        for asset in pending:
            api.upload(release_id, asset)
        if created:
            api.json_request("PATCH", f"/releases/{release_id}", {"draft": False})
        elif release.get("draft"):
            print(f"Draft {tag} completed; publish it manually after inspection.")
    except Exception:
        print(f"Upload incomplete for {tag}; rerun to add missing assets. No assets were deleted.", file=sys.stderr)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="validate API configuration only")
    parser.add_argument("--host", required=True)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--tag")
    parser.add_argument("--notes", type=Path)
    parser.add_argument("assets", nargs="*", type=Path)
    args = parser.parse_args()
    api = Forgejo(args.host, args.repo, token_for_host(args.host))
    if args.check:
        return
    if not args.tag or not args.notes or not args.assets:
        parser.error("--tag, --notes and assets are required for publication")
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z][0-9A-Za-z._-]*)?", args.tag):
        raise ValueError("Invalid release tag")
    for asset in args.assets:
        if asset.is_symlink() or not asset.is_file() or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9+._~-]*", asset.name):
            raise ValueError("Invalid release asset")
    publish(api, args.tag, args.notes.read_text(), args.assets)
    print(f"Release assets ready: https://{args.host}/{args.repo}/releases")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, RuntimeError, OSError, KeyError) as error:
        print(f"[release] ERROR: {error}", file=sys.stderr)
        sys.exit(1)
