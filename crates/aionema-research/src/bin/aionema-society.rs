//! Longitudinal peer experiments and paired model probes over a frozen synthetic life.
use aionema_research::society::{self, continuity};
use aionema_runtime::provider::Profiles;
use std::{ffi::OsString, fs::File};

const USAGE: &str = "Usage: aionema-society --days <1..365> [--seed N] | [--wasm <controller.wasm>] --days <N> | --check-wasm <controller.wasm> | --continuity-plan | --compare-models <profiles.json> <reference> <candidate>. Wall clock: --soak DIR --duration-seconds D --cycle-seconds C | --soak-status DIR | --soak-stop DIR | --soak-resume DIR. The comparison makes eight synthetic requests, four per binding, with a maximum of 256 output tokens per call.";
fn run(args: &[OsString]) -> society::LabResult<()> {
    match args {
        [flag] if flag == "--help" || flag == "-h" => println!("{USAGE}"),
        [flag, path, duration_flag, duration, cycle_flag, interval]
            if flag == "--soak"
                && duration_flag == "--duration-seconds"
                && cycle_flag == "--cycle-seconds" =>
        {
            let r = society::soak::start(
                std::path::Path::new(path),
                duration.to_str().ok_or(USAGE)?.parse()?,
                interval.to_str().ok_or(USAGE)?.parse()?,
            )?;
            println!("{}", serde_json::to_string_pretty(&r)?);
        }
        [flag, path]
            if flag == "--soak-status" || flag == "--soak-stop" || flag == "--soak-resume" =>
        {
            let dir = std::path::Path::new(path);
            let r = if flag == "--soak-status" {
                society::soak::status(dir)?
            } else if flag == "--soak-stop" {
                society::soak::stop(dir)?
            } else {
                society::soak::resume(dir)?
            };
            println!("{}", serde_json::to_string_pretty(&r)?);
        }
        [flag, n, seed_flag, seed] if flag == "--days" && seed_flag == "--seed" => {
            let r = society::compare(
                n.to_str().ok_or(USAGE)?.parse()?,
                seed.to_str().ok_or(USAGE)?.parse()?,
                None,
            )?;
            println!("{}", serde_json::to_string_pretty(&r)?);
        }
        [flag, n] if flag == "--days" => {
            let days = n.to_str().ok_or(USAGE)?.parse()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&society::compare(days, 41, None)?)?
            );
        }
        #[cfg(feature = "wasm-controller")]
        [flag, file] if flag == "--check-wasm" => {
            let check = society::wasm::check(std::path::Path::new(file))?;
            println!("{}", serde_json::to_string_pretty(&check)?);
        }
        #[cfg(feature = "wasm-controller")]
        [flag, file, day_flag, n] if flag == "--wasm" && day_flag == "--days" => {
            let p = society::wasm::load(std::path::Path::new(file))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&society::compare(
                    n.to_str().ok_or(USAGE)?.parse()?,
                    41,
                    Some(p)
                )?)?
            );
        }
        [flag] if flag == "--continuity-plan" => {
            let dir = tempfile::tempdir()?;
            let plan = continuity::Study::create(&dir.path().join("life.db"))?.plan()?;
            println!("{}", serde_json::to_string_pretty(&plan)?);
        }
        [flag, path, reference, candidate] if flag == "--compare-models" => {
            let profiles: Profiles = serde_json::from_reader(File::open(path)?)
                .map_err(|_| "invalid provider configuration")?;
            let a =
                profiles.connect(reference.to_str().ok_or(USAGE)?, vec![continuity::scope()])?;
            let b =
                profiles.connect(candidate.to_str().ok_or(USAGE)?, vec![continuity::scope()])?;
            if a.same_model_binding(&b) {
                return Err("choose two distinct model bindings".into());
            }
            let mut reference = a.continuity_probe(continuity::MAX_OUTPUT_TOKENS)?;
            let mut candidate = b.continuity_probe(continuity::MAX_OUTPUT_TOKENS)?;
            let dir = tempfile::tempdir()?;
            let results = continuity::Study::create(&dir.path().join("life.db"))?
                .compare(&mut reference, &mut candidate)?;
            println!("{}", serde_json::to_string_pretty(&results)?);
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
fn main() -> std::process::ExitCode {
    match run(&std::env::args_os().skip(1).collect::<Vec<_>>()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
