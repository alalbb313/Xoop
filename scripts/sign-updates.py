"""Create or verify an Ed25519-signed release manifest using OpenSSL 3 or newer."""
import argparse
import hashlib
import re
import shutil
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from release_keys import PINS, credentials


def find_openssl():
    # /usr/bin/openssl on macOS is LibreSSL without pkeyutl -rawin.
    for path in (shutil.which("openssl"), "/opt/homebrew/opt/openssl@3/bin/openssl",
                 "/usr/local/opt/openssl@3/bin/openssl"):
        if path and Path(path).is_file():
            version = subprocess.check_output([path, "version"], text=True)
            match = re.match(r"OpenSSL (\d+)\.", version)
            if match and int(match.group(1)) >= 3:
                return path
    raise SystemExit("Install OpenSSL 3 or newer to sign or verify Ed25519 release manifests")


def assets(macos_arch):
    for arch in ([macos_arch] if macos_arch else ["arm64", "x86_64"]):
        for suffix in ("dmg", "pkg", "zip"):
            yield f"Xoop-macos-{arch}.{suffix}"
    if not macos_arch:
        for arch in ("arm64", "x86", "x86_64"):
            yield f"xoop-windows-{arch}-setup.exe"
            yield f"xoop-windows-{arch}-portable.zip"
            yield f"xoop-windows-{arch}.exe"
            yield f"xoop-linux-{arch}.deb"
            yield f"xoop-linux-{arch}"


def manifest(directory, tag, macos_arch):
    if re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        lines = [f"# Xoop release {tag}\n"]
    elif re.fullmatch(r"main-[0-9a-f]{40}", tag) and not macos_arch:
        # A signed CI build must never authorize a stable update, even if
        # Cargo.toml already contains the next release version.
        lines = [f"# Xoop main {tag[5:]}\n"]
    else:
        raise SystemExit("Expected vMAJOR.MINOR.PATCH or main-<full commit SHA>")
    for name in assets(macos_arch):
        path = directory / name
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise SystemExit(f"Missing or invalid package: {name}")
        digest = hashlib.sha256()
        with path.open("rb") as file:
            for chunk in iter(lambda: file.read(1024 * 1024), b""):
                digest.update(chunk)
        lines.append(f"{digest.hexdigest()}  {name}\n")
    return "".join(lines).encode("ascii")


def verify(sums, signature):
    public_key = bytes.fromhex((PINS / "update-ed25519.hex").read_text("ascii"))
    if len(public_key) != 32 or signature.stat().st_size != 64:
        raise SystemExit("Invalid Ed25519 key or signature length")
    # RFC 8410 SubjectPublicKeyInfo prefix for an Ed25519 public key.
    der = bytes.fromhex("302a300506032b6570032100") + public_key
    subprocess.run([find_openssl(), "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                    "-inkey", "/dev/stdin", "-in", sums, "-sigfile", signature],
                   input=der, check=True)


def sign(directory, data):
    with credentials("update.pem", "XOOP_UPDATE_KEY_BASE64", "XOOP_UPDATE_KEY_PASSWORD") as (key, password):
        with TemporaryDirectory(dir=directory, prefix=".manifest-") as work:
            sums = Path(work) / "SHA256SUMS"
            signature = Path(work) / "SHA256SUMS.sig"
            sums.write_bytes(data)
            subprocess.run([find_openssl(), "pkeyutl", "-sign", "-rawin", "-inkey", key,
                            "-passin", "stdin", "-in", sums, "-out", signature],
                           input=password, check=True)
            # The public key compiled into Xoop must verify the new signature
            # before either file can be included in the release.
            verify(sums, signature)
            for path in (sums, signature):
                path.replace(directory / path.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--macos-arch", choices=("arm64", "x86_64", "universal"),
                        help="Sign only a local macOS archive set")
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    data = manifest(args.directory, args.tag, args.macos_arch)
    if args.verify_only:
        sums = args.directory / "SHA256SUMS"
        verify(sums, args.directory / "SHA256SUMS.sig")
        if sums.read_bytes() != data:
            raise SystemExit("Release version, package set or package digest mismatch")
    else:
        sign(args.directory, data)
