- **The old CodeSmith names no longer work.** 1.0 doesn't read them, as
  1.1 was to: each one Telchar finds gets a message naming the new one.
  If you're upgrading from 0.8, change by hand: `CODESMITH_*` variables to
  `TELCHAR_*` (each one still set gets a warning every run, and is
  ignored; `CODESMITH_INSTALL_DIR` for install.sh too), a repository's
  `.codesmith/` folder (`git mv .codesmith .telchar`; until then it isn't
  read), config rules and settings naming `codesmith` (they no longer
  apply to `telchar`; the config warning names the lines), scripts that
  run `codesmith`, and a `TELCHAR_DB` naming the old data folder. A
  `codesmith://` pairing link is refused as an old machine's, and the
  `x-codesmith-ticket` header is refused, naming `x-telchar-ticket`.
  ([D104](docs/decisions/d104.md))
- **The upgrade from 0.8 still happens on its own.** The first run moves
  CodeSmith's config and data folders to Telchar's, renames
  `codesmith.json[c]` and `codesmith.db`, and prints one summary of what
  moved and what's left to change; the next run says nothing. An old
  folder that can't be moved, or is a symlink, now stops Telchar with an
  error saying what to do instead of being read in place, so nothing
  starts a new, empty folder beside it. ([D104](docs/decisions/d104.md))
