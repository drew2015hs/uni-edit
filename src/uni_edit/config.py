from __future__ import annotations

from dataclasses import dataclass
import fnmatch
from functools import lru_cache
from pathlib import Path, PurePosixPath
import tomllib


SUPPORTED_CONFIG_ENCODINGS = {
    "auto",
    "ascii",
    "utf-8",
    "utf-8-sig",
    "utf-16-le",
    "utf-16-be",
    "gbk",
}

SUPPORTED_CONFIG_NEWLINES = {
    "preserve",
    "require-lf",
    "require-crlf",
    "require-cr",
    "migrate-lf",
    "migrate-crlf",
    "migrate-cr",
}
TOP_LEVEL_KEYS = frozenset({"defaults", "rules"})
DEFAULT_KEYS = frozenset({"encoding", "newline", "managed"})
RULE_KEYS = frozenset({"glob", "encoding", "newline", "managed"})


class ConfigError(RuntimeError):
    pass


class PathOutsideRootError(ConfigError):
    pass


@dataclass(slots=True)
class Rule:
    glob: str
    encoding: str = "auto"
    newline: str = "preserve"
    managed: bool = True


@dataclass(slots=True)
class Config:
    root_dir: Path
    config_path: Path | None
    default_encoding: str = "auto"
    default_newline: str = "preserve"
    default_managed: bool = True
    rules: tuple[Rule, ...] = ()

    def resolve_for(self, file_path: Path) -> Rule:
        if not self.config_path:
            return Rule(
                glob="*",
                encoding=self.default_encoding,
                newline=self.default_newline,
                managed=False,
            )

        try:
            relative = file_path.resolve().relative_to(self.root_dir.resolve())
        except ValueError as error:
            raise PathOutsideRootError(
                f"path is outside config root {self.root_dir.resolve()}: {file_path.resolve()}"
            ) from error
        relative_text = relative.as_posix()

        for rule in self.rules:
            if glob_matches(relative_text, rule.glob):
                return rule

        return Rule(
            glob="*",
            encoding=self.default_encoding,
            newline=self.default_newline,
            managed=self.default_managed,
        )


def glob_matches(relative_text: str, pattern: str) -> bool:
    """Match POSIX paths with ** as a recursive directory segment."""
    path_parts = tuple(
        part for part in PurePosixPath(relative_text).parts if part not in {"", "."}
    )
    pattern_parts = tuple(
        part for part in PurePosixPath(pattern).parts if part not in {"", "."}
    )

    if len(pattern_parts) == 1:
        return bool(path_parts) and fnmatch.fnmatchcase(path_parts[-1], pattern_parts[0])

    @lru_cache(maxsize=None)
    def match(path_index: int, pattern_index: int) -> bool:
        if pattern_index == len(pattern_parts):
            return path_index == len(path_parts)

        pattern_part = pattern_parts[pattern_index]
        if pattern_part == "**":
            return match(path_index, pattern_index + 1) or (
                path_index < len(path_parts) and match(path_index + 1, pattern_index)
            )

        return (
            path_index < len(path_parts)
            and fnmatch.fnmatchcase(path_parts[path_index], pattern_part)
            and match(path_index + 1, pattern_index + 1)
        )

    return match(0, 0)


def discover_config(start_path: Path, explicit_path: Path | None = None) -> Config:
    if explicit_path:
        config_path = explicit_path.resolve()
        return _load_config(config_path)

    current = start_path.resolve()
    if current.is_file():
        current = current.parent

    for directory in (current, *current.parents):
        candidate = directory / ".uni-edit.toml"
        if candidate.is_file():
            return _load_config(candidate)

    return Config(root_dir=current, config_path=None)


def _load_config(config_path: Path) -> Config:
    if not config_path.is_file():
        raise ConfigError(f"config file not found: {config_path}")

    try:
        with config_path.open("rb") as handle:
            raw = tomllib.load(handle)
    except tomllib.TOMLDecodeError as error:
        raise ConfigError(f"invalid TOML in {config_path}: {error}") from error
    except OSError as error:
        raise ConfigError(f"cannot read config {config_path}: {error}") from error

    _reject_unknown_keys(raw, TOP_LEVEL_KEYS, "top level")

    defaults = raw.get("defaults", {})
    if not isinstance(defaults, dict):
        raise ConfigError("[defaults] must be a table")
    _reject_unknown_keys(defaults, DEFAULT_KEYS, "[defaults]")

    rules_raw = raw.get("rules", [])
    if not isinstance(rules_raw, list):
        raise ConfigError("[[rules]] must be an array of tables")

    default_encoding = _normalize_encoding(defaults.get("encoding", "auto"), "defaults.encoding")
    default_newline = _normalize_newline(defaults.get("newline", "preserve"), "defaults.newline")
    default_managed = _normalize_managed(defaults.get("managed", True), "defaults.managed")

    rules: list[Rule] = []
    for index, item in enumerate(rules_raw, start=1):
        if not isinstance(item, dict):
            raise ConfigError(f"rules[{index}] must be a table")
        _reject_unknown_keys(item, RULE_KEYS, f"rules[{index}]")

        glob = _normalize_glob(item.get("glob"), index)
        encoding = _normalize_encoding(item.get("encoding", default_encoding), f"rules[{index}].encoding")
        newline = _normalize_newline(item.get("newline", default_newline), f"rules[{index}].newline")
        managed = _normalize_managed(item.get("managed", default_managed), f"rules[{index}].managed")
        rules.append(Rule(glob=glob, encoding=encoding, newline=newline, managed=managed))

    return Config(
        root_dir=config_path.parent,
        config_path=config_path,
        default_encoding=default_encoding,
        default_newline=default_newline,
        default_managed=default_managed,
        rules=tuple(rules),
    )


def _reject_unknown_keys(
    table: dict[str, object],
    allowed: frozenset[str],
    context: str,
) -> None:
    unknown = sorted(set(table) - allowed)
    if unknown:
        keys = ", ".join(repr(key) for key in unknown)
        raise ConfigError(f"unknown key(s) in {context}: {keys}")


def _normalize_glob(value: object, index: int) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ConfigError(f"rules[{index}].glob must be a non-empty string")

    normalized = value.strip().replace("\\", "/")
    while normalized.startswith("./"):
        normalized = normalized[2:]
    if not normalized:
        raise ConfigError(f"rules[{index}].glob must be a non-empty relative pattern")

    path = PurePosixPath(normalized)
    if path.is_absolute() or ".." in path.parts:
        raise ConfigError(f"rules[{index}].glob must be relative and stay within the project")
    return path.as_posix()


def _normalize_managed(value: object, field: str) -> bool:
    if not isinstance(value, bool):
        raise ConfigError(f"{field} must be a boolean")
    return value


def _normalize_encoding(value: object, field: str) -> str:
    normalized = str(value).strip().lower().replace("_", "-")
    aliases = {
        "utf8": "utf-8",
        "utf8-sig": "utf-8-sig",
        "utf-8-bom": "utf-8-sig",
        "utf16-le": "utf-16-le",
        "utf16-be": "utf-16-be",
        "cp936": "gbk",
    }
    normalized = aliases.get(normalized, normalized)
    if normalized not in SUPPORTED_CONFIG_ENCODINGS:
        supported = ", ".join(sorted(SUPPORTED_CONFIG_ENCODINGS))
        raise ConfigError(f"unsupported encoding in {field}: {value!r}; expected one of {supported}")
    return normalized


def _normalize_newline(value: object, field: str) -> str:
    normalized = str(value).strip().lower().replace("_", "-")
    aliases = {
        "lf": "require-lf",
        "crlf": "require-crlf",
        "cr": "require-cr",
        "windows": "require-crlf",
        "unix": "require-lf",
        "mac": "require-cr",
        "fix-lf": "migrate-lf",
        "fix-crlf": "migrate-crlf",
        "fix-cr": "migrate-cr",
    }
    normalized = aliases.get(normalized, normalized)
    if normalized not in SUPPORTED_CONFIG_NEWLINES:
        supported = ", ".join(sorted(SUPPORTED_CONFIG_NEWLINES))
        raise ConfigError(f"unsupported newline in {field}: {value!r}; expected one of {supported}")
    return normalized
