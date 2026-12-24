//! Embedded, forward-only schema migrations.
//!
//! The schema version is SQLite's `user_version`. Version 0 is an empty
//! file; each migration takes the database from one version to the next,
//! inside one transaction together with the new version number, so a
//! database is always at exactly one version. There is no way back: a
//! released migration is never edited, a change is a new migration.
//!
//! A database whose version is higher than [`SCHEMA_VERSION`] was written by
//! a newer client. It is refused with [`StoreError::NewerSchema`] before
//! anything in it is touched.
//!
//! Foreign keys are enforced while a migration runs. A migration that has to
//! rebuild a table other tables refer to cannot switch the enforcement off
//! (SQLite ignores that inside a transaction): it copies the referring rows
//! out and back instead.

use rusqlite::Connection;

use crate::error::StoreError;

/// One step: the SQL that takes the database to `version` from the version
/// before it.
pub(crate) struct Migration {
    pub(crate) version: u32,
    pub(crate) sql: &'static str,
}

/// Every migration, oldest first.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("../migrations/0001_initial.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("../migrations/0002_member_audio.sql"),
    },
];

/// The schema version this code reads and writes.
pub const SCHEMA_VERSION: u32 = MIGRATIONS[MIGRATIONS.len() - 1].version;

// The versions count up from 1 without a gap.
const _: () = {
    let mut index = 0;
    while index < MIGRATIONS.len() {
        assert!(MIGRATIONS[index].version as usize == index + 1);
        index += 1;
    }
};

/// The schema version of a database.
pub(crate) fn schema_version(conn: &Connection) -> Result<u32, StoreError> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    u32::try_from(version).map_err(|_| StoreError::Corrupt {
        what: "a schema version",
    })
}

/// Brings a database to the newest version of `migrations`.
///
/// A step that fails leaves the database at the version before it.
pub(crate) fn migrate(conn: &mut Connection, migrations: &[Migration]) -> Result<(), StoreError> {
    let supported = migrations.last().map_or(0, |migration| migration.version);
    let found = schema_version(conn)?;
    if found > supported {
        return Err(StoreError::NewerSchema { found, supported });
    }
    for migration in migrations.iter().filter(|step| step.version > found) {
        let transaction = conn.transaction()?;
        transaction.execute_batch(migration.sql)?;
        transaction.pragma_update(None, "user_version", migration.version)?;
        transaction.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows for every table of a schema version, so that the migration that
    /// follows it is tried on a database with content. One per version.
    const SEEDS: &[&str] = &[
        include_str!("../tests/seeds/v1.sql"),
        include_str!("../tests/seeds/v2.sql"),
    ];

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("an in-memory database");
        conn.pragma_update(None, "foreign_keys", true)
            .expect("foreign keys");
        conn
    }

    /// The names of the tables, and the statements that define every table
    /// and index, in a stable order.
    fn schema(conn: &Connection) -> Vec<(String, String)> {
        let mut statement = conn
            .prepare(
                "SELECT name, sql FROM sqlite_master \
                 WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .expect("the schema query");
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("the schema rows")
            .collect::<Result<_, _>>()
            .expect("a schema row")
    }

    fn tables(conn: &Connection) -> Vec<String> {
        let mut statement = conn
            .prepare(
                "SELECT name FROM sqlite_master \
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .expect("the table query");
        statement
            .query_map([], |row| row.get(0))
            .expect("the table rows")
            .collect::<Result<_, _>>()
            .expect("a table name")
    }

    fn row_count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |row| {
            row.get(0)
        })
        .expect("a row count")
    }

    /// No row breaks a foreign key and the file is sound.
    fn assert_sound(conn: &Connection) {
        let broken: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .expect("the foreign key check");
        assert_eq!(broken, 0, "rows that break a foreign key");
        let verdict: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .expect("the integrity check");
        assert_eq!(verdict, "ok");
    }

    #[test]
    fn there_is_a_seed_for_every_version() {
        assert_eq!(
            SEEDS.len(),
            MIGRATIONS.len(),
            "a new migration comes with tests/seeds/v<N>.sql for the schema it creates"
        );
    }

    #[test]
    fn an_empty_database_gets_the_current_schema() {
        let mut conn = memory();
        migrate(&mut conn, MIGRATIONS).expect("migrating an empty database");
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(
            tables(&conn),
            [
                "identity_keys",
                "key_links",
                "member_audio",
                "parties",
                "profile_picture",
                "settings",
                "window_state"
            ]
        );
        assert_sound(&conn);

        // Migrating again changes nothing.
        let before = schema(&conn);
        migrate(&mut conn, MIGRATIONS).expect("migrating a current database");
        assert_eq!(schema(&conn), before);
    }

    #[test]
    fn the_seed_of_every_version_fits_its_schema_and_fills_every_table() {
        for (index, seed) in SEEDS.iter().enumerate() {
            let version = index + 1;
            let mut conn = memory();
            migrate(&mut conn, &MIGRATIONS[..version]).expect("migrating to the version");
            conn.execute_batch(seed)
                .unwrap_or_else(|error| panic!("the seed of version {version}: {error}"));
            for table in tables(&conn) {
                assert!(
                    row_count(&conn, &table) > 0,
                    "the seed of version {version} leaves {table} empty"
                );
            }
            assert_sound(&conn);
        }
    }

    #[test]
    fn every_earlier_version_migrates_to_the_current_one() {
        let mut fresh = memory();
        migrate(&mut fresh, MIGRATIONS).expect("a fresh database");
        let current = schema(&fresh);

        for version in 0..MIGRATIONS.len() {
            let mut conn = memory();
            migrate(&mut conn, &MIGRATIONS[..version]).expect("migrating to the old version");
            assert_eq!(schema_version(&conn).unwrap() as usize, version);
            // Version 0 is the empty file; every later one has content.
            if let Some(seed) = version.checked_sub(1).and_then(|index| SEEDS.get(index)) {
                conn.execute_batch(seed)
                    .expect("the seed of the old version");
            }
            let old_tables = tables(&conn);
            let old_counts: Vec<i64> = old_tables
                .iter()
                .map(|table| row_count(&conn, table))
                .collect();

            migrate(&mut conn, MIGRATIONS)
                .unwrap_or_else(|error| panic!("from version {version}: {error}"));

            assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
            assert_eq!(
                schema(&conn),
                current,
                "from version {version}: not the schema of a new database"
            );
            assert_sound(&conn);
            // A table that is still there kept its rows. A migration that
            // drops, splits or merges a table states what happens to the
            // rows in a test of its own.
            let new_tables = tables(&conn);
            for (table, count) in old_tables.iter().zip(old_counts) {
                if new_tables.contains(table) {
                    assert_eq!(
                        row_count(&conn, table),
                        count,
                        "from version {version}: rows of {table}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_step_and_its_version_number_are_one_transaction() {
        const STEPS: &[Migration] = &[
            Migration {
                version: 1,
                sql: "CREATE TABLE one (id INTEGER PRIMARY KEY);",
            },
            Migration {
                version: 2,
                sql: "CREATE TABLE two (id INTEGER PRIMARY KEY); \
                      INSERT INTO one (id) VALUES (7); \
                      INSERT INTO missing (id) VALUES (1);",
            },
            Migration {
                version: 3,
                sql: "CREATE TABLE three (id INTEGER PRIMARY KEY);",
            },
        ];
        let mut conn = memory();

        let error = migrate(&mut conn, STEPS).expect_err("the second step is broken");
        assert!(matches!(error, StoreError::Database(_)), "{error:?}");

        // The first step stays, nothing of the second does, the third never ran.
        assert_eq!(schema_version(&conn).unwrap(), 1);
        assert_eq!(tables(&conn), ["one"]);
        assert_eq!(row_count(&conn, "one"), 0);

        // With the step repaired, migration goes on from where it stopped.
        const REPAIRED: &[Migration] = &[
            Migration {
                version: 1,
                sql: "this is not run again",
            },
            Migration {
                version: 2,
                sql: "CREATE TABLE two (id INTEGER PRIMARY KEY);",
            },
            Migration {
                version: 3,
                sql: "CREATE TABLE three (id INTEGER PRIMARY KEY);",
            },
        ];
        migrate(&mut conn, REPAIRED).expect("the repaired steps");
        assert_eq!(schema_version(&conn).unwrap(), 3);
        assert_eq!(tables(&conn), ["one", "three", "two"]);
    }

    #[test]
    fn a_newer_database_is_refused_and_left_alone() {
        let mut conn = memory();
        migrate(&mut conn, MIGRATIONS).expect("a current database");
        conn.execute_batch("CREATE TABLE from_the_future (id INTEGER PRIMARY KEY);")
            .expect("a table of a later version");
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .expect("a later version number");
        let before = schema(&conn);

        let error = migrate(&mut conn, MIGRATIONS).expect_err("a newer database");
        assert!(
            matches!(
                error,
                StoreError::NewerSchema { found, supported }
                    if found == SCHEMA_VERSION + 1 && supported == SCHEMA_VERSION
            ),
            "{error:?}"
        );
        assert_eq!(schema(&conn), before);
        assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION + 1);
    }

    #[test]
    fn a_version_number_that_cannot_be_one_is_an_error() {
        let conn = memory();
        conn.pragma_update(None, "user_version", -5)
            .expect("a negative version number");
        assert!(matches!(
            schema_version(&conn),
            Err(StoreError::Corrupt { .. })
        ));
    }
}
