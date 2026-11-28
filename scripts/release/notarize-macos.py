#!/usr/bin/env python3
"""Submit one signed archive and verify Apple's record for its exact bytes."""

import hashlib
import json
import subprocess
import sys
from pathlib import Path


def main() -> None:
    xcrun, archive, key, key_id, issuer = sys.argv[1:]
    auth = ["--key", key, "--key-id", key_id, "--issuer", issuer]

    def notary(command: str, *args: str) -> dict:
        output = subprocess.check_output(
            [xcrun, "notarytool", command, *args, *auth, "--output-format", "json"],
            timeout=1900,
        )
        return json.loads(output)

    digest = hashlib.sha256(Path(archive).read_bytes()).hexdigest()
    submitted = notary("submit", archive, "--wait", "--timeout", "30m")
    submission_id = submitted["id"]
    print(f"Apple notarization {submission_id} for SHA-256 {digest}", flush=True)
    info = notary("info", submission_id)
    # Apple returns the submission log as JSON.
    log = json.loads(subprocess.check_output(
        [xcrun, "notarytool", "log", submission_id, *auth], timeout=120,
    ))
    issues = log.get("issues") or []
    for issue in issues:
        print(f"{issue['severity']} {issue.get('path', '')} {issue['message']}", file=sys.stderr)
    if (
        submitted.get("status") != "Accepted"
        or info.get("id") != submission_id or info.get("status") != "Accepted"
        or log.get("jobId") != submission_id or log.get("sha256") != digest
        or any(issue["severity"] == "error" for issue in issues)
    ):
        sys.exit("Apple did not accept the exact signed archive")


if __name__ == "__main__":
    main()
