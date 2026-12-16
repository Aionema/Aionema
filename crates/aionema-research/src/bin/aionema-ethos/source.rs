//! Offline source preparation, separate from feature extraction and training.
use super::{OsString, Path, Result, Value};
use aionema_migration::ranker_source as source;

const HELP: &str = "source-4m catalog | generate FAMILY_COUNT NEW_DIR | prepare PLAN.json NEW_DIR | audit DIR | blind DIR REVIEWER NEW_FILE.jsonl | review DIR VOTES.jsonl NEW_DIR";

pub(super) fn run(args: &[OsString]) -> Result<Value> {
    let Some((command, args)) = args.split_first() else {
        return Err(HELP.into());
    };
    Ok(match (command.to_str(), args) {
        (Some("catalog"), []) => source::catalog(),
        (Some("generate"), [count, out]) => {
            source::generate(count.to_str().ok_or(HELP)?.parse()?, Path::new(out))?
        }
        (Some("prepare"), [plan, out]) => source::prepare(Path::new(plan), Path::new(out))?,
        (Some("audit"), [root]) => source::audit(Path::new(root))?,
        (Some("blind"), [root, name, out]) => {
            source::blind(Path::new(root), name.to_str().ok_or(HELP)?, Path::new(out))?
        }
        (Some("review"), [root, votes, out]) => {
            source::review(Path::new(root), Path::new(votes), Path::new(out))?
        }
        _ => return Err(HELP.into()),
    })
}
