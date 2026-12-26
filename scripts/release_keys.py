"""Private release inputs. Never install a signing identity in a user's keychain."""
import base64
import os
import stat
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
PINS = ROOT / "assets/signing"
LOCAL = ROOT / ".local/release-signing"


@contextmanager
def credentials(filename, key_var, password_var):
    # The CI signer is the only step given these two variables. Do not pass
    # either of them to any subprocess, put the password in argv or log it.
    encoded = os.environ.pop(key_var, "")
    password = os.environ.pop(password_var, "")
    if os.environ.get("GITHUB_ACTIONS") == "true" or encoded or password:
        if not encoded or not password:
            raise SystemExit(f"Both {key_var} and {password_var} are required")
        with TemporaryDirectory(dir=ROOT, prefix=".xoop-key-") as directory:
            key = Path(directory) / filename
            with key.open("xb") as file:
                os.fchmod(file.fileno(), 0o600)
                file.write(base64.b64decode("".join(encoded.split()), validate=True))
            yield key, password.encode() + b"\n"
    else:
        key = LOCAL / filename
        password_file = key.with_suffix(".password")
        for path in (LOCAL, key, password_file):
            if path.is_symlink() or not path.exists():
                raise SystemExit(f"Missing release credentials: {path}")
            mode = path.stat()
            if mode.st_uid != os.getuid() or stat.S_IMODE(mode.st_mode) & 0o077:
                raise SystemExit(f"Release credentials must be owner-only: {path}")
        yield key, password_file.read_bytes()
