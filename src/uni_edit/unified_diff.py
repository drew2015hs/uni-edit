from __future__ import annotations

from dataclasses import dataclass, replace
import re
from typing import Literal


MAX_PATCH_BYTES = 4 * 1024 * 1024
MAX_PATCH_LINES = 100_000
MAX_HUNK_NUMBER_DIGITS = 18
NO_NEWLINE_MARKER = r"\ No newline at end of file"
NEWLINE_CHARS = {
    "lf": "\n",
    "crlf": "\r\n",
    "cr": "\r",
}

_HUNK_HEADER = re.compile(
    r"^@@ -(?P<old_start>0|[1-9][0-9]*)"
    r"(?:,(?P<old_count>0|[1-9][0-9]*))?"
    r" \+(?P<new_start>0|[1-9][0-9]*)"
    r"(?:,(?P<new_count>0|[1-9][0-9]*))?"
    r" @@(?: .*)?$"
)

_UNSUPPORTED_PREFIXES = (
    "old mode ",
    "new mode ",
    "new file mode ",
    "deleted file mode ",
    "similarity index ",
    "dissimilarity index ",
    "rename from ",
    "rename to ",
    "copy from ",
    "copy to ",
    "Binary files ",
    "GIT binary patch",
)


class UnifiedDiffError(ValueError):
    """A stable, integration-friendly rejection from strict patch handling."""

    def __init__(self, message: str, *, code: str = "invalid_patch") -> None:
        super().__init__(message)
        self.code = code


@dataclass(frozen=True, slots=True)
class PatchLine:
    kind: Literal[" ", "-", "+"]
    text: str
    no_newline: bool = False


@dataclass(frozen=True, slots=True)
class Hunk:
    old_start: int
    old_count: int
    new_start: int
    new_count: int
    lines: tuple[PatchLine, ...]


@dataclass(frozen=True, slots=True)
class UnifiedPatch:
    old_label: str | None
    new_label: str | None
    hunks: tuple[Hunk, ...]


@dataclass(frozen=True, slots=True)
class PatchApplication:
    text: str
    hunk_count: int
    added_lines: int
    removed_lines: int
    context_lines: int


@dataclass(frozen=True, slots=True)
class _SourceLine:
    text: str
    newline: str


def parse_unified_diff(patch_text: str) -> UnifiedPatch:
    """Parse exactly one ordinary unified-diff file section.

    Header labels are retained for diagnostics only. A caller-supplied target
    path remains authoritative.
    """

    try:
        patch_bytes = len(patch_text.encode("utf-8"))
    except UnicodeEncodeError as error:
        raise UnifiedDiffError("patch must be valid Unicode text") from error
    if patch_bytes > MAX_PATCH_BYTES:
        raise UnifiedDiffError(
            f"patch exceeds {MAX_PATCH_BYTES} UTF-8 bytes",
            code="patch_too_large",
        )

    physical_lines = _split_patch_lines(patch_text)
    if len(physical_lines) > MAX_PATCH_LINES:
        raise UnifiedDiffError(
            f"patch exceeds {MAX_PATCH_LINES} protocol lines",
            code="patch_too_large",
        )
    if not physical_lines:
        raise UnifiedDiffError("patch is empty")

    has_git_prelude = physical_lines[0].startswith("diff --git ")
    index = _consume_optional_git_prelude(physical_lines)
    if index >= len(physical_lines):
        raise UnifiedDiffError("patch ended before file headers")

    old_label: str | None = None
    new_label: str | None = None
    if physical_lines[index].startswith("@@ "):
        if has_git_prelude:
            raise UnifiedDiffError("Git patch prelude requires '--- ' and '+++ ' file headers")
    else:
        _reject_unsupported_metadata(physical_lines[index])
        if not physical_lines[index].startswith("--- "):
            raise UnifiedDiffError("patch must begin with an '--- ' file header or a hunk")
        if index + 1 >= len(physical_lines) or not physical_lines[index + 1].startswith("+++ "):
            raise UnifiedDiffError("patch requires a '+++ ' file header after '--- '")

        old_label = physical_lines[index][4:]
        new_label = physical_lines[index + 1][4:]
        if not old_label or not new_label:
            raise UnifiedDiffError("patch file headers require non-empty labels")
        if _header_path(old_label) == "/dev/null" or _header_path(new_label) == "/dev/null":
            raise UnifiedDiffError(
                "file creation and deletion patches are not supported",
                code="unsupported_patch_operation",
            )
        index += 2

    hunks: list[Hunk] = []
    while index < len(physical_lines):
        line = physical_lines[index]
        _reject_unsupported_metadata(line)
        if line.startswith("--- ") or line.startswith("diff --git "):
            raise UnifiedDiffError(
                "multiple file sections are not supported",
                code="unsupported_patch_operation",
            )

        header_match = _HUNK_HEADER.fullmatch(line)
        if header_match is None:
            raise UnifiedDiffError(f"expected hunk header at patch line {index + 1}")

        old_start = _parse_hunk_number(
            header_match.group("old_start"), "old start", index + 1
        )
        old_count = _count_or_default(
            header_match.group("old_count"), "old count", index + 1
        )
        new_start = _parse_hunk_number(
            header_match.group("new_start"), "new start", index + 1
        )
        new_count = _count_or_default(
            header_match.group("new_count"), "new count", index + 1
        )
        _validate_hunk_range("old", old_start, old_count, index + 1)
        _validate_hunk_range("new", new_start, new_count, index + 1)
        if old_count == 0 and new_count == 0:
            raise UnifiedDiffError(f"empty hunk at patch line {index + 1}")

        index += 1
        body: list[PatchLine] = []
        old_seen = 0
        new_seen = 0
        changed = False
        while index < len(physical_lines):
            body_line = physical_lines[index]
            if body_line == NO_NEWLINE_MARKER:
                if not body or body[-1].no_newline:
                    raise UnifiedDiffError(
                        f"misplaced no-newline marker at patch line {index + 1}"
                    )
                body[-1] = replace(body[-1], no_newline=True)
                index += 1
                continue

            if old_seen == old_count and new_seen == new_count:
                break
            if body_line.startswith("@@ "):
                raise UnifiedDiffError(
                    f"hunk at patch line {index + 1} began before declared counts were satisfied"
                )
            if body_line.startswith("diff --git "):
                raise UnifiedDiffError(
                    f"file header at patch line {index + 1} interrupted a hunk",
                    code="unsupported_patch_operation",
                )
            _reject_unsupported_metadata(body_line)
            if not body_line or body_line[0] not in {" ", "-", "+"}:
                raise UnifiedDiffError(f"invalid hunk body at patch line {index + 1}")

            kind_char = body_line[0]
            kind: Literal[" ", "-", "+"]
            if kind_char == " ":
                kind = " "
                old_seen += 1
                new_seen += 1
            elif kind_char == "-":
                kind = "-"
                old_seen += 1
                changed = True
            else:
                kind = "+"
                new_seen += 1
                changed = True

            if old_seen > old_count or new_seen > new_count:
                raise UnifiedDiffError(
                    f"hunk body exceeds declared counts at patch line {index + 1}"
                )
            body.append(PatchLine(kind=kind, text=body_line[1:]))
            index += 1

        if old_seen != old_count or new_seen != new_count:
            raise UnifiedDiffError(
                "hunk ended before declared counts were satisfied "
                f"(old {old_seen}/{old_count}, new {new_seen}/{new_count})"
            )
        if not changed:
            raise UnifiedDiffError(
                f"hunk ending at patch line {index} contains no additions or removals"
            )
        hunks.append(
            Hunk(
                old_start=old_start,
                old_count=old_count,
                new_start=new_start,
                new_count=new_count,
                lines=tuple(body),
            )
        )

    if not hunks:
        raise UnifiedDiffError("patch requires at least one hunk")
    _reject_overlapping_hunks(hunks)
    return UnifiedPatch(old_label=old_label, new_label=new_label, hunks=tuple(hunks))


def apply_unified_patch(
    original_text: str,
    patch: UnifiedPatch,
    *,
    addition_newline: str,
) -> PatchApplication:
    """Apply at exact hunk coordinates without search, offset, or fuzz."""

    try:
        added_newline = NEWLINE_CHARS[addition_newline]
    except KeyError as error:
        raise UnifiedDiffError(
            f"unsupported addition newline: {addition_newline}",
            code="invalid_arguments",
        ) from error

    source = _split_source_lines(original_text)
    output: list[_SourceLine] = []
    source_cursor = 0
    added_lines = 0
    removed_lines = 0
    context_lines = 0

    for hunk_number, hunk in enumerate(patch.hunks, start=1):
        old_index = _range_index(hunk.old_start, hunk.old_count)
        new_index = _range_index(hunk.new_start, hunk.new_count)
        if old_index < source_cursor:
            raise UnifiedDiffError(
                f"hunk #{hunk_number} overlaps a previous hunk",
                code="patch_overlap",
            )
        if old_index > len(source):
            raise UnifiedDiffError(
                f"hunk #{hunk_number} old coordinate is outside the target",
                code="patch_coordinate_mismatch",
            )

        output.extend(source[source_cursor:old_index])
        source_cursor = old_index
        if new_index != len(output):
            raise UnifiedDiffError(
                f"hunk #{hunk_number} new coordinate does not match prior output",
                code="patch_coordinate_mismatch",
            )

        for patch_line in hunk.lines:
            if patch_line.kind in {" ", "-"}:
                source_line = _match_source_line(
                    source,
                    source_cursor,
                    patch_line,
                    hunk_number=hunk_number,
                )
                source_cursor += 1
                if patch_line.kind == " ":
                    output.append(source_line)
                    context_lines += 1
                else:
                    removed_lines += 1
                continue

            output.append(
                _SourceLine(
                    text=patch_line.text,
                    newline="" if patch_line.no_newline else added_newline,
                )
            )
            added_lines += 1

    output.extend(source[source_cursor:])
    for line_number, source_line in enumerate(output[:-1], start=1):
        if not source_line.newline:
            raise UnifiedDiffError(
                f"no-newline marker would create a non-final line at output line {line_number}",
                code="patch_eof_mismatch",
            )

    return PatchApplication(
        text="".join(line.text + line.newline for line in output),
        hunk_count=len(patch.hunks),
        added_lines=added_lines,
        removed_lines=removed_lines,
        context_lines=context_lines,
    )


def parse_and_apply_unified_diff(
    original_text: str,
    patch_text: str,
    *,
    addition_newline: str,
) -> PatchApplication:
    return apply_unified_patch(
        original_text,
        parse_unified_diff(patch_text),
        addition_newline=addition_newline,
    )


def _split_patch_lines(text: str) -> list[str]:
    if text.startswith("\ufeff"):
        raise UnifiedDiffError("patch input must be UTF-8 text without a BOM")
    if "\x00" in text:
        raise UnifiedDiffError(
            "patch input contains NUL",
            code="unsupported_patch_operation",
        )

    lines: list[str] = []
    start = 0
    index = 0
    while index < len(text):
        char = text[index]
        if char == "\r":
            if index + 1 >= len(text) or text[index + 1] != "\n":
                raise UnifiedDiffError("patch transport contains a bare CR")
            lines.append(text[start:index])
            index += 2
            start = index
            continue
        if char == "\n":
            lines.append(text[start:index])
            index += 1
            start = index
            continue
        index += 1
    if start < len(text):
        lines.append(text[start:])
    return lines


def _split_source_lines(text: str) -> list[_SourceLine]:
    lines: list[_SourceLine] = []
    start = 0
    index = 0
    while index < len(text):
        char = text[index]
        if char not in {"\r", "\n"}:
            index += 1
            continue
        if char == "\r" and index + 1 < len(text) and text[index + 1] == "\n":
            newline = "\r\n"
            end = index + 2
        else:
            newline = char
            end = index + 1
        lines.append(_SourceLine(text=text[start:index], newline=newline))
        start = end
        index = end
    if start < len(text):
        lines.append(_SourceLine(text=text[start:], newline=""))
    return lines


def _match_source_line(
    source: list[_SourceLine],
    index: int,
    patch_line: PatchLine,
    *,
    hunk_number: int,
) -> _SourceLine:
    if index >= len(source):
        raise UnifiedDiffError(
            f"hunk #{hunk_number} consumes beyond end of target",
            code="patch_context_mismatch",
        )
    actual = source[index]
    if actual.text != patch_line.text:
        raise UnifiedDiffError(
            f"hunk #{hunk_number} context/removal mismatch at target line {index + 1}",
            code="patch_context_mismatch",
        )
    if patch_line.no_newline:
        if actual.newline or index != len(source) - 1:
            raise UnifiedDiffError(
                f"hunk #{hunk_number} no-newline marker does not match target EOF",
                code="patch_eof_mismatch",
            )
    elif not actual.newline:
        raise UnifiedDiffError(
            f"hunk #{hunk_number} omitted the target's no-newline marker",
            code="patch_eof_mismatch",
        )
    return actual


def _parse_hunk_number(value: str, field: str, line_number: int) -> int:
    if len(value) > MAX_HUNK_NUMBER_DIGITS:
        raise UnifiedDiffError(
            f"{field} exceeds {MAX_HUNK_NUMBER_DIGITS} digits at patch line {line_number}"
        )
    try:
        return int(value)
    except ValueError as error:
        raise UnifiedDiffError(
            f"invalid {field} at patch line {line_number}"
        ) from error


def _count_or_default(
    value: str | None, field: str, line_number: int
) -> int:
    if value is None:
        return 1
    return _parse_hunk_number(value, field, line_number)


def _validate_hunk_range(side: str, start: int, count: int, line_number: int) -> None:
    if count == 0:
        return
    if start == 0:
        raise UnifiedDiffError(
            f"{side} hunk start 0 requires count 0 at patch line {line_number}"
        )


def _range_index(start: int, count: int) -> int:
    return start if count == 0 else start - 1


def _reject_overlapping_hunks(hunks: list[Hunk]) -> None:
    previous_old_start: int | None = None
    previous_old_end = 0
    previous_old_count = 0
    previous_new_start: int | None = None
    previous_new_end = 0
    previous_new_count = 0
    for hunk in hunks:
        old_start = _range_index(hunk.old_start, hunk.old_count)
        new_start = _range_index(hunk.new_start, hunk.new_count)
        old_overlap = old_start < previous_old_end or (
            previous_old_start == old_start and previous_old_count == 0
        )
        new_overlap = new_start < previous_new_end or (
            previous_new_start == new_start and previous_new_count == 0
        )
        if previous_old_start is not None and (old_overlap or new_overlap):
            raise UnifiedDiffError(
                "patch hunks overlap or are out of order",
                code="patch_overlap",
            )
        previous_old_start = old_start
        previous_old_end = old_start + hunk.old_count
        previous_old_count = hunk.old_count
        previous_new_start = new_start
        previous_new_end = new_start + hunk.new_count
        previous_new_count = hunk.new_count


def _header_path(label: str) -> str:
    return label.split("\t", 1)[0]


def _consume_optional_git_prelude(lines: list[str]) -> int:
    if not lines[0].startswith("diff --git "):
        if lines[0].startswith("index "):
            raise UnifiedDiffError("an index line requires a preceding diff --git line")
        return 0

    prelude_tokens = _split_git_prelude_tokens(lines[0])
    if (
        len(prelude_tokens) != 4
        or prelude_tokens[:2] != ["diff", "--git"]
        or not prelude_tokens[2]
        or not prelude_tokens[3]
    ):
        raise UnifiedDiffError("malformed diff --git prelude")
    index = 1
    if index < len(lines) and lines[index].startswith("index "):
        if (
            re.fullmatch(
                r"index [0-9A-Fa-f]+\.\.[0-9A-Fa-f]+(?: [0-7]{6})?",
                lines[index],
            )
            is None
        ):
            raise UnifiedDiffError("malformed Git index line")
        index += 1
    return index


def _split_git_prelude_tokens(line: str) -> list[str]:
    tokens: list[str] = []
    current: list[str] = []
    quote = ""
    escaped = False
    token_started = False

    for char in line:
        if escaped:
            current.append(char)
            escaped = False
            token_started = True
            continue
        if char == "\\" and quote != "'":
            escaped = True
            token_started = True
            continue
        if quote:
            if char == quote:
                quote = ""
            else:
                current.append(char)
            continue
        if char in {"'", '"'}:
            quote = char
            token_started = True
            continue
        if char.isspace():
            if token_started:
                tokens.append("".join(current))
                if len(tokens) > 4:
                    return tokens
                current = []
                token_started = False
            continue
        current.append(char)
        token_started = True

    if escaped or quote:
        raise UnifiedDiffError("malformed diff --git prelude")
    if token_started:
        tokens.append("".join(current))
    return tokens


def _reject_unsupported_metadata(line: str) -> None:
    if line.startswith(_UNSUPPORTED_PREFIXES):
        raise UnifiedDiffError(
            "unsupported unified-diff metadata or binary operation",
            code="unsupported_patch_operation",
        )
