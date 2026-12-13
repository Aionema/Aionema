//! Offline native recovery from one file. Legacy intake uses a separate review receipt.
use aionema_life::{BirthProfile, Scope};
use aionema_migration::{
    Error, Result, continuity, export_personality, inspect_file, lifebundle,
    transfer::{self, Mapping},
};
use aionema_runtime::{Clock, Gate, store::Ledger};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const HELP: &str = concat!(
    "aionema-import inspect FILE [--details]\n",
    "aionema-import init NEW_LEDGER BIRTH.json\n",
    "aionema-import scopes LEDGER\n",
    "aionema-import plan LEDGER FILE MAPPING.json\n",
    "aionema-import apply LEDGER FILE MAPPING.json RECEIPT\n",
    "aionema-import continuity-plan CUSTODY SOURCE DECLARATION.json MAPPING.json\n",
    "aionema-import continuity-apply CUSTODY SOURCE DECLARATION.json MAPPING.json RECEIPT\n",
    "aionema-import life-export LEDGER ARCHIVE.lifebundle [--with-personality]\n",
    "    By default exports v1. The flag includes eligible personality replay data in v2.\n",
    "    If no room qualifies, the archive remains v1. Local permissions do not transfer.\n",
    "aionema-import life-restore ARCHIVE.lifebundle [DATA_DIRECTORY]\n",
    "    Defaults to ./aionema-restored/<LifeId>/life.db. Checks run automatically.\n",
    "aionema-import life-inspect ARCHIVE.lifebundle    (optional, read-only)\n",
    "aionema-import list LEDGER SCOPE.json\n",
    "aionema-import record LEDGER SCOPE.json EVENT\n",
    "aionema-import export-persona LEDGER SCOPE.json EVENT",
);
struct Now;
impl Clock for Now {
    fn now(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    }
}
fn read_json<T: DeserializeOwned>(path: &str) -> Result<T> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > 4 * 1024 * 1024 {
        return Err(Error::Invalid("mapping or profile exceeds 4 MiB"));
    }
    let mut buffer = vec![];
    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut buffer)?;
    if buffer.len() > 4 * 1024 * 1024 {
        return Err(Error::Invalid("mapping or profile exceeds 4 MiB"));
    }
    Ok(serde_json::from_slice(&buffer)?)
}
fn run(a: &[String]) -> Result<Value> {
    let v = a.iter().map(String::as_str).collect::<Vec<_>>();
    match v.as_slice() {
        ["inspect", path] => Ok(inspect_file(Path::new(path))?.report(false)),
        ["inspect", path, "--details"] => Ok(inspect_file(Path::new(path))?.report(true)),
        ["init", path, profile] => {
            let path = Path::new(path);
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let birth: BirthProfile = read_json(profile)?;
            let tmp = tempfile::NamedTempFile::new_in(dir)?;
            let db = Ledger::create(tmp.path(), birth, &Now, Gate::Relevant)?;
            let s = db.snapshot()?;
            drop(db);
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(path).map_err(|e| e.error)?;
            Ok(json!({"life":s.birth().life_id,"lifecycle":s.lifecycle(),"grants":s.grants()}))
        }
        ["scopes", path] => {
            let db = Ledger::open_read_only(path)?;
            let s = db.snapshot()?;
            Ok(
                json!({"life":s.birth().life_id,"lifecycle":s.lifecycle(),"grants":s.grants(),"origin":db.import_lineage()?}),
            )
        }
        ["plan", db, file, mapping] => {
            let src = inspect_file(Path::new(file))?;
            let map: Mapping = read_json(mapping)?;
            Ok(serde_json::to_value(transfer::review(
                Path::new(db),
                &src,
                &map,
                &Now,
            )?)?)
        }
        ["apply", db, file, mapping, receipt] => {
            let src = inspect_file(Path::new(file))?;
            let map: Mapping = read_json(mapping)?;
            Ok(serde_json::to_value(transfer::apply(
                Path::new(db),
                &src,
                &map,
                receipt,
                &Now,
            )?)?)
        }
        ["continuity-plan", custody, source, declaration, mapping] => {
            continuity_command(custody, source, declaration, mapping, None)
        }
        [
            "continuity-apply",
            custody,
            source,
            declaration,
            mapping,
            receipt,
        ] => continuity_command(custody, source, declaration, mapping, Some(receipt)),
        ["life-export", _, "--with-personality"] => Err(Error::Invalid(HELP)),
        ["life-export", ledger, output] => Ok(serde_json::to_value(lifebundle::export_file(
            Path::new(ledger),
            Path::new(output),
        )?)?),
        ["life-export", ledger, output, "--with-personality"] => Ok(serde_json::to_value(
            lifebundle::export_file_with_personality(Path::new(ledger), Path::new(output))?,
        )?),
        ["life-inspect", file] => Ok(serde_json::to_value(lifebundle::inspect_file(Path::new(
            file,
        ))?)?),
        ["life-restore", file] => Ok(serde_json::to_value(lifebundle::restore_file_default(
            Path::new(file),
        )?)?),
        ["life-restore", file, data] => Ok(serde_json::to_value(lifebundle::restore_file(
            Path::new(file),
            Path::new(data),
        )?)?),
        ["list", db, scope] => {
            let db = Ledger::open_read_only(db)?;
            let scope: Scope = read_json(scope)?;
            Ok(json!({"events":db.archived_events(&scope)?}))
        }
        [cmd @ ("record" | "export-persona"), db, scope, event] => {
            let db = Ledger::open_read_only(db)?;
            let scope: Scope = read_json(scope)?;
            let stored = db
                .archive_record(&scope, event)?
                .ok_or(Error::Invalid("source record absent in this scope"))?;
            if *cmd == "record" {
                Ok(serde_json::to_value(stored)?)
            } else {
                Ok(export_personality(
                    stored
                        .material
                        .persona
                        .as_ref()
                        .ok_or(Error::Invalid("this record is not a persona"))?,
                ))
            }
        }
        _ => Err(Error::Invalid(HELP)),
    }
}

fn continuity_command(
    custody: &str,
    source: &str,
    declaration: &str,
    mapping: &str,
    receipt: Option<&str>,
) -> Result<Value> {
    Ok(serde_json::to_value(continuity::run(
        Path::new(custody),
        Path::new(source),
        read_json(declaration)?,
        read_json(mapping)?,
        receipt,
        &Now,
    )?)?)
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        println!("{HELP}");
        return;
    }
    let result = run(&args).and_then(|v| {
        let mut out = BufWriter::new(std::io::stdout().lock());
        serde_json::to_writer_pretty(&mut out, &v)?;
        out.write_all(b"\n")?;
        out.flush()?;
        Ok(())
    });
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
