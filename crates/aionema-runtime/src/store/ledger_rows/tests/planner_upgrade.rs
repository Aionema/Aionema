//! Start from the v25 native layout and exercise both schema upgrade paths.
use super::*;

fn counts(db: &Connection) -> (i64, i64) {
    db.query_row(
        "SELECT (SELECT count(*) FROM personality_cache),(SELECT count(*) FROM personality_trials)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

#[test]
fn old_personality_derivatives_survive_read_only_preflight_but_not_the_planner_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let mut source = start(&dir.path().join("source"));
    populate(&mut source);
    let state = source.snapshot().unwrap();
    for version in [LEGACY, SPLIT, 31, 32] {
        let path = dir.path().join(format!("v{version}"));
        legacy_copy(&source, &path);
        let mut old = Connection::open(&path).unwrap();
        old.pragma_update(None, "foreign_keys", true).unwrap();
        let tx = old.transaction().unwrap();
        if version >= SPLIT {
            migrate(&tx).unwrap();
            tx.pragma_update(None, "user_version", SPLIT).unwrap();
        }
        if version > SPLIT {
            recall::migrate(&tx, SPLIT).unwrap();
            tx.pragma_update(None, "user_version", version).unwrap();
        }
        tx.execute(
            "INSERT INTO personality_cache VALUES(?1,1,'legacy','word',1,X'02')",
            [state.birth().life_id.to_string()],
        )
        .unwrap();
        tx.execute_batch(
            "INSERT INTO research_sessions VALUES('session','{}','[]',0);
             INSERT INTO research_branches VALUES('branch','session','[]');
             INSERT INTO personality_trials VALUES('branch','trial','{}',1,1,'word','{}');",
        )
        .unwrap();
        tx.commit().unwrap();
        drop(old);
        let preflight = Ledger::open_read_only(&path).unwrap();
        assert_eq!(schema(&path), version);
        assert_eq!(preflight.snapshot().unwrap(), state);
        assert_eq!(counts(&preflight.connection), (1, 1));
        drop(preflight);
        let upgraded = Ledger::open(&path).unwrap();
        assert_eq!(schema(&path), SCHEMA_VERSION);
        assert_eq!(upgraded.snapshot().unwrap(), state);
        assert_eq!(upgraded.journal().unwrap(), source.journal().unwrap());
        assert_eq!(counts(&upgraded.connection), (0, 0), "v{version}");
    }
}
