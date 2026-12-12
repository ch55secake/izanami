"""Select a release tag from squash commits since the last stable release."""
import re
import subprocess


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def next_tag():
    tags = git("tag", "--merged", "HEAD", "--sort=-version:refname").splitlines()
    last = next((t for t in tags if re.fullmatch(r"v\d+\.\d+\.\d+", t)), None)
    if not last:
        return "v0.1.0"

    major, minor, patch = map(int, last[1:].split("."))
    log = git("log", "--first-parent", "--format=%s", f"{last}..HEAD")
    if re.search(r"^\w+(?:\(.+?\))?!: ", log, re.M):
        return f"v{major + 1}.0.0"
    if re.search(r"^feat(?:\(.+?\))?: ", log, re.M):
        return f"v{major}.{minor + 1}.0"
    if re.search(r"^(fix|perf)(?:\(.+?\))?: ", log, re.M):
        return f"v{major}.{minor}.{patch + 1}"
    return ""


print(f"tag={next_tag()}")
