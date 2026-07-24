from __future__ import annotations

import argparse
import copy
import gzip
import io
import os
from pathlib import Path
import tarfile
import tempfile


def normalize_sdist(path: Path, *, epoch: int) -> None:
    if epoch < 0:
        raise ValueError("epoch must be non-negative")

    temporary_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            prefix=f".{path.name}.",
            suffix=".tmp",
            dir=path.parent,
            delete=False,
        ) as raw_output:
            temporary_path = Path(raw_output.name)
            with tarfile.open(path, "r:gz") as source:
                with gzip.GzipFile(
                    filename="",
                    mode="wb",
                    fileobj=raw_output,
                    compresslevel=9,
                    mtime=epoch,
                ) as compressed:
                    with tarfile.open(
                        fileobj=compressed,
                        mode="w",
                        format=tarfile.PAX_FORMAT,
                    ) as target:
                        for member in sorted(source.getmembers(), key=lambda item: item.name):
                            normalized = copy.copy(member)
                            normalized.uid = 0
                            normalized.gid = 0
                            normalized.uname = ""
                            normalized.gname = ""
                            normalized.mtime = epoch
                            normalized.pax_headers = {}

                            payload = None
                            if member.isfile():
                                source_file = source.extractfile(member)
                                if source_file is None:
                                    raise ValueError(f"could not read archive member {member.name}")
                                payload = io.BytesIO(source_file.read())
                            target.addfile(normalized, payload)

        temporary_path.chmod(0o644)
        os.replace(temporary_path, path)
    finally:
        if temporary_path is not None:
            temporary_path.unlink(missing_ok=True)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Normalize gzip/tar metadata in Python source distributions"
    )
    parser.add_argument("paths", nargs="+", type=Path)
    parser.add_argument("--epoch", required=True, type=int)
    return parser


def main() -> int:
    args = build_parser().parse_args()
    for path in args.paths:
        normalize_sdist(path, epoch=args.epoch)
        print(f"normalized {path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
