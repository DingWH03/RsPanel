#!/usr/bin/env python3
"""Check relative Markdown links (paths and heading anchors) in the repository.

Only Python standard library is required. External URLs, mailto/tel links and
links inside fenced code blocks or inline code are ignored.
"""
from __future__ import annotations

import os
import re
import sys
import unicodedata
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SKIP_DIRS = {".git", "node_modules", "target", "dist", "build", ".venv"}

FENCE_RE = re.compile(r"```.*?```|~~~.*?~~~", re.DOTALL)
INLINE_CODE_RE = re.compile(r"`[^`\n]*`")
LINK_RE = re.compile(r"\[[^\]]*\]\(([^)\s]+)(?:\s+[^)]*)?\)")
HEADING_RE = re.compile(r"^(#{1,6})\s+(.*?)\s*#*\s*$", re.MULTILINE)
EXTERNAL_PREFIXES = ("http://", "https://", "mailto:", "tel:", "data:", "ftp://")


def slugify(text: str) -> str:
    text = re.sub(r"`[^`]*`", "", text)
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = text.strip().lower()
    out = []
    for ch in text:
        if ch in (" ", "\t"):
            out.append("-")
        elif ch in "-_" or ch.isalnum():
            out.append(ch)
        # other punctuation is dropped
    slug = "".join(out)
    slug = re.sub(r"-{2,}", "-", slug).strip("-")
    return slug


def anchors_for(text: str) -> set[str]:
    text = FENCE_RE.sub("", text)
    counts: dict[str, int] = {}
    anchors: set[str] = set()
    for m in HEADING_RE.finditer(text):
        base = slugify(m.group(2))
        count = counts.get(base, 0)
        anchors.add(base if count == 0 else f"{base}-{count}")
        counts[base] = count + 1
    return anchors


def strip_code(text: str) -> str:
    text = FENCE_RE.sub("", text)
    return INLINE_CODE_RE.sub("", text)


def collect_markdown() -> list[Path]:
    files: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(ROOT):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        for name in filenames:
            if name.endswith(".md"):
                files.append(Path(dirpath) / name)
    return sorted(files)


def main() -> int:
    files = collect_markdown()
    anchor_cache: dict[Path, set[str]] = {}
    errors: list[str] = []

    def anchors(path: Path) -> set[str]:
        if path not in anchor_cache:
            anchor_cache[path] = anchors_for(path.read_text(encoding="utf-8"))
        return anchor_cache[path]

    for md in files:
        rel = md.relative_to(ROOT)
        text = md.read_text(encoding="utf-8")
        cleaned = strip_code(text)
        for m in LINK_RE.finditer(cleaned):
            raw = m.group(1).strip()
            if not raw or raw.startswith(EXTERNAL_PREFIXES):
                continue
            target, _, fragment = raw.partition("#")
            target = target.strip()
            if target:
                # resolve relative to the file; absolute paths are treated from repo root
                resolved = (ROOT / target.lstrip("/")) if target.startswith("/") else (md.parent / target)
                resolved = Path(os.path.normpath(resolved))
                if not resolved.exists():
                    errors.append(f"{rel}: missing link target '{raw}' -> {resolved.relative_to(ROOT) if resolved.is_relative_to(ROOT) else resolved}")
                    continue
                if resolved.is_dir():
                    errors.append(f"{rel}: link points to a directory, not a document: '{raw}'")
                    continue
                target_path = resolved
            else:
                target_path = md
            if fragment:
                frag = fragment.lower()
                if target_path.suffix.lower() == ".md":
                    if frag not in anchors(target_path):
                        errors.append(f"{rel}: missing anchor '#{fragment}' in '{raw}'")

    print(f"checked {len(files)} markdown files; {len(errors)} problem(s)")
    for e in errors:
        print("ERROR:", e)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
