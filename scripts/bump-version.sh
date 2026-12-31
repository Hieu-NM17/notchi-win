#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 <X.Y.Z[-prerelease]>" >&2
  exit 1
fi

NEW_VER="$1"
if [[ ! "$NEW_VER" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: '$NEW_VER' is not a valid SemVer version (expected X.Y.Z or X.Y.Z-prerelease)." >&2
  exit 1
fi

MAJOR="${BASH_REMATCH[1]}"
MINOR="${BASH_REMATCH[2]}"
PATCH="${BASH_REMATCH[3]}"
RC_NUM="${MAJOR},${MINOR},${PATCH},0"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

python3 - "$NEW_VER" "$RC_NUM" <<'PY'
import pathlib
import re
import sys

new_ver, rc_num = sys.argv[1], sys.argv[2]

cargo_path = pathlib.Path("Cargo.toml")
cargo_text = cargo_path.read_text(encoding="utf-8")
updated_cargo, count = re.subn(
    r'(\[workspace\.package\]\s*(?:[^\[]*\n)*?version\s*=\s*")[^"]+(")',
    rf'\g<1>{new_ver}\g<2>',
    cargo_text,
    count=1,
)
if count != 1:
    raise SystemExit("Error: failed to update [workspace.package].version in Cargo.toml")
cargo_path.write_text(updated_cargo, encoding="utf-8")

for rc_rel in (
    "crates/notchi-win/res/notchi-win.rc",
    "crates/notchi-hook/res/notchi-hook.rc",
):
    rc_path = pathlib.Path(rc_rel)
    text = rc_path.read_text(encoding="utf-8")
    text, c1 = re.subn(r'^(FILEVERSION\s+)[0-9,]+', rf'\g<1>{rc_num}', text, flags=re.M)
    text, c2 = re.subn(r'^(PRODUCTVERSION\s+)[0-9,]+', rf'\g<1>{rc_num}', text, flags=re.M)
    text, c3 = re.subn(r'(VALUE\s+"FileVersion",\s*")[^"]+\\0"', rf'\g<1>{new_ver}\\0"', text)
    text, c4 = re.subn(r'(VALUE\s+"ProductVersion",\s*")[^"]+\\0"', rf'\g<1>{new_ver}\\0"', text)
    if (c1, c2, c3, c4) != (1, 1, 1, 1):
        raise SystemExit(f"Error: failed to update version fields in {rc_rel}: {(c1, c2, c3, c4)}")
    rc_path.write_text(text, encoding="utf-8")

manifest_path = pathlib.Path("crates/notchi-win/res/notchi-win.manifest")
manifest_text = manifest_path.read_text(encoding="utf-8")
updated_manifest, mc = re.subn(
    r'(<assemblyIdentity[^>]*\bversion=")[0-9.]+(")',
    rf'\g<1>{rc_num.replace(",", ".")}\g<2>',
    manifest_text,
    count=1,
)
if mc != 1:
    raise SystemExit("Error: failed to update assemblyIdentity version in notchi-win.manifest")
manifest_path.write_text(updated_manifest, encoding="utf-8")

print(f"Updated Cargo.toml, .rc, and manifest version metadata to {new_ver} ({rc_num}).")
PY

cargo check --workspace

echo ""
echo "Version bumped to ${NEW_VER}."
echo "Commit and push to main to automatically trigger GitHub Actions Release v${NEW_VER}:"
echo "  git add Cargo.toml Cargo.lock crates/notchi-win/res/notchi-win.rc crates/notchi-hook/res/notchi-hook.rc"
echo "  git commit -m \"chore(release): bump version to ${NEW_VER}\""
echo "  git push origin main"
