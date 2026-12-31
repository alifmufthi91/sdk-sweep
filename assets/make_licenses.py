"""Collects the licenses of everything that is built into SDK Sweep in licenses.txt.
Run it in this folder after changing dependencies. It only reads what cargo has downloaded."""
import json
import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGETS = ["x86_64-pc-windows-msvc", "aarch64-apple-darwin", "x86_64-apple-darwin"]

run = lambda *args: subprocess.run(["cargo", *args], cwd=ROOT, capture_output=True, text=True, encoding="utf8", check=True).stdout
packages, used = {}, set()
for target in TARGETS:
    packages |= {p["id"]: p for p in json.loads(run("metadata", "--format-version", "1", "--filter-platform", target))["packages"]}
    # Only what ends up in the program, not what is needed to build or test it.
    tree = run("tree", "--edges", "normal,no-proc-macro", "--target", target, "--prefix", "none", "--format", "{p}", "-p", "sweep")
    used |= {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}

texts, plain = {}, []
for p in sorted(packages.values(), key=lambda p: (p["name"].lower(), p["version"])):
    if (p["name"], "v" + p["version"]) not in used or p["name"].startswith("sweep"):
        continue
    folder = pathlib.Path(p["manifest_path"]).parent
    label = f'{p["name"]} {p["version"]} ({p["license"] or "see below"})'
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(("license", "licence", "copying", "notice", "third_party", "unlicense")))
    files += sorted(f for f in (folder / "licenses").glob("*") if f.is_file()) if (folder / "licenses").is_dir() else []
    found = [f.read_text(encoding="utf8", errors="replace").replace("\r\n", "\n").strip() for f in files]
    for text in filter(None, found):
        texts.setdefault(text, []).append(label)
    if not any(found):
        plain.append(f'{label}  {p["repository"] or ""}'.rstrip())
line = "=" * 78
font = (ROOT / "assets/fonts/OFL.txt").read_text(encoding="utf8").strip()
out = ["SDK Sweep contains the following software and fonts. Thanks to everyone who made them.",
       f"{line}\nGeist and Geist Mono (SIL Open Font License 1.1)\n{line}\n\n{font}"]
for text, names in sorted(texts.items(), key=lambda t: (-len(t[1]), t[1][0].lower())):
    out.append(f"{line}\n" + "\n".join(dict.fromkeys(names)) + f"\n{line}\n\n{text}")
if plain:
    out.append(f"{line}\nThese come without a license file of their own. Their license is named here.\n{line}\n\n" + "\n".join(plain))
(ROOT / "assets/licenses.txt").write_text("\n\n\n".join(out) + "\n", encoding="utf8", newline="\n")
print(len(used), "packages,", len(texts), "texts,", len(plain), "without a file")
