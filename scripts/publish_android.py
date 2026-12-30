#!/usr/bin/env python3
"""Writes the update manifest for the signed APKs in `build/android/dist/`.

The manifest is read by the app at `https://dl.felineio.top/update.json`. It
lists every ABI the build produced, with the URL, size and SHA-256 of each file,
so the app can pick the small split for its own ABI, verify the bytes it
received and fall back to the universal APK when it has to.

By default this is a dry run: it only writes `dist/update.json` and prints what
it would upload. Pass `--upload` to put the APKs and the manifest on Cloudflare
R2; the credentials come from the environment and are never stored here:

    R2_ACCOUNT_ID        the R2 account id (host prefix of the S3 endpoint)
    R2_ACCESS_KEY_ID     an R2 S3 access key
    R2_SECRET_ACCESS_KEY its secret
    R2_BUCKET            the bucket that serves dl.felineio.top

`FELINE_DL_BASE_URL` (default https://dl.felineio.top) and `FELINE_DL_MIRRORS`
(comma separated) decide the URLs written into the manifest.
"""

import argparse
import datetime
import hashlib
import hmac
import json
import os
import sys
import urllib.parse
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DIST = os.path.join(ROOT, "build", "android", "dist")
NOTES = os.path.join(ROOT, "ui-android", "release-notes.txt")
DEFAULT_BASE = "https://dl.felineio.top"

# The file token Gradle writes (ABI underscored) back to Android's ABI name.
ABI_NAMES = {
    "arm64_v8a": "arm64-v8a",
    "armeabi_v7a": "armeabi-v7a",
    "x86": "x86",
    "x86_64": "x86_64",
    "universal": "universal",
}

CONTENT_TYPES = {"apk": "application/vnd.android.package-archive", "json": "application/json"}


def read_version():
    with open(os.path.join(ROOT, "VERSION"), "r", encoding="utf-8") as handle:
        return handle.read().strip()


def version_code(version):
    parts = [int(p) if p.isdigit() else 0 for p in version.split("-")[0].split(".")]
    parts += [0] * (3 - len(parts))
    return max(1, parts[0] * 10000 + parts[1] * 100 + parts[2])


def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 16), b""):
            digest.update(block)
    return digest.hexdigest()


def apk_files(dist, version):
    """Every release APK, keyed by Android ABI name."""
    prefix = "feline-%s-" % version
    found = {}
    for name in sorted(os.listdir(dist)):
        if not name.startswith(prefix) or not name.endswith(".apk"):
            continue
        token = name[len(prefix) : -len(".apk")]
        abi = ABI_NAMES.get(token)
        if abi is None:
            sys.stderr.write("skipping unknown ABI file: %s\n" % name)
            continue
        found[abi] = name
    return found


def build_manifest(dist, version, notes, bases):
    files = apk_files(dist, version)
    if not files:
        raise SystemExit("no signed APKs in %s for %s" % (os.path.abspath(dist), version))
    published = {}
    for abi, name in files.items():
        path = os.path.join(dist, name)
        entry = {
            "url": bases[0].rstrip("/") + "/" + name,
            "sha256": sha256_of(path),
            "size": os.path.getsize(path),
        }
        # One entry per mirror; the app walks them in order.
        mirrors = [b.rstrip("/") + "/" + name for b in bases[1:]]
        published[abi] = [entry] + [
            {"url": mirror, "sha256": entry["sha256"], "size": entry["size"]}
            for mirror in mirrors
        ]
    return {
        "version": version,
        "versionCode": version_code(version),
        "published": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "notes": notes,
        "files": published,
    }


def _hmac(key, text):
    return hmac.new(key, text.encode("utf-8"), hashlib.sha256).digest()


def put_r2(account, access, secret, bucket, key, body, content_type, cache_control):
    """PUT one object with an AWS Signature V4 that R2 accepts (region `auto`)."""
    host = "%s.r2.cloudflarestorage.com" % account
    path = "/" + urllib.parse.quote("%s/%s" % (bucket, key), safe="/-_.~")
    url = "https://" + host + path
    now = datetime.datetime.now(datetime.timezone.utc)
    stamp = now.strftime("%Y%m%d")
    moment = now.strftime("%Y%m%dT%H%M%SZ")
    payload_hash = hashlib.sha256(body).hexdigest()
    headers = {
        "host": host,
        "x-amz-content-sha256": payload_hash,
        "x-amz-date": moment,
        "content-type": content_type,
        "cache-control": cache_control,
    }
    signed = ";".join(sorted(headers))
    canonical = "\n".join(
        [
            "PUT",
            path,
            "",
            "".join("%s:%s\n" % (k, headers[k]) for k in sorted(headers)),
            signed,
            payload_hash,
        ]
    )
    scope = "%s/auto/s3/aws4_request" % stamp
    to_sign = "\n".join(
        [
            "AWS4-HMAC-SHA256",
            moment,
            scope,
            hashlib.sha256(canonical.encode("utf-8")).hexdigest(),
        ]
    )
    key_bytes = _hmac(_hmac(_hmac(_hmac(b"AWS4" + secret.encode(), stamp), "auto"), "s3"), "aws4_request")
    signature = hmac.new(key_bytes, to_sign.encode("utf-8"), hashlib.sha256).hexdigest()
    authorization = "AWS4-HMAC-SHA256 Credential=%s/%s, SignedHeaders=%s, Signature=%s" % (
        access,
        scope,
        signed,
        signature,
    )

    request = urllib.request.Request(url, data=body, method="PUT")
    request.add_header("Host", host)
    request.add_header("x-amz-content-sha256", payload_hash)
    request.add_header("x-amz-date", moment)
    request.add_header("Content-Type", content_type)
    request.add_header("Cache-Control", cache_control)
    request.add_header("Authorization", authorization)
    with urllib.request.urlopen(request, timeout=60) as response:
        if response.status not in (200, 201):
            raise SystemExit("%s answered %s" % (url, response.status))


def upload(manifest, dist):
    account = os.environ.get("R2_ACCOUNT_ID")
    access = os.environ.get("R2_ACCESS_KEY_ID")
    secret = os.environ.get("R2_SECRET_ACCESS_KEY")
    bucket = os.environ.get("R2_BUCKET")
    missing = [
        name
        for name, value in [
            ("R2_ACCOUNT_ID", account),
            ("R2_ACCESS_KEY_ID", access),
            ("R2_SECRET_ACCESS_KEY", secret),
            ("R2_BUCKET", bucket),
        ]
        if not value
    ]
    if missing:
        raise SystemExit("missing environment: %s" % ", ".join(missing))

    files = apk_files(dist, manifest["version"])
    for name in sorted(files.values()):
        path = os.path.join(dist, name)
        with open(path, "rb") as handle:
            body = handle.read()
        print("uploading %s (%d bytes)" % (name, len(body)))
        # The file name carries the version, so the bytes never change.
        put_r2(account, access, secret, bucket, name, body, CONTENT_TYPES["apk"],
               "public, max-age=31536000, immutable")

    body = json.dumps(manifest, indent=2, ensure_ascii=False).encode("utf-8")
    print("uploading update.json")
    put_r2(account, access, secret, bucket, "update.json", body, CONTENT_TYPES["json"], "no-cache")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upload", action="store_true", help="publish to Cloudflare R2")
    parser.add_argument("--notes", default=None, help="release notes shown in the app")
    parser.add_argument("--base", default=os.environ.get("FELINE_DL_BASE_URL", DEFAULT_BASE))
    parser.add_argument("--mirror", action="append", default=None,
                        help="extra download base URL (repeatable)")
    args = parser.parse_args()

    dist = os.path.abspath(DIST)
    if not os.path.isdir(dist):
        raise SystemExit("no dist directory: %s" % dist)

    notes = args.notes
    if notes is None and os.path.isfile(NOTES):
        with open(NOTES, "r", encoding="utf-8") as handle:
            notes = handle.read().strip()
    notes = (notes or "").strip()

    bases = [args.base]
    mirrors = args.mirror
    if mirrors is None:
        raw = os.environ.get("FELINE_DL_MIRRORS", "")
        mirrors = [part.strip() for part in raw.split(",") if part.strip()]
    bases += mirrors

    manifest = build_manifest(dist, read_version(), notes, bases)
    target = os.path.join(dist, "update.json")
    with open(target, "w", encoding="utf-8") as handle:
        json.dump(manifest, handle, indent=2, ensure_ascii=False)
        handle.write("\n")

    print("wrote %s" % target)
    for abi, entries in manifest["files"].items():
        entry = entries[0]
        print("  %-12s %s  %d bytes  sha256 %s" % (abi, entry["url"].rsplit("/", 1)[-1],
                                                   entry["size"], entry["sha256"][:16] + "…"))

    if args.upload:
        upload(manifest, dist)
        print("published; the app now sees %s" % manifest["version"])
    else:
        print("dry run: nothing was uploaded (pass --upload with R2 credentials)")


if __name__ == "__main__":
    main()
