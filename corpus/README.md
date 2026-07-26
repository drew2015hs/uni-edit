# Golden corpus format

The corpus is a language-independent executable contract. The runner receives
only a CLI path and never imports either uni-edit implementation.

Existing cases using files, stdin_b64, expect_files, and expect_missing remain
valid. Rich write cases may use the version 2 fields described here. ADR-0040
owns the format decision.

## Minimal case

    {
      "name": "read-example",
      "files": {
        ".uni-edit.toml": "BASE64",
        "a.txt": "BASE64"
      },
      "steps": [
        {
          "argv": ["read", "a.txt", "--agent"],
          "exit": 0,
          "stdout": {"json": {"ok": true}},
          "stderr": ""
        }
      ],
      "expect_files": {
        "a.txt": "BASE64"
      }
    }

JSON expectations require the same key set, types, and values. The sentinel
__ANY__ matches one dynamic value. Text streams compare exactly after the
temporary workspace path is replaced by __WS__.

References such as {step0.revision} replay a top-level string from an earlier
JSON result inside argv, textual stdin, cwd, or environment values.

## Rich setup

The optional setup list is ordered. Each descriptor has path and type.

Regular file:

    {
      "path": "script.txt",
      "type": "file",
      "bytes_b64": "BASE64",
      "mode": 493,
      "xattrs_b64": {
        "user.example": "BASE64"
      }
    }

Directory:

    {"path": "sub", "type": "directory", "mode": 493}

Symbolic link:

    {
      "path": "alias.txt",
      "type": "symlink",
      "target": "target.txt",
      "target_is_directory": false
    }

Hard link:

    {
      "path": "hard.txt",
      "type": "hardlink",
      "target": "target.txt"
    }

Paths must be non-empty, relative, and contain no dot or parent components.
Parent directories for files and links are created for setup convenience.
Explicit directory descriptors remain useful when their type or mode is part of
the contract.

## Stdin, environment, and working directory

A step may provide at most one stdin form:

- stdin_b64 is the historical UTF-8 text form and supports step references;
- stdin_text is direct UTF-8 text and supports step references;
- stdin_raw_b64 is passed as exact bytes and performs no decoding or
  substitution.

Use stdin_raw_b64 for malformed UTF-8 and other transport-boundary tests.

Case-level env and step-level env objects overlay the inherited environment.
A relative cwd selects an existing directory below the workspace. Values may
contain step references.

## Complete filesystem expectations

expect_tree is an exact recursive manifest. Any unlisted file, directory, or
link fails the case.

    {
      ".uni-edit.toml": {
        "type": "file",
        "bytes_b64": "BASE64"
      },
      "script.txt": {
        "type": "file",
        "bytes_b64": "BASE64",
        "mode": 493,
        "link_count": 1,
        "xattrs_b64": {
          "user.example": "BASE64"
        }
      },
      "alias.txt": {
        "type": "symlink",
        "target": "script.txt"
      }
    }

Supported descriptor assertions are:

- type: file, directory, or symlink;
- bytes_b64 for regular-file bytes;
- mode as the integer permission mask;
- link_count from the directory entry's stat result;
- same_file_as for hardlink identity;
- target for symbolic-link text;
- xattrs_b64 for selected extended-attribute values;
- xattrs_exact true to require exactly those xattr names.

Legacy expect_files checks named regular-file bytes. expect_missing checks that
no directory entry exists, including a dangling symlink. expect_no_globs fails
when a workspace glob finds staging or backup artifacts.

## Platform capabilities

A rich case may declare requires using:

- posix_mode;
- symlink;
- hardlink;
- xattr.

Unavailable requirements produce a visible skip and do not count as a pass.
Unknown capability names are case-definition errors. Prefer portable cases;
use requirements only when the operating system genuinely owns the semantic
difference.

## Test routing

Use the subprocess corpus for behavior a user can observe through a real CLI
and filesystem. Use portable data vectors for pure codec, newline, edit, and
patch transformations. Use implementation-local fault injection for forced
system-call failure and precise concurrency state transitions. Production
commands must not expose a fault-injection switch.
