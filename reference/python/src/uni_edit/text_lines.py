from __future__ import annotations

from collections.abc import Iterator


def iter_text_line_spans(text: str) -> Iterator[tuple[int, int]]:
    """Yield CRLF/LF/CR logical line spans without copying their text."""
    start = 0
    index = 0
    while index < len(text):
        char = text[index]
        if char not in {"\r", "\n"}:
            index += 1
            continue
        if char == "\r" and index + 1 < len(text) and text[index + 1] == "\n":
            end = index + 2
        else:
            end = index + 1
        yield start, end
        start = end
        index = end
    if start < len(text):
        yield start, len(text)


def iter_text_line_parts(text: str) -> Iterator[tuple[str, str]]:
    """Split text only on CRLF, LF, or CR while preserving each terminator."""
    for start, end in iter_text_line_spans(text):
        newline_start = end
        if text[max(start, end - 2) : end] == "\r\n":
            newline_start = end - 2
        elif text[end - 1 : end] in {"\r", "\n"}:
            newline_start = end - 1
        yield text[start:newline_start], text[newline_start:end]


def split_text_line_parts(text: str) -> list[tuple[str, str]]:
    """Return CRLF/LF/CR logical line bodies and their terminators."""
    return list(iter_text_line_parts(text))


def split_text_lines(text: str) -> list[str]:
    """Return CRLF/LF/CR logical lines with their original terminators."""
    return [content + newline for content, newline in iter_text_line_parts(text)]
