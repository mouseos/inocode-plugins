"""Packs the built inocode-cef and the CEF files it runs with into the
archive the manifest's `binaries` names, and prints its SHA-256.

    python plugins/cef-browser/package.py <target-folder> <archive.zip>

<target-folder> is cargo's output folder (for example target/release),
where the build of cef-dll-sys copies the CEF files beside the program.
"""

import hashlib
import pathlib
import sys
import zipfile

KEPT_SUFFIXES = {".dll", ".so", ".pak", ".bin", ".dat", ".json", ".html"}
LEFT_OUT = {"archive.json"}


def main() -> None:
    folder = pathlib.Path(sys.argv[1])
    archive = pathlib.Path(sys.argv[2])
    program = next(
        path for path in (folder / "inocode-cef.exe", folder / "inocode-cef") if path.is_file()
    )
    files = [program]
    for path in sorted(folder.iterdir()):
        if path.is_file() and path.suffix in KEPT_SUFFIXES and path.name not in LEFT_OUT:
            files.append(path)
        elif path.name.startswith("libcef") and path.suffix not in {".lib"} and path.is_file():
            files.append(path)
    files += sorted((folder / "locales").glob("*.pak"))
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as out:
        for path in dict.fromkeys(files):
            out.write(path, path.relative_to(folder).as_posix())
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    print(f"{archive} {archive.stat().st_size} bytes sha256 {digest}")


if __name__ == "__main__":
    main()
