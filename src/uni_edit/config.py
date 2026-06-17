from __future__ import annotations

from dataclasses import dataclass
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

SUPPORTED_CONFIG_NEWLINES = {"preserve", "lf", "crlf", "cr"}


class ConfigError(RuntimeError):
    pass


@dataclass(slots=True)
class Rule:
    glob: str
    encoding: str = "auto"
    newline: str = "preserve"


@dataclass(slots=True)
class Config:
    root_dir: Path
    config_path: Path | None
    default_encoding: str = "auto"
    default_newline: str = "preserve"
    rules: tuple[Rule, ...] = ()

    def resolve_for(self, file_path: Path) -> Rule:
        if not self.config_path:
            return Rule(glob="*", encoding=self.default_encoding, newline=self.default_newline)

        try:
            relative = file_path.resolve().relative_to(self.root_dir.resolve())
            relative_text = relative.as_posix()
        except ValueError:
            relative_text = file_path.resolve().as_posix()

        for rule in self.rules:
            if PurePosixPath(relative_text).match(rule.glob):
                return rule

        return Rule(glob="*", encoding=self.default_encoding, newline=self.default_newline)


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

    defaults = raw.get("defaults", {})
    if not isinstance(defaults, dict):
        raise ConfigError("[defaults] must be a table")

    rules_raw = raw.get("rules", [])
    if not isinstance(rules_raw, list):
        raise ConfigError("[[rules]] must be an array of tables")

    default_encoding = _normalize_encoding(defaults.get("encoding", "auto"), "defaults.encoding")
    default_newline = _normalize_newline(defaults.get("newline", "preserve"), "defaults.newline")

    rules: list[Rule] = []
    for index, item in enumerate(rules_raw, start=1):
        if not isinstance(item, dict):
            raise ConfigError(f"rules[{index}] must be a table")

        glob = _normalize_glob(item.get("glob"), index)
        encoding = _normalize_encoding(item.get("encoding", default_encoding), f"rules[{index}].encoding")
        newline = _normalize_newline(item.get("newline", default_newline), f"rules[{index}].newline")
        rules.append(Rule(glob=glob, encoding=encoding, newline=newline))

    return Config(
        root_dir=config_path.parent,
        config_path=config_path,
        default_encoding=default_encoding,
        default_newline=default_newline,
        rules=tuple(rules),
    )


def _normalize_glob(value: object, index: int) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ConfigError(f"rules[{index}].glob must be a non-empty string")
    return value.strip()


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
        "windows": "crlf",
        "unix": "lf",
        "mac": "cr",
    }
    normalized = aliases.get(normalized, normalized)
    if normalized not in SUPPORTED_CONFIG_NEWLINES:
        supported = ", ".join(sorted(SUPPORTED_CONFIG_NEWLINES))
        raise ConfigError(f"unsupported newline in {field}: {value!r}; expected one of {supported}")
    return normalized
