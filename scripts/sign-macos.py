"""Sign one staged Xoop.app with the pinned certificate, or verify its identity."""
import argparse
import hashlib
import platform
import re
import subprocess
import tarfile
from pathlib import Path
from tempfile import TemporaryDirectory

from release_keys import PINS, credentials

# Upstream SHA-256 values for the prebuilt rcodesign 0.29.0 archives.
ARCHIVES = {
    "arm64": ("aarch64", "d1a532150adaf90048260d76359261aa716abafc45c53c5dc18845029184334a"),
    "x86_64": ("x86_64", "14ef11bedd51a8d95eafd767939ae96d5900e5a61511bef75bb21db6e7c74140"),
}
VERSION = "0.29.0"


def signer(work):
    arch, digest = ARCHIVES[platform.machine()]
    name = f"apple-codesign-{VERSION}-{arch}-apple-darwin"
    archive = work / "tool.tar.gz"
    url = f"https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign/{VERSION}/{name}.tar.gz"
    subprocess.run(["/usr/bin/curl", "-qfsSL", "--proto", "=https", "--proto-redir", "=https",
                    "--max-time", "120", "--retry", "3", "-o", archive, url], check=True)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
        raise SystemExit("rcodesign archive digest mismatch")
    tool = work / "rcodesign"
    with tarfile.open(archive, "r:gz") as tar:
        member = tar.getmember(f"{name}/rcodesign")
        if not member.isfile():
            raise SystemExit("Invalid rcodesign archive")
        tool.write_bytes(tar.extractfile(member).read())
    tool.chmod(0o700)
    return tool


def sign(app, requirement):
    with credentials("macos.p12", "XOOP_MACOS_P12_BASE64", "XOOP_MACOS_P12_PASSWORD") as (key, password):
        with TemporaryDirectory(dir=app.parent, prefix=".codesign-") as directory:
            work = Path(directory)
            tool = signer(work)
            req = work / "requirement.bin"
            subprocess.run(["/usr/bin/csreq", "-r", "=" + requirement, "-b", req], check=True)
            # Encrypted PKCS#12 on disk. Send the decrypted PEM directly to
            # rcodesign via stdin. Never write an unencrypted key to disk.
            pem = subprocess.check_output(["/usr/bin/openssl", "pkcs12", "-in", key,
                                           "-passin", "stdin", "-nodes"], input=password)
            subprocess.run([tool, "--config-file", "/dev/null", "sign", "--timestamp-url", "none",
                            "--pem-file", "/dev/stdin", "--code-requirements-file", req, app],
                           input=pem, check=True)


def verify(app, requirement):
    codesign = "/usr/bin/codesign"
    subprocess.run([codesign, "--verify", "--strict", "--deep", "--all-architectures",
                    "-R=" + requirement, app], check=True)
    for arch in subprocess.check_output(["/usr/bin/lipo", "-archs", app / "Contents/MacOS/Xoop"],
                                        text=True).split():
        actual = subprocess.check_output([codesign, "--display", "--arch", arch, "-r-", app], text=True)
        if actual.strip() != "designated => " + requirement:
            raise SystemExit(f"Unexpected Xoop designated requirement for {arch}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    leaf = (PINS / "macos-leaf.sha1").read_text("ascii").strip()
    if not re.fullmatch("[0-9a-f]{40}", leaf):
        raise SystemExit("Invalid macOS certificate pin")
    requirement = f'identifier "app.loop.gpui" and certificate leaf = H"{leaf}"'
    if not args.verify_only:
        sign(args.app.resolve(), requirement)
    verify(args.app, requirement)
