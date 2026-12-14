# Database migrations

How the SQLite database upgrades itself, where the safety backups go, and how
to roll back. The code lives in `src/db.rs` (`SCHEMA_VERSION`, `MIGRATIONS`,
`init`), not in a separate migration tool.

The database file is `data/idxresearch.db` in the default layout (see
`docs/architecture.md`). Its schema version is stored in SQLite's
`PRAGMA user_version`.

## When a migration runs

Every time the app opens the database (`Db::open_at` calls `init`,
`src/db.rs:136-161`):

| Database state | What happens |
|---|---|
| Fresh, no tables | `ensure_schema` creates the current schema and sets `user_version = SCHEMA_VERSION`. No backup, no migration. |
| `user_version == SCHEMA_VERSION` | Nothing. |
| Has tables, `user_version < SCHEMA_VERSION` | One backup is made, then each pending migration runs in its own transaction. |
| `user_version > SCHEMA_VERSION` | The app refuses to start (downgrade guard, `src/db.rs:139-145`). |

The downgrade guard prints an error such as:

```
database 'data/idxresearch.db' uses schema v2 from a newer version of the app
(this build supports up to v1); update the app or restore a backup
```

What the user sees during an upgrade is one line on stderr, printed before the
migration (`src/db.rs:149-153`):

```
db: backed up data/idxresearch.db to data/idxresearch.db.bak-v0-20261214T101530Z before migrating v0 -> v1
```

A normal launch prints nothing. The migration itself is silent; the line
appears once per upgrade, not on every start.

## Where the backups live

- In the same directory as the database file (`src/db.rs:166-177`).
- File name: `<db file>.bak-v<old version>-<UTC timestamp>`, with the timestamp
  formatted `YYYYMMDDTHHMMSSZ` (sortable, so the newest is last), for example
  `idxresearch.db.bak-v0-20261214T101530Z`.
- Each backup is a full, standalone copy made with `VACUUM INTO` (a consistent
  snapshot even in WAL mode, no extra dependency). The copy is verified with
  `PRAGMA integrity_check` and its `user_version` must equal the old version;
  if either check fails, the migration is aborted.
- Only the 3 newest backups are kept; older ones are deleted at the next
  migration (`src/db.rs:187-204`). Each backup is as large as the database, so
  delete old ones by hand if you need the space (keep at least one).

The `-wal` and `-shm` sidecar files are **not** copied: the snapshot already
contains committed data, and hand-copying WAL files is how databases get
corrupted.

## Restore / rollback

Use this when an upgrade broke something, or when you want to go back to an
older app version.

1. Stop the app (all windows and any `serve` process using the database).
2. Delete `idxresearch.db-wal` and `idxresearch.db-shm` next to the database.
   They belong to the newer database; SQLite could replay them over the
   restored file.
3. Copy the backup over `idxresearch.db`. Rename the current file first if you
   want to keep it for a retry.
4. Start the older binary. The backup's `user_version` equals that binary's
   schema version, so the downgrade guard passes.

PowerShell example:

```powershell
Move-Item data\idxresearch.db data\idxresearch.db.broken -Force
Remove-Item data\idxresearch.db-wal, data\idxresearch.db-shm -ErrorAction SilentlyContinue
Copy-Item data\idxresearch.db.bak-v0-20261214T101530Z data\idxresearch.db
```

Starting the **new** binary on the restored backup simply migrates it again
(and makes a fresh backup); a real rollback needs the older binary.

## Policy: additive migrations only

Backups are only a rollback path if the older binary can still read the
restored database. So migrations stay additive:

- Allowed: `ALTER TABLE ... ADD COLUMN ... DEFAULT ...`,
  `CREATE TABLE IF NOT EXISTS`, `CREATE INDEX IF NOT EXISTS`, and backfills
  that fill new columns without deleting information.
- Not allowed: `DROP TABLE`, `DROP COLUMN`, `RENAME`, changing a column type or
  constraints, or deleting rows in a migration.

The older binary's `ensure_schema` uses `IF NOT EXISTS` and its queries name
their columns explicitly, so extra columns and tables are harmless. A dropped
or renamed column would break it.

## Adding a migration

1. Update `ensure_schema` (`src/db.rs:56-106`) so a fresh database gets the new
   shape directly.
2. Bump `SCHEMA_VERSION` (`src/db.rs:26`).
3. Append `(N, "ALTER TABLE ...;")` to `MIGRATIONS` (`src/db.rs:33`). Never edit
   an entry that already shipped; append a new one. Each entry runs in its own
   transaction with `PRAGMA user_version = N` set inside the same transaction
   (`src/db.rs:44-54`), so a failed migration leaves the version unchanged.
   v1 is the baseline marker with no DDL (`(1, "")`): it only records the
   existing schema as version 1.
4. Add a test following `legacy_db_migrates_with_backup_and_keeps_data`
   (`src/db.rs:839-885`): create a fixture database at the old version with
   data, open it, then assert the data is intact, `user_version` is the new
   version, exactly one backup exists, and a second open does not migrate or
   back up again.
5. Update this file if what the user sees changes.
